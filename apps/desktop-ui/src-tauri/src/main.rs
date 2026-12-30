#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod ipc_client;

use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::Connection;
use seeyoumail_core::{
    blobs::BlobStore,
    db::{
        self, DraftRow, FolderRow, MessageDetail, MessageListItem, OutboxRow, SidebarCounts,
    },
    load_config,
    providers::{ProviderPreset, ProviderRegistry},
};
use seeyoumail_platform::{
    ipc_pipe_name, open_path_default, open_url_in_browser, set_clipboard_text, SingleInstanceGuard,
    StoragePaths,
};
use seeyoumail_proto::{
    methods, AccountSummary, AppConfig, RpcPacket, ShowWindowParams, UiClosingParams,
    UiHelloParams, UiHeartbeatParams, UiLifecycleState,
};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};

use crate::ipc_client::IpcClient;

struct AppState {
    paths: StoragePaths,
    blobs: BlobStore,
    reader_db: Mutex<Option<Connection>>,
    ipc: Arc<IpcClient>,
    grace_secs: AtomicI64,
    hide_generation: AtomicU64,
    startup_args: StartupArgs,
}

#[derive(Debug, Clone, serde::Serialize)]
struct StartupArgs {
    open_message_id: Option<String>,
    compose: bool,
}

impl AppState {
    fn open_reader_if_needed(&self) -> Result<(), String> {
        let mut guard = self.reader_db.lock().unwrap();
        if guard.is_none() && self.paths.db_path().exists() {
            let conn = db::open_ui_reader(&self.paths.db_path()).map_err(|e| e.to_string())?;
            *guard = Some(conn);
        }
        Ok(())
    }

    fn with_reader<T, F>(&self, f: F) -> Result<T, String>
    where
        F: FnOnce(&Connection) -> seeyoumail_core::Result<T>,
    {
        self.open_reader_if_needed()?;
        let guard = self.reader_db.lock().unwrap();
        let conn = guard.as_ref().ok_or_else(|| "数据库尚未就绪".to_string())?;
        f(conn).map_err(|e| e.to_string())
    }
}

#[derive(serde::Serialize)]
struct BootstrapInfo {
    data_dir: String,
    portable: bool,
    config: AppConfig,
    providers: Vec<ProviderPreset>,
    startup_args: StartupArgs,
}

#[tauri::command]
fn get_bootstrap_info(state: State<'_, Arc<AppState>>) -> BootstrapInfo {
    let config = load_config(&state.paths.config_path());
    state.grace_secs.store(config.close_grace_secs, Ordering::Relaxed);
    let providers = ProviderRegistry::load_with_override(&state.paths.data_dir).providers;
    BootstrapInfo {
        data_dir: state.paths.data_dir.to_string_lossy().to_string(),
        portable: state.paths.portable,
        config,
        providers,
        startup_args: state.startup_args.clone(),
    }
}

#[tauri::command]
fn db_list_accounts(state: State<'_, Arc<AppState>>) -> Result<Vec<AccountSummary>, String> {
    state.with_reader(db::list_accounts)
}

#[tauri::command]
fn db_list_folders(
    state: State<'_, Arc<AppState>>,
    account_id: Option<String>,
) -> Result<Vec<FolderRow>, String> {
    state.with_reader(|c| db::list_folders(c, account_id.as_deref()))
}

#[tauri::command]
fn db_sidebar_counts(state: State<'_, Arc<AppState>>) -> Result<SidebarCounts, String> {
    state.with_reader(db::get_sidebar_counts)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn db_query_messages(
    state: State<'_, Arc<AppState>>,
    scope: String,
    folder_id: Option<String>,
    account_id: Option<String>,
    filter: String,
    threaded: bool,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Result<Vec<MessageListItem>, String> {
    state.with_reader(|c| {
        db::query_messages(
            c,
            &scope,
            folder_id.as_deref(),
            account_id.as_deref(),
            &filter,
            threaded,
            limit.unwrap_or(200),
            offset.unwrap_or(0),
        )
    })
}

#[tauri::command]
fn db_search_messages(
    state: State<'_, Arc<AppState>>,
    query: String,
    limit: Option<i64>,
) -> Result<Vec<MessageListItem>, String> {
    state.with_reader(|c| db::search_messages(c, &query, limit.unwrap_or(100)))
}

#[tauri::command]
fn db_get_message_detail(
    state: State<'_, Arc<AppState>>,
    message_id: String,
) -> Result<Option<MessageDetail>, String> {
    state.with_reader(|c| db::get_message_detail(c, &state.blobs, &message_id))
}

#[tauri::command]
fn db_get_thread_messages(
    state: State<'_, Arc<AppState>>,
    thread_key: String,
) -> Result<Vec<MessageDetail>, String> {
    state.with_reader(|c| db::get_thread_messages(c, &state.blobs, &thread_key))
}

#[tauri::command]
fn db_list_drafts(state: State<'_, Arc<AppState>>) -> Result<Vec<DraftRow>, String> {
    state.with_reader(db::list_drafts)
}

#[tauri::command]
fn db_list_outbox(state: State<'_, Arc<AppState>>) -> Result<Vec<OutboxRow>, String> {
    state.with_reader(db::list_outbox_all)
}

#[tauri::command]
async fn daemon_call(
    state: State<'_, Arc<AppState>>,
    method: String,
    params: Option<Value>,
) -> Result<Value, String> {
    let val = state
        .ipc
        .call(&method, params.unwrap_or(Value::Null))
        .await?;
    if method == methods::CONFIG_UPDATE {
        if let Some(secs) = val.get("close_grace_secs").and_then(|v| v.as_i64()) {
            state.grace_secs.store(secs, Ordering::Relaxed);
        }
    }
    Ok(val)
}

#[tauri::command]
fn copy_text(text: String) -> Result<(), String> {
    set_clipboard_text(&text).map_err(|e| e.to_string())
}

#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    if !(url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:")) {
        return Err("仅允许打开 HTTP/HTTPS/Mailto 链接".to_string());
    }
    open_url_in_browser(&url).map_err(|e| e.to_string())
}

#[tauri::command]
fn open_local_file(path: String) -> Result<(), String> {
    open_path_default(std::path::Path::new(&path)).map_err(|e| e.to_string())
}

#[derive(serde::Serialize)]
struct PreviewFileData {
    base64: String,
    mime_type: String,
    size_bytes: u64,
}

#[tauri::command]
async fn read_preview_file(
    state: State<'_, Arc<AppState>>,
    path: String,
) -> Result<PreviewFileData, String> {
    let blobs_dir = state.paths.blobs_dir();
    tokio::task::spawn_blocking(move || {
        use base64::Engine;
        const MAX_PREVIEW_BYTES: u64 = 20 * 1024 * 1024;
        let target = std::path::PathBuf::from(&path);
        let canon_target = std::fs::canonicalize(&target)
            .map_err(|e| format!("读取附件文件失败: {e}"))?;
        let canon_blobs = std::fs::canonicalize(&blobs_dir)
            .map_err(|e| format!("定位缓存目录失败: {e}"))?;
        if !canon_target.starts_with(&canon_blobs) {
            return Err("仅允许预览本地邮件缓存目录内的附件".to_string());
        }
        let meta = std::fs::metadata(&canon_target)
            .map_err(|e| format!("获取附件信息失败: {e}"))?;
        if meta.len() > MAX_PREVIEW_BYTES {
            return Err("附件超过 20 MB，暂不支持内嵌预览，请使用系统默认程序打开".to_string());
        }
        let bytes = std::fs::read(&canon_target)
            .map_err(|e| format!("读取附件内容失败: {e}"))?;
        Ok(PreviewFileData {
            base64: base64::engine::general_purpose::STANDARD.encode(bytes),
            mime_type: guess_mime_type(&canon_target).to_string(),
            size_bytes: meta.len(),
        })
    })
    .await
    .map_err(|e| format!("预览任务异常: {e}"))?
}

#[derive(serde::Serialize)]
struct PickedFile {
    filename: String,
    path: String,
    size_bytes: u64,
    mime_type: String,
}

fn guess_mime_type(path: &std::path::Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("pdf") => "application/pdf",
        Some("zip") => "application/zip",
        Some("7z") => "application/x-7z-compressed",
        Some("rar") => "application/vnd.rar",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("bmp") => "image/bmp",
        Some("svg") => "image/svg+xml",
        Some("ico") => "image/x-icon",
        Some("avif") => "image/avif",
        Some("tif") | Some("tiff") => "image/tiff",
        Some("txt") | Some("log") => "text/plain; charset=utf-8",
        Some("md") | Some("markdown") => "text/markdown; charset=utf-8",
        Some("csv") => "text/csv; charset=utf-8",
        Some("tsv") => "text/tab-separated-values; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("xml") => "application/xml; charset=utf-8",
        Some("yaml") | Some("yml") => "text/yaml; charset=utf-8",
        Some("html") | Some("htm") => "text/html; charset=utf-8",
        Some("css") | Some("scss") | Some("less") => "text/css; charset=utf-8",
        Some("js") | Some("mjs") | Some("cjs") => "text/javascript; charset=utf-8",
        Some("ts") | Some("tsx") | Some("jsx") => "text/plain; charset=utf-8",
        Some("doc") => "application/msword",
        Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        Some("xls") => "application/vnd.ms-excel",
        Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Some("ppt") => "application/vnd.ms-powerpoint",
        Some("pptx") => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        Some("mp4") | Some("m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mov") => "video/quicktime",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("ogg") | Some("opus") => "audio/ogg",
        Some("m4a") => "audio/mp4",
        Some("flac") => "audio/flac",
        Some("aac") => "audio/aac",
        _ => "application/octet-stream",
    }
}

#[tauri::command]
async fn pick_files() -> Result<Vec<PickedFile>, String> {
    #[cfg(windows)]
    {
        tokio::task::spawn_blocking(|| {
            let script = "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; \
                $OutputEncoding = [System.Text.Encoding]::UTF8; \
                Add-Type -AssemblyName System.Windows.Forms; \
                $owner = New-Object System.Windows.Forms.Form; \
                $owner.TopMost = $true; \
                $d = New-Object System.Windows.Forms.OpenFileDialog; \
                $d.Multiselect = $true; \
                $d.Title = '选择要发送的附件'; \
                if ($d.ShowDialog($owner) -eq [System.Windows.Forms.DialogResult]::OK) { \
                  $d.FileNames | ForEach-Object { [Console]::Out.WriteLine($_) } \
                }; \
                $owner.Dispose()";
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            let output = std::process::Command::new("powershell")
                .args(["-NoProfile", "-STA", "-Command", script])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .map_err(|e| format!("打开文件选择器失败: {e}"))?;
            let text = String::from_utf8_lossy(&output.stdout);
            let mut out = Vec::new();
            for line in text.lines() {
                let trimmed = line.trim().trim_start_matches('\u{feff}');
                if trimmed.is_empty() {
                    continue;
                }
                let p = std::path::Path::new(trimmed);
                if let Ok(meta) = std::fs::metadata(p) {
                    let filename = p
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("attachment")
                        .to_string();
                    out.push(PickedFile {
                        filename,
                        path: trimmed.to_string(),
                        size_bytes: meta.len(),
                        mime_type: guess_mime_type(p).to_string(),
                    });
                }
            }
            Ok(out)
        })
        .await
        .map_err(|e| format!("文件选择器任务异常: {e}"))?
    }
    #[cfg(not(windows))]
    {
        Ok(Vec::new())
    }
}

#[tauri::command]
async fn pick_folder(title: Option<String>) -> Result<Option<String>, String> {
    #[cfg(windows)]
    {
        tokio::task::spawn_blocking(move || {
            let desc = title
                .unwrap_or_else(|| "请选择文件夹".to_string())
                .replace('\'', "''");
            let script = format!(
                "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; \
                 $OutputEncoding = [System.Text.Encoding]::UTF8; \
                 Add-Type -AssemblyName System.Windows.Forms; \
                 $owner = New-Object System.Windows.Forms.Form; \
                 $owner.TopMost = $true; \
                 $d = New-Object System.Windows.Forms.FolderBrowserDialog; \
                 $d.Description = '{desc}'; \
                 $d.ShowNewFolderButton = $true; \
                 $res = $d.ShowDialog($owner); \
                 if ($res -eq [System.Windows.Forms.DialogResult]::OK) {{ [Console]::Out.WriteLine($d.SelectedPath) }}; \
                 $owner.Dispose()"
            );
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            let output = std::process::Command::new("powershell")
                .args(["-NoProfile", "-STA", "-Command", &script])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .map_err(|e| format!("打开文件夹选择器失败: {e}"))?;
            let selected = String::from_utf8_lossy(&output.stdout)
                .trim()
                .trim_start_matches('\u{feff}')
                .to_string();
            if selected.is_empty() {
                Ok(None)
            } else {
                Ok(Some(selected))
            }
        })
        .await
        .map_err(|e| format!("文件夹选择器任务异常: {e}"))?
    }
    #[cfg(not(windows))]
    {
        let _ = title;
        Ok(None)
    }
}

#[tauri::command]
fn set_custom_data_dir(new_dir: String) -> Result<(), String> {
    let p = std::path::PathBuf::from(new_dir.trim());
    if !p.is_absolute() {
        return Err("请选择有效的绝对路径文件夹".to_string());
    }
    seeyoumail_platform::save_data_dir_override(&p).map_err(|e| e.to_string())
}

#[tauri::command]
fn reveal_in_explorer(path: String) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let normalized = path.replace('/', "\\");
        let p = std::path::Path::new(&normalized);
        if p.is_file() {
            // explorer.exe expects `/select,"<path>"` (quotes around the path ONLY, not around /select,)
            let escaped = normalized.replace('"', "");
            let _ = std::process::Command::new("explorer.exe")
                .raw_arg(format!("/select,\"{escaped}\""))
                .spawn();
        } else {
            let escaped = normalized.replace('"', "");
            let _ = std::process::Command::new("explorer.exe")
                .raw_arg(format!("\"{escaped}\""))
                .spawn();
        }
    }
    Ok(())
}

#[tauri::command]
fn export_diagnostic_logs(
    state: State<'_, Arc<AppState>>,
    target_dir: String,
) -> Result<String, String> {
    use std::io::Write;
    let out_dir = std::path::PathBuf::from(target_dir.trim());
    std::fs::create_dir_all(&out_dir).map_err(|e| format!("创建导出目录失败: {e}"))?;

    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let zip_path = out_dir.join(format!("SeeYouMail-Logs-{ts}.zip"));
    let file = std::fs::File::create(&zip_path).map_err(|e| format!("创建日志包失败: {e}"))?;
    let mut zip = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);

    // Include sanitized diagnostic summary (NO passwords, auth codes, or OAuth tokens)
    let cfg = load_config(&state.paths.config_path());
    let summary = format!(
        "SeeYouMail Diagnostic Report\n\
         Version: {}\n\
         OS: {}\n\
         Portable: {}\n\
         DataDir: {}\n\
         Theme: {}\n\
         CloseGraceSecs: {}\n\
         SyncDeleteRemote: {}\n\
         SyncDraftsRemote: {}\n\
         ExportedAtUnix: {}\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        state.paths.portable,
        state.paths.data_dir.display(),
        cfg.theme,
        cfg.close_grace_secs,
        cfg.sync_delete_remote,
        cfg.sync_drafts_remote,
        ts
    );
    zip.start_file("system-info.txt", opts)
        .map_err(|e| e.to_string())?;
    zip.write_all(summary.as_bytes()).map_err(|e| e.to_string())?;

    // Bundle all rolling log files from <DataDir>/logs/
    let log_dir = state.paths.logs_dir();
    let mut log_count = 0usize;
    if let Ok(entries) = std::fs::read_dir(&log_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() {
                if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                    if let Ok(bytes) = std::fs::read(&p) {
                        if zip.start_file(format!("logs/{name}"), opts).is_ok() {
                            let _ = zip.write_all(&bytes);
                            log_count += 1;
                        }
                    }
                }
            }
        }
    }
    if log_count == 0 {
        let _ = zip.start_file("logs/README.txt", opts);
        let _ = zip.write_all("当前暂无守护进程日志文件产生（仅包含 system-info.txt）。\n".as_bytes());
    }

    zip.finish().map_err(|e| format!("完成日志打包失败: {e}"))?;
    Ok(zip_path.to_string_lossy().to_string())
}

#[tauri::command]
fn set_window_glass(app: AppHandle, dark: bool, opacity: u8) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        if let Some(window) = app.get_webview_window("main") {
            let _ = window_vibrancy::clear_acrylic(&window);
            let _ = window_vibrancy::clear_mica(&window);
            let color = if dark {
                (28u8, 26u8, 34u8, opacity)
            } else {
                (244u8, 246u8, 250u8, opacity)
            };
            if window_vibrancy::apply_acrylic(&window, Some(color)).is_err() {
                let _ = window_vibrancy::apply_mica(&window, Some(dark));
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (app, dark, opacity);
    }
    Ok(())
}

#[tauri::command]
fn cancel_delayed_exit(state: State<'_, Arc<AppState>>) {
    state.hide_generation.fetch_add(1, Ordering::SeqCst);
}

#[tauri::command]
async fn show_main_window(app: AppHandle, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    state.hide_generation.fetch_add(1, Ordering::SeqCst);
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
    let _ = state
        .ipc
        .call(
            methods::UI_HEARTBEAT,
            serde_json::to_value(UiHeartbeatParams {
                state: UiLifecycleState::ActiveVisible,
                active_message_id: None,
            })
            .unwrap_or(Value::Null),
        )
        .await;
    Ok(())
}

fn parse_startup_args() -> StartupArgs {
    let args: Vec<String> = std::env::args().collect();
    let mut open_message_id = None;
    let mut compose = false;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--open-message" if i + 1 < args.len() => {
                open_message_id = Some(args[i + 1].clone());
                i += 1;
            }
            "--compose" => compose = true,
            _ => {}
        }
        i += 1;
    }
    StartupArgs {
        open_message_id,
        compose,
    }
}

const UI_SINGLE_INSTANCE_MUTEX: &str = r"Local\SeeYouMail-UI-SingleInstance";

async fn notify_running_ui_via_daemon(startup_args: &StartupArgs) {
    let pipe = ipc_pipe_name();
    #[cfg(windows)]
    {
        use tokio::io::AsyncWriteExt;
        use tokio::net::windows::named_pipe::ClientOptions;
        if let Ok(mut client) = ClientOptions::new().open(&pipe) {
            let packet = RpcPacket::request(
                1,
                methods::WINDOW_SHOW_OR_FOCUS,
                serde_json::to_value(ShowWindowParams {
                    open_message_id: startup_args.open_message_id.clone(),
                    compose: startup_args.compose,
                })
                .unwrap_or(Value::Null),
            );
            if let Ok(frame) = seeyoumail_proto::encode_frame(&packet) {
                let _ = client.write_all(&frame).await;
                let _ = client.flush().await;
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (pipe, startup_args);
    }
}

fn main() {
    let startup_args = parse_startup_args();

    // Kernel-level single-instance lock: no matter how many times the user clicks the tray icon
    // or launches seeyoumail-ui.exe, only one UI process can ever exist.
    let _ui_instance_guard = match SingleInstanceGuard::try_acquire(UI_SINGLE_INSTANCE_MUTEX) {
        Ok(Some(guard)) => guard,
        Ok(None) => {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .enable_time()
                .build()
            {
                rt.block_on(notify_running_ui_via_daemon(&startup_args));
            }
            return;
        }
        Err(_) => return,
    };

    let paths = StoragePaths::resolve().expect("failed to resolve storage paths");
    let blobs = BlobStore::new(paths.blobs_dir()).expect("failed to open blob store");
    let initial_cfg = load_config(&paths.config_path());

    let state = Arc::new(AppState {
        paths: paths.clone(),
        blobs,
        reader_db: Mutex::new(None),
        ipc: IpcClient::new(),
        grace_secs: AtomicI64::new(initial_cfg.close_grace_secs),
        hide_generation: AtomicU64::new(0),
        startup_args,
    });

    let setup_state = Arc::clone(&state);

    tauri::Builder::default()
        .manage(Arc::clone(&state))
        .setup(move |app| {
            // Apply native Windows 11/10 Acrylic frosted glass translucency (fallback to Mica)
            if let Some(window) = app.get_webview_window("main") {
                #[cfg(target_os = "windows")]
                {
                    if window_vibrancy::apply_acrylic(&window, Some((244, 246, 250, 96))).is_err() {
                        let _ = window_vibrancy::apply_mica(&window, None);
                    }
                }
            }

            let app_handle = app.handle().clone();
            let s = Arc::clone(&setup_state);
            let s_win = Arc::clone(&setup_state);
            let on_window_cmd = Arc::new(move || {
                s_win.hide_generation.fetch_add(1, Ordering::SeqCst);
            });
            tauri::async_runtime::spawn(async move {
                if s.ipc.connect_or_spawn(&s.paths, app_handle, on_window_cmd).await.is_ok() {
                    let _ = s
                        .ipc
                        .call(
                            methods::UI_HELLO,
                            serde_json::to_value(UiHelloParams {
                                pid: std::process::id(),
                                version: env!("CARGO_PKG_VERSION").to_string(),
                            })
                            .unwrap_or(Value::Null),
                        )
                        .await;
                    let _ = s.open_reader_if_needed();
                }
            });

            Ok(())
        })
        .on_window_event(move |window, event| {
            // Delayed auto-exit state machine: ActiveVisible -> HiddenGrace -> Flushing -> exit(0)
            if let WindowEvent::CloseRequested { api, .. } = event {
                let grace = state.grace_secs.load(Ordering::Relaxed);
                api.prevent_close();
                let _ = window.hide();
                let _ = window.emit("ui-before-unload-flush", json!({ "reason": "window_close" }));

                // -1 means minimize-to-tray only (no auto exit)
                if grace < 0 {
                    return;
                }

                let gen = state.hide_generation.fetch_add(1, Ordering::SeqCst) + 1;
                let state_bg = Arc::clone(&state);
                let app_handle = window.app_handle().clone();

                tauri::async_runtime::spawn(async move {
                    let _ = state_bg
                        .ipc
                        .call(
                            methods::UI_HEARTBEAT,
                            serde_json::to_value(UiHeartbeatParams {
                                state: UiLifecycleState::HiddenGrace,
                                active_message_id: None,
                            })
                            .unwrap_or(Value::Null),
                        )
                        .await;

                    if grace > 0 {
                        tokio::time::sleep(Duration::from_secs(grace as u64)).await;
                    }

                    // If user re-opened the window during the grace period, abort exit!
                    if state_bg.hide_generation.load(Ordering::SeqCst) != gen {
                        return;
                    }

                    let _ = app_handle.emit("ui-before-unload-flush", json!({ "reason": "exiting" }));
                    let _ = state_bg
                        .ipc
                        .call(
                            methods::UI_CLOSING,
                            serde_json::to_value(UiClosingParams {
                                reason: "grace_timeout".to_string(),
                            })
                            .unwrap_or(Value::Null),
                        )
                        .await;
                    tokio::time::sleep(Duration::from_millis(120)).await;

                    // Final cancellation check
                    if state_bg.hide_generation.load(Ordering::SeqCst) != gen {
                        return;
                    }
                    std::process::exit(0);
                });
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_bootstrap_info,
            db_list_accounts,
            db_list_folders,
            db_sidebar_counts,
            db_query_messages,
            db_search_messages,
            db_get_message_detail,
            db_get_thread_messages,
            db_list_drafts,
            db_list_outbox,
            daemon_call,
            copy_text,
            open_external_url,
            open_local_file,
            read_preview_file,
            pick_files,
            pick_folder,
            set_custom_data_dir,
            reveal_in_explorer,
            export_diagnostic_logs,
            set_window_glass,
            cancel_delayed_exit,
            show_main_window,
        ])
        .run(tauri::generate_context!())
        .expect("error while running SeeYouMail UI");
}
