#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod ipc_server;
mod state;
mod sync_engine;

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use seeyoumail_core::{db, load_config, otp::OtpExtractor};
use seeyoumail_platform::{
    create_credential_store, ipc_pipe_name, spawn_ui_process, trim_working_set, Notifier,
    NotifyAction, SingleInstanceGuard, StoragePaths, TrayEvent, TrayHandle,
};
use seeyoumail_proto::{
    events, methods, AppConfig, RpcPacket, ShowWindowParams, WindowCommandEvent,
};
use tokio::sync::broadcast;

use crate::state::{DaemonState, OAuthSessionState};

const SINGLE_INSTANCE_MUTEX: &str = r"Local\SeeYouMail-Daemon-SingleInstance";
const UI_EXE_NAME: &str = "seeyoumail-ui.exe";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let silent = args.iter().any(|a| a == "--silent");

    let paths = match StoragePaths::resolve() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("Failed to resolve storage paths: {e}");
            std::process::exit(1);
        }
    };

    init_logging(&paths);

    // Single-instance check: if daemon is already running, forward show_or_focus over IPC and exit.
    let _instance_guard = match SingleInstanceGuard::try_acquire(SINGLE_INSTANCE_MUTEX) {
        Ok(Some(guard)) => guard,
        Ok(None) => {
            if !silent {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_io()
                    .enable_time()
                    .build()
                    .expect("temp rt");
                let _ = rt.block_on(send_show_to_running_daemon());
            }
            return;
        }
        Err(e) => {
            tracing::warn!("Single instance mutex warning: {e}");
            return;
        }
    };

    // Single-threaded Tokio runtime per spec (Section 3.1 Rule #2)
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .expect("failed to build current_thread tokio runtime");

    rt.block_on(async move {
        let config = load_config(&paths.config_path());
        let db_conn = db::open_daemon_writer(&paths.db_path()).expect("failed to open daemon db");
        let blobs = seeyoumail_core::blobs::BlobStore::new(paths.blobs_dir())
            .expect("failed to initialize blob store");
        let _ = db::seed_welcome_data_if_empty(&db_conn, &blobs);
        db::shrink_memory(&db_conn);

        let cred_store = create_credential_store(&paths);
        let otp_extractor = OtpExtractor::load_with_override(&paths.data_dir);
        let (event_tx, _) = broadcast::channel::<RpcPacket>(64);

        let state = Arc::new(DaemonState::new(
            paths.clone(),
            config,
            db_conn,
            blobs,
            cred_store,
            otp_extractor,
            event_tx.clone(),
        ));

        // Launch native Win32 system tray icon on its tiny 256KB-stack thread
        let state_tray = Arc::clone(&state);
        let tray = TrayHandle::spawn("SeeYouMail 思邮 - 后台极简守护中", move |ev| {
            let s = Arc::clone(&state_tray);
            match ev {
                TrayEvent::OpenUi => s.request_ui_window(None, false),
                TrayEvent::ComposeNew => s.request_ui_window(None, true),
                TrayEvent::SyncAllNow => {
                    s.trigger_sync.notify_waiters();
                }
                TrayEvent::SystemResume => {
                    tracing::info!("System resumed from sleep; triggering incremental sync");
                    s.trigger_sync.notify_waiters();
                }
                TrayEvent::QuitDaemon => {
                    s.shutdown_flag.store(true, Ordering::SeqCst);
                    s.shutdown_notify.notify_waiters();
                }
            }
        })
        .ok();

        if let Some(ref t) = tray {
            let unread = state.unread_total();
            t.set_unread_count(unread);
        }

        let icon_path = {
            let p = paths.exe_dir.join("icon.ico");
            if p.exists() {
                Some(p)
            } else {
                None
            }
        };

        let state_notify = Arc::clone(&state);
        let notifier = Arc::new(Notifier::new(icon_path, move |action| match action {
            NotifyAction::CopyOtp { code, .. } => {
                // Zero-UI clipboard copy keeps daemon at 2-4 MB without waking WebView2!
                let _ = seeyoumail_platform::set_clipboard_text(&code);
                tracing::info!("Copied OTP code directly from toast without launching UI");
            }
            NotifyAction::OpenMessage { message_id } => {
                state_notify.request_ui_window(Some(message_id), false);
            }
            NotifyAction::OpenApp => {
                state_notify.request_ui_window(None, false);
            }
        }));
        state.set_notifier(notifier);

        // If user launched daemon interactively (not --silent), also spawn UI if present
        if !silent {
            let ui_exe = paths.sibling_exe(UI_EXE_NAME);
            if ui_exe.exists() {
                let _ = spawn_ui_process(&ui_exe, &[]);
            }
        }

        // Spawn IPC Named Pipe server
        let ipc_state = Arc::clone(&state);
        let pipe_name = ipc_pipe_name();
        tokio::spawn(async move {
            if let Err(e) = ipc_server::run_ipc_server(&pipe_name, ipc_state).await {
                tracing::error!("IPC server terminated: {e}");
            }
        });

        // Spawn background sync + outbox processor loop
        let sync_state = Arc::clone(&state);
        tokio::spawn(async move {
            sync_engine::run_background_loop(sync_state).await;
        });

        // Spawn idle working-set trimmer task (keeps Private Working Set <= 5 MB)
        let trim_state = Arc::clone(&state);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(10));
            loop {
                interval.tick().await;
                let connected = trim_state.ui_clients.load(Ordering::Relaxed);
                let idle_secs = trim_state.secs_since_last_activity();
                if connected == 0 || idle_secs >= 10 {
                    trim_state.shrink_db();
                    let _ = trim_working_set();
                }
            }
        });

        // Initial trim right after startup
        let _ = trim_working_set();

        // Wait until quit requested
        state.shutdown_notify.notified().await;
        if let Some(t) = tray {
            t.shutdown();
        }
        tracing::info!("SeeYouMail daemon exited cleanly.");
    });
}

fn init_logging(paths: &StoragePaths) {
    let log_dir = paths.logs_dir();
    let _ = std::fs::create_dir_all(&log_dir);
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_ansi(false)
        .try_init();
}

async fn send_show_to_running_daemon() -> anyhow::Result<()> {
    let pipe = ipc_pipe_name();
    #[cfg(windows)]
    {
        use tokio::io::AsyncWriteExt;
        use tokio::net::windows::named_pipe::ClientOptions;
        let mut client = ClientOptions::new().open(&pipe)?;
        let packet = RpcPacket::request(
            1,
            methods::WINDOW_SHOW_OR_FOCUS,
            serde_json::to_value(ShowWindowParams::default())?,
        );
        let frame = seeyoumail_proto::encode_frame(&packet)?;
        client.write_all(&frame).await?;
        client.flush().await?;
    }
    Ok(())
}

// Re-export helper types used by ipc_server & sync_engine
pub fn emit_window_cmd(
    tx: &broadcast::Sender<RpcPacket>,
    open_message_id: Option<String>,
    compose: bool,
) {
    let ev = RpcPacket::event(
        events::WINDOW_COMMAND,
        serde_json::to_value(WindowCommandEvent {
            focus: true,
            open_message_id,
            compose,
        })
        .unwrap_or_default(),
    );
    let _ = tx.send(ev);
}

#[allow(dead_code)]
fn _unused_types(_: AppConfig, _: OAuthSessionState) {}
