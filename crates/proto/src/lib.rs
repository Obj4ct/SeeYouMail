use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

pub const JSONRPC_VERSION: &str = "2.0";
pub const MAX_FRAME_LEN: usize = 16 * 1024 * 1024; // 16 MiB

#[derive(Debug, Error)]
pub enum ProtoError {
    #[error("frame length {0} exceeds maximum {MAX_FRAME_LEN}")]
    FrameTooLarge(usize),
    #[error("invalid json payload: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unexpected EOF while reading frame")]
    UnexpectedEof,
}

/// Encode a serializable message into a length-prefixed frame:
/// `[4-byte little-endian u32 length][UTF-8 JSON payload]`
pub fn encode_frame<T: Serialize>(msg: &T) -> Result<Vec<u8>, ProtoError> {
    let payload = serde_json::to_vec(msg)?;
    if payload.len() > MAX_FRAME_LEN {
        return Err(ProtoError::FrameTooLarge(payload.len()));
    }
    let mut buf = Vec::with_capacity(4 + payload.len());
    buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    buf.extend_from_slice(&payload);
    Ok(buf)
}

/// Decode a JSON payload from raw UTF-8 frame bytes (without the 4-byte header).
pub fn decode_payload<T: for<'de> Deserialize<'de>>(payload: &[u8]) -> Result<T, ProtoError> {
    if payload.len() > MAX_FRAME_LEN {
        return Err(ProtoError::FrameTooLarge(payload.len()));
    }
    Ok(serde_json::from_slice(payload)?)
}

/// Unified JSON-RPC 2.0 wire packet exchanged over Named Pipe.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcPacket {
    pub jsonrpc: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i32,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcPacket {
    pub fn request(id: u64, method: impl Into<String>, params: Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: Some(id),
            method: Some(method.into()),
            params: Some(params),
            result: None,
            error: None,
        }
    }

    pub fn response(id: u64, result: Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: Some(id),
            method: None,
            params: None,
            result: Some(result),
            error: None,
        }
    }

    pub fn error_response(id: u64, code: i32, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: Some(id),
            method: None,
            params: None,
            result: None,
            error: Some(RpcError {
                code,
                message: message.into(),
                data: None,
            }),
        }
    }

    pub fn event(method: impl Into<String>, params: Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: None,
            method: Some(method.into()),
            params: Some(params),
            result: None,
            error: None,
        }
    }

    pub fn is_request(&self) -> bool {
        self.id.is_some() && self.method.is_some()
    }

    pub fn is_response(&self) -> bool {
        self.id.is_some() && self.method.is_none()
    }

    pub fn is_event(&self) -> bool {
        self.id.is_none() && self.method.is_some()
    }
}

/// Well-known RPC method names (UI -> Daemon)
pub mod methods {
    pub const UI_HELLO: &str = "ui.hello";
    pub const UI_HEARTBEAT: &str = "ui.heartbeat";
    pub const UI_CLOSING: &str = "ui.closing";
    pub const WINDOW_SHOW_OR_FOCUS: &str = "window.show_or_focus";
    pub const DAEMON_STATUS: &str = "daemon.status";
    pub const DAEMON_SHUTDOWN: &str = "daemon.shutdown";
    pub const CONFIG_GET: &str = "config.get";
    pub const CONFIG_UPDATE: &str = "config.update";

    pub const ACCOUNT_LIST: &str = "account.list";
    pub const ACCOUNT_ADD: &str = "account.add";
    pub const ACCOUNT_UPDATE: &str = "account.update";
    pub const ACCOUNT_TEST: &str = "account.test";
    pub const ACCOUNT_UPDATE_PROXY: &str = "account.update_proxy";
    pub const ACCOUNT_REMOVE: &str = "account.remove";

    pub const OAUTH_START: &str = "oauth.start";
    pub const OAUTH_POLL: &str = "oauth.poll";

    pub const SYNC_TRIGGER: &str = "sync.trigger";
    pub const SYNC_FETCH_BODY: &str = "sync.fetch_body";
    pub const SYNC_DOWNLOAD_ATTACHMENT: &str = "sync.download_attachment";

    pub const FOLDER_CREATE: &str = "folder.create";
    pub const FOLDER_RENAME: &str = "folder.rename";
    pub const FOLDER_DELETE: &str = "folder.delete";

    pub const MESSAGE_MARK_READ: &str = "message.mark_read";
    pub const MESSAGE_TOGGLE_STAR: &str = "message.toggle_star";
    pub const MESSAGE_MOVE: &str = "message.move";
    pub const MESSAGE_DELETE: &str = "message.delete";
    pub const MESSAGE_SET_ASIDE: &str = "message.set_aside";
    pub const SENDER_TRUST: &str = "sender.trust";

    pub const DRAFT_SAVE: &str = "draft.save";
    pub const DRAFT_DELETE: &str = "draft.delete";

    pub const OUTBOX_ENQUEUE: &str = "outbox.enqueue";
    pub const OUTBOX_UNDO: &str = "outbox.undo";
    pub const OUTBOX_RETRY: &str = "outbox.retry";

    pub const EXPORT_EML: &str = "export.eml";
    pub const UPDATE_CHECK: &str = "update.check";

    pub const CONTACTS_DIRECTORY_LIST: &str = "contacts.directory_list";
    pub const CONTACTS_SYNC: &str = "contacts.sync";

    pub const NOTIFY_TEST: &str = "notify.test";
}

/// Well-known Push Event names (Daemon -> UI)
pub mod events {
    pub const NEW_MAIL: &str = "event.new_mail";
    pub const SYNC_PROGRESS: &str = "event.sync_progress";
    pub const OUTBOX_STATUS: &str = "event.outbox_status";
    pub const OTP_DETECTED: &str = "event.otp_detected";
    pub const DB_CHANGED: &str = "event.db_changed";
    pub const WINDOW_COMMAND: &str = "event.window_command";
}

/// Standard JSON-RPC error codes
pub mod error_codes {
    pub const PARSE_ERROR: i32 = -32700;
    pub const INVALID_REQUEST: i32 = -32600;
    pub const METHOD_NOT_FOUND: i32 = -32601;
    pub const INVALID_PARAMS: i32 = -32602;
    pub const INTERNAL_ERROR: i32 = -32603;
    pub const AUTH_ERROR: i32 = -32001;
    pub const NETWORK_ERROR: i32 = -32002;
    pub const NOT_FOUND: i32 = -32004;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiLifecycleState {
    ActiveVisible,
    HiddenGrace,
    Flushing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyMode {
    Direct,
    System,
    Custom,
}

impl Default for ProxyMode {
    fn default() -> Self {
        Self::Direct
    }
}

impl ProxyMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::System => "system",
            Self::Custom => "custom",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "system" => Self::System,
            "custom" => Self::Custom,
            _ => Self::Direct,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TlsMode {
    Tls,
    Starttls,
}

impl Default for TlsMode {
    fn default() -> Self {
        Self::Tls
    }
}

impl TlsMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Tls => "tls",
            Self::Starttls => "starttls",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "starttls" => Self::Starttls,
            _ => Self::Tls,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthType {
    Password,
    Oauth2,
}

impl Default for AuthType {
    fn default() -> Self {
        Self::Password
    }
}

impl AuthType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Oauth2 => "oauth2",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "oauth2" => Self::Oauth2,
            _ => Self::Password,
        }
    }
}

fn default_sync_mode() -> String {
    "poll_30".to_string()
}

fn default_glass_style() -> String {
    "white-flow".to_string()
}

fn default_glass_intensity() -> u8 {
    65
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub language: String,
    pub theme: String,                   // "system" | "light" | "dark"
    #[serde(default = "default_glass_style")]
    pub glass_style: String,             // "white-flow" | "aurora" | "minimal"
    #[serde(default = "default_glass_intensity")]
    pub glass_intensity: u8,             // 0..=100
    pub close_grace_secs: i64,           // 0 | 30 | 120 | -1 (minimize only)
    pub undo_send_secs: u64,             // 0 | 5 | 10
    pub auto_copy_otp: bool,             // default false
    pub autostart: bool,                 // default false
    pub view_mode: String,               // "threaded" | "flat"
    pub density: String,                 // "comfortable" | "compact"
    pub default_sync_days: i32,          // 30 | 90 | 365 | 0 (all)
    pub check_updates: bool,             // default true
    pub last_update_check_at: i64,
    pub sidebar_width: u32,
    pub list_width: u32,
    pub update_repo: String,             // e.g. "Obj4ct/SeeYouMail"
    pub sync_delete_remote: bool,        // sync permanent deletes to IMAP server (\Deleted + EXPUNGE)
    pub sync_drafts_remote: bool,        // append saved drafts to remote IMAP Drafts folder
    #[serde(default = "default_sync_mode")]
    pub sync_mode: String,               // "poll_180" | "poll_30" | "idle_push"
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            language: "zh-CN".to_string(),
            theme: "system".to_string(),
            glass_style: default_glass_style(),
            glass_intensity: default_glass_intensity(),
            close_grace_secs: 30,
            undo_send_secs: 5,
            auto_copy_otp: false,
            autostart: false,
            view_mode: "threaded".to_string(),
            density: "comfortable".to_string(),
            default_sync_days: 90,
            check_updates: true,
            last_update_check_at: 0,
            sidebar_width: 220,
            list_width: 340,
            update_repo: "Obj4ct/SeeYouMail".to_string(),
            sync_delete_remote: false,
            sync_drafts_remote: false,
            sync_mode: default_sync_mode(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiHelloParams {
    pub pid: u32,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiHelloResult {
    pub daemon_pid: u32,
    pub daemon_version: String,
    pub data_dir: String,
    pub portable: bool,
    pub config: AppConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiHeartbeatParams {
    pub state: UiLifecycleState,
    pub active_message_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiClosingParams {
    pub reason: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ShowWindowParams {
    pub open_message_id: Option<String>,
    pub compose: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStatusResult {
    pub pid: u32,
    pub uptime_secs: u64,
    pub working_set_bytes: u64,
    pub private_bytes: u64,
    pub accounts_total: usize,
    pub active_idle_count: usize,
    pub pending_outbox_count: usize,
    pub data_dir: String,
    pub portable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AckResult {
    pub ok: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountSummary {
    pub id: String,
    pub email: String,
    pub display_name: String,
    pub provider_id: String,
    pub auth_type: AuthType,
    pub imap_host: String,
    pub imap_port: u16,
    pub imap_tls: TlsMode,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_tls: TlsMode,
    pub proxy_mode: ProxyMode,
    pub proxy_url: Option<String>,
    pub sync_days: i32,
    pub enabled: bool,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountAddParams {
    pub email: String,
    pub display_name: String,
    pub provider_id: String,
    pub auth_type: AuthType,
    pub imap_host: String,
    pub imap_port: u16,
    pub imap_tls: TlsMode,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_tls: TlsMode,
    #[serde(default)]
    pub proxy_mode: ProxyMode,
    pub proxy_url: Option<String>,
    #[serde(default = "default_sync_days")]
    pub sync_days: i32,
    /// Password or app authorization code (for Password auth)
    pub password: Option<String>,
    /// Completed OAuth session id (for OAuth2 auth)
    pub oauth_session_id: Option<String>,
    /// Optional custom OAuth client ID
    pub oauth_client_id: Option<String>,
    /// Optional custom OAuth client secret
    pub oauth_client_secret: Option<String>,
    /// Skip live server connection test (useful for offline/demo setup)
    #[serde(default)]
    pub skip_verify: bool,
}

fn default_sync_days() -> i32 {
    90
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountUpdateParams {
    pub account_id: String,
    pub display_name: Option<String>,
    pub proxy_mode: Option<ProxyMode>,
    pub proxy_url: Option<String>,
    pub sync_days: Option<i32>,
    pub enabled: Option<bool>,
    pub password: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountTestParams {
    pub email: String,
    pub provider_id: String,
    pub auth_type: AuthType,
    pub imap_host: String,
    pub imap_port: u16,
    pub imap_tls: TlsMode,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_tls: TlsMode,
    #[serde(default)]
    pub proxy_mode: ProxyMode,
    pub proxy_url: Option<String>,
    pub password: Option<String>,
    pub oauth_session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountTestResult {
    pub ok: bool,
    pub imap_ok: bool,
    pub smtp_ok: bool,
    pub message: String,
    pub folders_found: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountUpdateProxyParams {
    pub account_id: String,
    pub proxy_mode: ProxyMode,
    pub proxy_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountIdParams {
    pub account_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthStartParams {
    pub provider_id: String,
    pub email_hint: Option<String>,
    pub client_id: String,
    pub client_secret: Option<String>,
    #[serde(default)]
    pub proxy_mode: ProxyMode,
    pub proxy_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthStartResult {
    pub session_id: String,
    pub auth_url: String,
    pub redirect_uri: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthPollParams {
    pub session_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthPollResult {
    pub status: String, // "pending" | "completed" | "failed" | "expired"
    pub email: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncTriggerParams {
    pub account_id: Option<String>,
    pub folder_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolderCreateParams {
    pub account_id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolderCreateResult {
    pub folder_id: String,
    pub remote_name: String,
    pub display_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolderRenameParams {
    pub folder_id: String,
    pub new_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolderDeleteParams {
    pub folder_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DirectoryContact {
    pub id: String,
    pub account_id: String,
    pub email: String,
    pub display_name: String,
    pub group_path: String,
    pub title: String,
    pub phone: String,
    /// "carddav" | "domain_inferred"
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountDirectory {
    pub account_id: String,
    pub account_email: String,
    pub account_display_name: String,
    pub domain: String,
    pub is_enterprise_domain: bool,
    pub synced_count: usize,
    pub inferred_count: usize,
    pub contacts: Vec<DirectoryContact>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ContactsSyncParams {
    pub account_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContactsSyncResult {
    pub synced_accounts: usize,
    pub total_contacts: usize,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FetchBodyParams {
    pub message_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadAttachmentParams {
    pub attachment_id: String,
    pub save_to: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadAttachmentResult {
    pub local_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageIdsFlagParams {
    pub message_ids: Vec<String>,
    pub value: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageMoveParams {
    pub message_ids: Vec<String>,
    pub target_folder_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageDeleteParams {
    pub message_ids: Vec<String>,
    #[serde(default)]
    pub permanent: bool,
    /// When permanent=true, override global sync_delete_remote for this call if set.
    #[serde(default)]
    pub sync_remote: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageSetAsideParams {
    pub message_id: String,
    pub is_set_aside: bool,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SenderTrustParams {
    pub match_type: String, // "email" | "domain"
    pub match_value: String,
    pub trust: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DraftAttachmentInput {
    pub filename: String,
    pub mime_type: String,
    pub path: String,
    #[serde(default)]
    pub content_id: Option<String>,
    #[serde(default)]
    pub is_inline: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DraftSaveParams {
    pub draft_id: Option<String>,
    pub account_id: String,
    pub to: Vec<String>,
    #[serde(default)]
    pub cc: Vec<String>,
    #[serde(default)]
    pub bcc: Vec<String>,
    pub subject: String,
    pub html_body: String,
    pub text_body: String,
    pub in_reply_to: Option<String>,
    pub references: Option<String>,
    #[serde(default)]
    pub attachments: Vec<DraftAttachmentInput>,
    /// Override global sync_drafts_remote for this save call if set.
    #[serde(default)]
    pub sync_remote: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DraftSaveResult {
    pub draft_id: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DraftDeleteParams {
    pub draft_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboxEnqueueParams {
    pub account_id: String,
    pub draft_id: Option<String>,
    pub to: Vec<String>,
    #[serde(default)]
    pub cc: Vec<String>,
    #[serde(default)]
    pub bcc: Vec<String>,
    pub subject: String,
    pub html_body: String,
    pub text_body: String,
    pub in_reply_to: Option<String>,
    pub references: Option<String>,
    #[serde(default)]
    pub attachments: Vec<DraftAttachmentInput>,
    pub undo_secs_override: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboxEnqueueResult {
    pub outbox_id: String,
    pub idempotency_key: String,
    pub send_after_at: i64,
    pub undo_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboxIdParams {
    pub outbox_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboxUndoResult {
    pub cancelled: bool,
    pub draft_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportEmlParams {
    pub message_ids: Vec<String>,
    pub target_dir: String,
    #[serde(default)]
    pub as_zip: bool,
    pub zip_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportEmlResult {
    pub exported_count: usize,
    pub output_paths: Vec<String>,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCheckResult {
    pub has_update: bool,
    pub current_version: String,
    pub latest_version: Option<String>,
    pub release_notes: Option<String>,
    pub download_url: Option<String>,
    pub sha256: Option<String>,
    pub checked_at: i64,
}

// --- Push Events (Daemon -> UI) ---

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewMailEvent {
    pub account_id: String,
    pub folder_id: String,
    pub message_id: String,
    pub subject: String,
    pub from_name: String,
    pub from_addr: String,
    pub otp_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncProgressEvent {
    pub account_id: String,
    pub folder_id: Option<String>,
    pub phase: String, // "connecting" | "folders" | "headers" | "bodies" | "idle" | "error"
    pub synced: usize,
    pub total: usize,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboxStatusEvent {
    pub outbox_id: String,
    pub account_id: String,
    pub status: String, // "pending_undo" | "queued" | "sending" | "retry_wait" | "sent" | "failed" | "cancelled"
    pub retry_count: i32,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OtpDetectedEvent {
    pub message_id: String,
    pub code: String,
    pub sender_name: String,
    pub subject: String,
    pub auto_copied: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbChangedEvent {
    pub tables: Vec<String>,
    pub account_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowCommandEvent {
    pub focus: bool,
    pub open_message_id: Option<String>,
    pub compose: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_roundtrip_works() {
        let req = RpcPacket::request(42, methods::UI_HELLO, serde_json::json!({"pid": 1234}));
        let frame = encode_frame(&req).expect("encode");
        let len = u32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]) as usize;
        assert_eq!(len, frame.len() - 4);
        let decoded: RpcPacket = decode_payload(&frame[4..]).expect("decode");
        assert_eq!(decoded.id, Some(42));
        assert_eq!(decoded.method.as_deref(), Some(methods::UI_HELLO));
        assert!(decoded.is_request());
    }
}
