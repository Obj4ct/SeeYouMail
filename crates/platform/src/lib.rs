use std::path::{Path, PathBuf};
use thiserror::Error;

#[cfg(windows)]
mod win_cred;
#[cfg(windows)]
mod win_notify;
#[cfg(windows)]
mod win_notify_card;
#[cfg(windows)]
mod win_sys;
#[cfg(windows)]
mod win_tray;

#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Windows API error ({op}): code={code}")]
    WinApi { op: &'static str, code: u32 },
    #[error("platform operation failed: {0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, PlatformError>;

/// Dual-mode storage path resolution:
/// - Portable mode: `<ExeDir>/portable.flag` exists -> `<ExeDir>/data`
/// - Standard mode: `%LOCALAPPDATA%/SeeYouMail`
#[derive(Debug, Clone)]
pub struct StoragePaths {
    pub data_dir: PathBuf,
    pub exe_dir: PathBuf,
    pub portable: bool,
}

impl StoragePaths {
    pub fn resolve() -> Result<Self> {
        let exe_path = std::env::current_exe()?;
        let exe_dir = exe_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));

        if let Ok(override_dir) = std::env::var("SEEYOUMAIL_DATA_DIR") {
            let data_dir = PathBuf::from(override_dir);
            let paths = Self {
                portable: data_dir.join("..").join("portable.flag").exists(),
                data_dir,
                exe_dir,
            };
            paths.ensure_dirs()?;
            return Ok(paths);
        }

        let portable = exe_dir.join("portable.flag").exists();
        let data_dir = if portable {
            exe_dir.join("data")
        } else {
            read_data_dir_override().unwrap_or_else(default_standard_data_dir)
        };

        let paths = Self {
            data_dir,
            exe_dir,
            portable,
        };
        paths.ensure_dirs()?;
        Ok(paths)
    }

    pub fn from_custom(data_dir: PathBuf, portable: bool) -> Result<Self> {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| data_dir.clone());
        let paths = Self {
            data_dir,
            exe_dir,
            portable,
        };
        paths.ensure_dirs()?;
        Ok(paths)
    }

    pub fn ensure_dirs(&self) -> Result<()> {
        std::fs::create_dir_all(&self.data_dir)?;
        std::fs::create_dir_all(self.blobs_dir())?;
        std::fs::create_dir_all(self.logs_dir())?;
        Ok(())
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("mail.db")
    }

    pub fn blobs_dir(&self) -> PathBuf {
        self.data_dir.join("blobs")
    }

    pub fn config_path(&self) -> PathBuf {
        self.data_dir.join("config.json")
    }

    pub fn secrets_dpapi_path(&self) -> PathBuf {
        self.data_dir.join("secrets.dpapi")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.data_dir.join("logs")
    }

    pub fn sibling_exe(&self, name: &str) -> PathBuf {
        self.exe_dir.join(name)
    }
}

fn default_standard_data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            return PathBuf::from(local).join("SeeYouMail");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".local").join("share").join("SeeYouMail");
    }
    PathBuf::from(".").join("data")
}

/// Optional user-chosen data directory pointer stored at `<LOCALAPPDATA>/SeeYouMail/data-dir.txt`.
pub fn data_dir_pointer_path() -> PathBuf {
    default_standard_data_dir().join("data-dir.txt")
}

fn read_data_dir_override() -> Option<PathBuf> {
    let content = std::fs::read_to_string(data_dir_pointer_path()).ok()?;
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return None;
    }
    let p = PathBuf::from(trimmed);
    if p.is_absolute() {
        Some(p)
    } else {
        None
    }
}

/// Persist a custom data directory override for standard install mode (takes effect on next restart).
pub fn save_data_dir_override(new_dir: &Path) -> Result<()> {
    let base = default_standard_data_dir();
    std::fs::create_dir_all(&base)?;
    std::fs::create_dir_all(new_dir)?;
    std::fs::create_dir_all(new_dir.join("blobs"))?;
    std::fs::create_dir_all(new_dir.join("logs"))?;
    std::fs::write(data_dir_pointer_path(), new_dir.to_string_lossy().as_bytes())?;
    Ok(())
}

/// Process memory telemetry (Private Working Set & Working Set).
#[derive(Debug, Clone, Copy, Default)]
pub struct MemoryStats {
    pub working_set_bytes: u64,
    pub private_bytes: u64,
}

/// Cross-platform credential vault abstraction.
pub trait CredentialStore: Send + Sync {
    fn set_secret(&self, key: &str, secret: &str) -> Result<()>;
    fn get_secret(&self, key: &str) -> Result<Option<String>>;
    fn delete_secret(&self, key: &str) -> Result<()>;
}

/// Cross-platform memory trimmer abstraction.
pub trait MemoryTrimmer: Send + Sync {
    fn trim_working_set(&self) -> Result<()>;
    fn memory_stats(&self) -> Result<MemoryStats>;
}

/// Cross-platform OS system proxy reader.
pub trait SystemProxyReader: Send + Sync {
    fn read_system_proxy(&self) -> Option<String>;
}

/// Events emitted by the native OS system tray & power monitor.
#[derive(Debug, Clone)]
pub enum TrayEvent {
    OpenUi,
    ComposeNew,
    SyncAllNow,
    QuitDaemon,
    SystemResume,
}

/// User actions triggered from a notification card or OS toast.
#[derive(Debug, Clone)]
pub enum NotifyAction {
    CopyOtp { code: String, message_id: String },
    OpenMessage { message_id: String },
    TrashMessage { message_id: String, original_folder_id: Option<String> },
    UndoTrash { message_id: String, original_folder_id: String },
    OpenApp,
}

/// Visual theme snapshot mirrored from `AppConfig` for native notification rendering.
#[derive(Debug, Clone)]
pub struct NotificationTheme {
    pub theme: String,           // "system" | "light" | "dark"
    pub glass_style: String,     // "white-flow" | "aurora" | "minimal"
    pub glass_intensity: u8,     // 0..=100
}

impl Default for NotificationTheme {
    fn default() -> Self {
        Self {
            theme: "system".to_string(),
            glass_style: "white-flow".to_string(),
            glass_intensity: 65,
        }
    }
}

/// Payload for showing a new-mail or OTP notification.
#[derive(Debug, Clone)]
pub struct MailNotification {
    pub message_id: String,
    pub original_folder_id: Option<String>,
    pub sender: String,
    pub subject: String,
    pub body_preview: String,
    pub otp_code: Option<String>,
    pub theme: NotificationTheme,
    pub is_test: bool,
}

/// Create the platform credential store (CredMan for standard, DPAPI vault for portable).
pub fn create_credential_store(paths: &StoragePaths) -> Box<dyn CredentialStore> {
    #[cfg(windows)]
    {
        if paths.portable {
            Box::new(win_cred::DpapiCredentialStore::new(paths.secrets_dpapi_path()))
        } else {
            Box::new(win_cred::WindowsCredManStore::new("SeeYouMail"))
        }
    }
    #[cfg(not(windows))]
    {
        Box::new(FallbackFileCredentialStore::new(paths.data_dir.join("secrets.json")))
    }
}

/// Create a memory trimmer for the current OS.
pub fn create_memory_trimmer() -> Box<dyn MemoryTrimmer> {
    #[cfg(windows)]
    {
        Box::new(win_sys::WindowsMemoryTrimmer)
    }
    #[cfg(not(windows))]
    {
        Box::new(NoopMemoryTrimmer)
    }
}

/// Read the OS system proxy URL (e.g. `http://127.0.0.1:7890` or `socks5://127.0.0.1:7891`).
pub fn read_system_proxy() -> Option<String> {
    #[cfg(windows)]
    {
        win_sys::WindowsSystemProxyReader.read_system_proxy()
    }
    #[cfg(not(windows))]
    {
        std::env::var("HTTPS_PROXY")
            .or_else(|_| std::env::var("HTTP_PROXY"))
            .ok()
    }
}

/// Trim process working set immediately (K32EmptyWorkingSet on Windows).
pub fn trim_working_set() -> Result<()> {
    create_memory_trimmer().trim_working_set()
}

/// Query current process memory statistics.
pub fn current_memory_stats() -> Result<MemoryStats> {
    create_memory_trimmer().memory_stats()
}

/// User-scoped IPC Named Pipe address: `\\.\pipe\SeeYouMail-IPC-<CurrentUserSID>`.
pub fn ipc_pipe_name() -> String {
    if let Ok(custom) = std::env::var("SEEYOUMAIL_IPC_PIPE") {
        if !custom.trim().is_empty() {
            return custom;
        }
    }
    #[cfg(windows)]
    {
        let sid = win_sys::current_user_sid().unwrap_or_else(|_| {
            std::env::var("USERNAME").unwrap_or_else(|_| "default".to_string())
        });
        format!(r"\\.\pipe\SeeYouMail-IPC-{sid}")
    }
    #[cfg(not(windows))]
    {
        let user = std::env::var("USER").unwrap_or_else(|_| "default".to_string());
        format!("/tmp/seeyoumail-ipc-{user}.sock")
    }
}

/// Copy plain UTF-8 text into the OS clipboard without needing a GUI window.
pub fn set_clipboard_text(text: &str) -> Result<()> {
    #[cfg(windows)]
    {
        win_sys::set_clipboard_text(text)
    }
    #[cfg(not(windows))]
    {
        let _ = text;
        Err(PlatformError::Other("clipboard unsupported on this OS".into()))
    }
}

/// Configure Windows startup auto-run in HKCU\...\Run with `--silent`.
pub fn set_autostart(enabled: bool, daemon_exe: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        win_sys::set_autostart(enabled, daemon_exe)
    }
    #[cfg(not(windows))]
    {
        let _ = (enabled, daemon_exe);
        Ok(())
    }
}

pub fn is_autostart_enabled() -> bool {
    #[cfg(windows)]
    {
        win_sys::is_autostart_enabled()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Open an external URL in the user's default system browser.
pub fn open_url_in_browser(url: &str) -> Result<()> {
    #[cfg(windows)]
    {
        win_sys::shell_open(url)
    }
    #[cfg(not(windows))]
    {
        let _ = url;
        Ok(())
    }
}

/// Open a local file with its associated system default application.
pub fn open_path_default(path: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        win_sys::shell_open(&path.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Ok(())
    }
}

/// Spawn `seeyoumail-ui.exe` detached with optional CLI arguments.
pub fn spawn_ui_process(ui_exe: &Path, args: &[&str]) -> Result<u32> {
    let mut cmd = std::process::Command::new(ui_exe);
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x00000008;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW);
    }
    let child = cmd.spawn()?;
    Ok(child.id())
}

/// Process-wide single-instance mutex guard (`Local\SeeYouMail-Daemon-SingleInstance`).
pub struct SingleInstanceGuard {
    #[cfg(windows)]
    _inner: win_sys::WinMutexGuard,
}

impl SingleInstanceGuard {
    /// Returns `Ok(Some(guard))` if acquired, or `Ok(None)` if another instance is already running.
    pub fn try_acquire(name: &str) -> Result<Option<Self>> {
        #[cfg(windows)]
        {
            match win_sys::WinMutexGuard::try_acquire(name)? {
                Some(guard) => Ok(Some(Self { _inner: guard })),
                None => Ok(None),
            }
        }
        #[cfg(not(windows))]
        {
            let _ = name;
            Ok(Some(Self {}))
        }
    }
}

/// Handle to control the native Win32 system tray icon running on its dedicated message loop thread.
pub struct TrayHandle {
    #[cfg(windows)]
    inner: win_tray::WinTrayHandle,
}

impl TrayHandle {
    pub fn spawn<F>(tooltip: &str, on_event: F) -> Result<Self>
    where
        F: Fn(TrayEvent) + Send + Sync + 'static,
    {
        #[cfg(windows)]
        {
            let inner = win_tray::WinTrayHandle::spawn(tooltip, on_event)?;
            Ok(Self { inner })
        }
        #[cfg(not(windows))]
        {
            let _ = (tooltip, on_event);
            Ok(Self {})
        }
    }

    pub fn set_tooltip(&self, tooltip: &str) {
        #[cfg(windows)]
        self.inner.set_tooltip(tooltip);
        #[cfg(not(windows))]
        let _ = tooltip;
    }

    pub fn set_unread_count(&self, unread: u32) {
        #[cfg(windows)]
        self.inner.set_unread_count(unread);
        #[cfg(not(windows))]
        let _ = unread;
    }

    pub fn show_balloon(&self, title: &str, body: &str) {
        #[cfg(windows)]
        self.inner.show_balloon(title, body);
        #[cfg(not(windows))]
        let _ = (title, body);
    }

    pub fn shutdown(&self) {
        #[cfg(windows)]
        self.inner.shutdown();
    }
}

/// Native themed notification card with automatic fallback to Windows Toast.
pub struct Notifier {
    #[cfg(windows)]
    card: Option<win_notify_card::WinCardNotifier>,
    #[cfg(windows)]
    fallback: win_notify::WinToastNotifier,
}

impl Notifier {
    pub fn new<F>(app_icon_path: Option<PathBuf>, on_action: F) -> Self
    where
        F: Fn(NotifyAction) + Send + Sync + 'static,
    {
        #[cfg(windows)]
        {
            let cb = std::sync::Arc::new(on_action);
            let cb_card = std::sync::Arc::clone(&cb);
            let cb_fb = std::sync::Arc::clone(&cb);
            let card = win_notify_card::WinCardNotifier::new(app_icon_path.clone(), move |act| {
                cb_card(act);
            });
            let fallback = win_notify::WinToastNotifier::new(app_icon_path, move |act| {
                cb_fb(act);
            });
            Self { card, fallback }
        }
        #[cfg(not(windows))]
        {
            let _ = (app_icon_path, on_action);
            Self {}
        }
    }

    /// Show custom themed Win32 notification card; silently falls back to WinRT Toast on error.
    pub fn show(&self, notif: &MailNotification) -> Result<()> {
        #[cfg(windows)]
        {
            if let Some(card) = &self.card {
                if card.show(notif).is_ok() {
                    return Ok(());
                }
            }
            self.fallback.show(notif)
        }
        #[cfg(not(windows))]
        {
            let _ = notif;
            Ok(())
        }
    }
}

#[cfg(not(windows))]
struct NoopMemoryTrimmer;

#[cfg(not(windows))]
impl MemoryTrimmer for NoopMemoryTrimmer {
    fn trim_working_set(&self) -> Result<()> {
        Ok(())
    }
    fn memory_stats(&self) -> Result<MemoryStats> {
        Ok(MemoryStats::default())
    }
}

#[cfg(not(windows))]
struct FallbackFileCredentialStore {
    path: PathBuf,
}

#[cfg(not(windows))]
impl FallbackFileCredentialStore {
    fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

#[cfg(not(windows))]
impl CredentialStore for FallbackFileCredentialStore {
    fn set_secret(&self, key: &str, secret: &str) -> Result<()> {
        let mut map: std::collections::BTreeMap<String, String> = std::fs::read(&self.path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        map.insert(key.to_string(), secret.to_string());
        std::fs::write(&self.path, serde_json::to_vec(&map).unwrap_or_default())?;
        Ok(())
    }
    fn get_secret(&self, key: &str) -> Result<Option<String>> {
        let map: std::collections::BTreeMap<String, String> = std::fs::read(&self.path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Ok(map.get(key).cloned())
    }
    fn delete_secret(&self, key: &str) -> Result<()> {
        let mut map: std::collections::BTreeMap<String, String> = std::fs::read(&self.path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        map.remove(key);
        std::fs::write(&self.path, serde_json::to_vec(&map).unwrap_or_default())?;
        Ok(())
    }
}
