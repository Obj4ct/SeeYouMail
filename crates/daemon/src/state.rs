use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rusqlite::Connection;
use seeyoumail_core::blobs::BlobStore;
use seeyoumail_core::db;
use seeyoumail_core::oauth::OAuthTokenBundle;
use seeyoumail_core::otp::OtpExtractor;
use seeyoumail_platform::{spawn_ui_process, CredentialStore, Notifier, StoragePaths, TrayHandle};
use seeyoumail_proto::{events, AppConfig, DbChangedEvent, RpcPacket};
use tokio::sync::{broadcast, Notify};

use crate::{emit_window_cmd, UI_EXE_NAME};

#[derive(Debug, Clone)]
pub struct OAuthSessionState {
    pub status: String, // "pending" | "completed" | "failed"
    pub provider_id: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub tokens: Option<OAuthTokenBundle>,
    pub error: Option<String>,
    pub created_at: i64,
}

pub struct DaemonState {
    pub paths: StoragePaths,
    pub started_at: Instant,
    pub config: Mutex<AppConfig>,
    pub db: Mutex<Connection>,
    pub blobs: BlobStore,
    pub creds: Box<dyn CredentialStore>,
    pub otp: OtpExtractor,
    pub event_tx: broadcast::Sender<RpcPacket>,
    pub notifier: Mutex<Option<Arc<Notifier>>>,
    pub tray: Mutex<Option<Arc<TrayHandle>>>,
    pub ui_clients: AtomicUsize,
    pub active_idle_count: AtomicUsize,
    pub last_activity_unix: AtomicI64,
    pub shutdown_flag: AtomicBool,
    pub shutdown_notify: Notify,
    pub trigger_sync: Notify,
    pub oauth_sessions: Mutex<HashMap<String, OAuthSessionState>>,
    pub last_ui_spawn: Mutex<Option<Instant>>,
}

impl DaemonState {
    pub fn new(
        paths: StoragePaths,
        config: AppConfig,
        db_conn: Connection,
        blobs: BlobStore,
        creds: Box<dyn CredentialStore>,
        otp: OtpExtractor,
        event_tx: broadcast::Sender<RpcPacket>,
    ) -> Self {
        Self {
            paths,
            started_at: Instant::now(),
            config: Mutex::new(config),
            db: Mutex::new(db_conn),
            blobs,
            creds,
            otp,
            event_tx,
            notifier: Mutex::new(None),
            tray: Mutex::new(None),
            ui_clients: AtomicUsize::new(0),
            active_idle_count: AtomicUsize::new(0),
            last_activity_unix: AtomicI64::new(db::now_unix()),
            shutdown_flag: AtomicBool::new(false),
            shutdown_notify: Notify::new(),
            trigger_sync: Notify::new(),
            oauth_sessions: Mutex::new(HashMap::new()),
            last_ui_spawn: Mutex::new(None),
        }
    }

    pub fn set_notifier(&self, notifier: Arc<Notifier>) {
        if let Ok(mut guard) = self.notifier.lock() {
            *guard = Some(notifier);
        }
    }

    pub fn set_tray(&self, tray: Arc<TrayHandle>) {
        if let Ok(mut guard) = self.tray.lock() {
            *guard = Some(tray);
        }
    }

    pub fn refresh_tray_unread(&self) {
        let tray = self.tray.lock().ok().and_then(|g| g.clone());
        if let Some(t) = tray {
            t.set_unread_count(self.unread_total());
        }
    }

    pub fn touch_activity(&self) {
        self.last_activity_unix.store(db::now_unix(), Ordering::Relaxed);
    }

    pub fn secs_since_last_activity(&self) -> i64 {
        (db::now_unix() - self.last_activity_unix.load(Ordering::Relaxed)).max(0)
    }

    pub fn shrink_db(&self) {
        if let Ok(conn) = self.db.lock() {
            db::shrink_memory(&conn);
        }
    }

    pub fn unread_total(&self) -> u32 {
        self.db
            .lock()
            .ok()
            .and_then(|c| db::get_sidebar_counts(&c).ok())
            .map(|s| s.unified_unread.max(0) as u32)
            .unwrap_or(0)
    }

    pub fn notify_db_changed(&self, tables: &[&str], account_id: Option<String>) {
        if tables.iter().any(|t| *t == "messages" || *t == "folders") {
            self.refresh_tray_unread();
        }
        let ev = RpcPacket::event(
            events::DB_CHANGED,
            serde_json::to_value(DbChangedEvent {
                tables: tables.iter().map(|s| s.to_string()).collect(),
                account_id,
            })
            .unwrap_or_default(),
        );
        let _ = self.event_tx.send(ev);
    }

    pub fn request_ui_window(&self, open_message_id: Option<String>, compose: bool) {
        if self.ui_clients.load(Ordering::Relaxed) > 0 {
            emit_window_cmd(&self.event_tx, open_message_id, compose);
            return;
        }

        // Prevent rapid double-clicks on tray/notifications from spawning duplicate UI processes
        // before the first UI instance finishes connecting over Named Pipe.
        {
            let mut last = self.last_ui_spawn.lock().unwrap();
            if let Some(prev) = *last {
                if prev.elapsed() < std::time::Duration::from_millis(1500) {
                    emit_window_cmd(&self.event_tx, open_message_id, compose);
                    return;
                }
            }
            *last = Some(Instant::now());
        }

        let ui_exe = self.paths.sibling_exe(UI_EXE_NAME);
        if ui_exe.exists() {
            let mut args: Vec<String> = Vec::new();
            if let Some(mid) = open_message_id {
                args.push("--open-message".to_string());
                args.push(mid);
            }
            if compose {
                args.push("--compose".to_string());
            }
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            let _ = spawn_ui_process(&ui_exe, &refs);
        }
    }
}
