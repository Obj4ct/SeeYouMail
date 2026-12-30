use std::path::Path;

use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use seeyoumail_proto::{
    AccountDirectory, AccountSummary, AuthType, DirectoryContact, ProxyMode, TlsMode,
};

use crate::blobs::BlobStore;
use crate::carddav::{extract_email_domain, is_public_email_domain, FetchedCardDavContact};
use crate::mime::{MailAddress, ParsedAttachmentMeta, ParsedMessage};
use crate::Result;

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS accounts (
    id              TEXT PRIMARY KEY,
    email           TEXT NOT NULL UNIQUE,
    display_name    TEXT NOT NULL,
    provider_id     TEXT NOT NULL,
    auth_type       TEXT NOT NULL,
    imap_host       TEXT NOT NULL,
    imap_port       INTEGER NOT NULL,
    imap_tls        TEXT NOT NULL,
    smtp_host       TEXT NOT NULL,
    smtp_port       INTEGER NOT NULL,
    smtp_tls        TEXT NOT NULL,
    proxy_mode      TEXT NOT NULL DEFAULT 'direct',
    proxy_url       TEXT,
    sync_days       INTEGER NOT NULL DEFAULT 90,
    secret_ref      TEXT NOT NULL,
    enabled         INTEGER NOT NULL DEFAULT 1,
    created_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS folders (
    id              TEXT PRIMARY KEY,
    account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    remote_name     TEXT NOT NULL,
    display_name    TEXT NOT NULL,
    role            TEXT,
    uid_validity    INTEGER,
    highest_modseq  INTEGER,
    last_synced_uid INTEGER DEFAULT 0,
    unread_count    INTEGER NOT NULL DEFAULT 0,
    UNIQUE(account_id, remote_name)
);

CREATE TABLE IF NOT EXISTS messages (
    id              TEXT PRIMARY KEY,
    account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    folder_id       TEXT NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    remote_uid      INTEGER NOT NULL,
    message_id_hdr  TEXT,
    in_reply_to     TEXT,
    references_hdr  TEXT,
    thread_key      TEXT NOT NULL,
    subject         TEXT NOT NULL DEFAULT '',
    from_name       TEXT NOT NULL DEFAULT '',
    from_addr       TEXT NOT NULL,
    to_json         TEXT NOT NULL DEFAULT '[]',
    cc_json         TEXT NOT NULL DEFAULT '[]',
    snippet         TEXT NOT NULL DEFAULT '',
    sent_at         INTEGER NOT NULL,
    received_at     INTEGER NOT NULL,
    is_read         INTEGER NOT NULL DEFAULT 0,
    is_starred      INTEGER NOT NULL DEFAULT 0,
    is_set_aside    INTEGER NOT NULL DEFAULT 0,
    set_aside_at    INTEGER,
    set_aside_note  TEXT,
    has_attachments INTEGER NOT NULL DEFAULT 0,
    body_synced     INTEGER NOT NULL DEFAULT 0,
    otp_code        TEXT,
    size_bytes      INTEGER NOT NULL DEFAULT 0,
    UNIQUE(folder_id, remote_uid)
);

CREATE INDEX IF NOT EXISTS idx_messages_folder_received
    ON messages(folder_id, received_at DESC);
CREATE INDEX IF NOT EXISTS idx_messages_account_received
    ON messages(account_id, received_at DESC);
CREATE INDEX IF NOT EXISTS idx_messages_thread
    ON messages(thread_key, received_at ASC);
CREATE INDEX IF NOT EXISTS idx_messages_unread
    ON messages(is_read, received_at DESC);
CREATE INDEX IF NOT EXISTS idx_messages_starred
    ON messages(is_starred, received_at DESC);
CREATE INDEX IF NOT EXISTS idx_messages_set_aside
    ON messages(is_set_aside, set_aside_at DESC);

CREATE TABLE IF NOT EXISTS message_bodies (
    message_id      TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    text_plain      TEXT,
    html_sanitized  TEXT,
    raw_eml_blob    TEXT,
    has_remote_imgs INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS attachments (
    id              TEXT PRIMARY KEY,
    message_id      TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    part_id         TEXT NOT NULL,
    filename        TEXT NOT NULL,
    mime_type       TEXT NOT NULL,
    content_id      TEXT,
    size_bytes      INTEGER NOT NULL,
    is_inline       INTEGER NOT NULL DEFAULT 0,
    local_blob_path TEXT
);

CREATE INDEX IF NOT EXISTS idx_attachments_msg ON attachments(message_id);

CREATE TABLE IF NOT EXISTS drafts (
    id              TEXT PRIMARY KEY,
    account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    to_json         TEXT NOT NULL DEFAULT '[]',
    cc_json         TEXT NOT NULL DEFAULT '[]',
    bcc_json        TEXT NOT NULL DEFAULT '[]',
    subject         TEXT NOT NULL DEFAULT '',
    html_body       TEXT NOT NULL DEFAULT '',
    text_body       TEXT NOT NULL DEFAULT '',
    in_reply_to     TEXT,
    references_hdr  TEXT,
    attachments_json TEXT NOT NULL DEFAULT '[]',
    updated_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS outbox_queue (
    id               TEXT PRIMARY KEY,
    account_id       TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    idempotency_key  TEXT NOT NULL UNIQUE,
    raw_rfc5322_blob TEXT NOT NULL,
    recipients_json  TEXT NOT NULL,
    draft_id         TEXT,
    status           TEXT NOT NULL,
    send_after_at    INTEGER NOT NULL,
    retry_count      INTEGER NOT NULL DEFAULT 0,
    last_error       TEXT,
    created_at       INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_outbox_status_send_after
    ON outbox_queue(status, send_after_at ASC);

CREATE TABLE IF NOT EXISTS trusted_senders (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    match_type  TEXT NOT NULL,
    match_value TEXT NOT NULL UNIQUE,
    created_at  INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS ui_session_state (
    key        TEXT PRIMARY KEY,
    value_json TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS pending_remote_ops (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id    TEXT NOT NULL,
    op_type       TEXT NOT NULL,
    folder_name   TEXT NOT NULL,
    target_folder TEXT,
    uids_json     TEXT NOT NULL,
    bool_val      INTEGER NOT NULL DEFAULT 0,
    attempts      INTEGER NOT NULL DEFAULT 0,
    created_at    INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_pending_remote_ops_acc
    ON pending_remote_ops(account_id, id ASC);

CREATE TABLE IF NOT EXISTS directory_contacts (
    id           TEXT PRIMARY KEY,
    account_id   TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    email        TEXT NOT NULL,
    display_name TEXT NOT NULL DEFAULT '',
    group_path   TEXT NOT NULL DEFAULT '',
    title        TEXT NOT NULL DEFAULT '',
    phone        TEXT NOT NULL DEFAULT '',
    source       TEXT NOT NULL DEFAULT 'carddav',
    updated_at   INTEGER NOT NULL,
    UNIQUE(account_id, email, group_path)
);

CREATE INDEX IF NOT EXISTS idx_directory_contacts_acc
    ON directory_contacts(account_id, group_path, display_name);

CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
    subject, from_name, from_addr, snippet, text_plain,
    content='', tokenize='trigram'
);
"#;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolderRow {
    pub id: String,
    pub account_id: String,
    pub remote_name: String,
    pub display_name: String,
    pub role: Option<String>,
    pub unread_count: i64,
    pub total_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageListItem {
    pub id: String,
    pub account_id: String,
    pub folder_id: String,
    pub thread_key: String,
    pub thread_count: i64,
    pub subject: String,
    pub from_name: String,
    pub from_addr: String,
    pub to_display: String,
    pub snippet: String,
    pub sent_at: i64,
    pub received_at: i64,
    pub is_read: bool,
    pub is_starred: bool,
    pub is_set_aside: bool,
    pub set_aside_note: Option<String>,
    pub has_attachments: bool,
    pub body_synced: bool,
    pub otp_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttachmentDetail {
    pub id: String,
    pub message_id: String,
    pub part_id: String,
    pub filename: String,
    pub mime_type: String,
    pub content_id: Option<String>,
    pub size_bytes: i64,
    pub is_inline: bool,
    pub local_blob_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageDetail {
    pub id: String,
    pub account_id: String,
    pub folder_id: String,
    pub remote_uid: i64,
    pub message_id_hdr: Option<String>,
    pub in_reply_to: Option<String>,
    pub references_hdr: Option<String>,
    pub thread_key: String,
    pub subject: String,
    pub from_name: String,
    pub from_addr: String,
    pub to_json: String,
    pub cc_json: String,
    pub snippet: String,
    pub sent_at: i64,
    pub received_at: i64,
    pub is_read: bool,
    pub is_starred: bool,
    pub is_set_aside: bool,
    pub set_aside_note: Option<String>,
    pub has_attachments: bool,
    pub body_synced: bool,
    pub otp_code: Option<String>,
    pub text_plain: String,
    pub html_sanitized: String,
    pub has_remote_imgs: bool,
    pub sender_trusted: bool,
    pub attachments: Vec<AttachmentDetail>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DraftRow {
    pub id: String,
    pub account_id: String,
    pub to_json: String,
    pub cc_json: String,
    pub bcc_json: String,
    pub subject: String,
    pub html_body: String,
    pub text_body: String,
    pub in_reply_to: Option<String>,
    pub references_hdr: Option<String>,
    pub attachments_json: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboxRow {
    pub id: String,
    pub account_id: String,
    pub idempotency_key: String,
    pub raw_rfc5322_blob: String,
    pub recipients_json: String,
    pub draft_id: Option<String>,
    pub status: String,
    pub send_after_at: i64,
    pub retry_count: i32,
    pub last_error: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SidebarCounts {
    pub unified_unread: i64,
    pub set_aside_count: i64,
    pub starred_count: i64,
    pub drafts_count: i64,
    pub outbox_pending: i64,
}

/// Strictly bounded single-writer SQLite connection used ONLY by `seeyoumail-daemon.exe`.
/// Enforces `cache_size = -512` (512 KB), `mmap_size = 0`, `temp_store = FILE`.
pub fn open_daemon_writer(db_path: &Path) -> Result<Connection> {
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let conn = Connection::open(db_path)?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;
         PRAGMA cache_size = -512;
         PRAGMA mmap_size = 0;
         PRAGMA temp_store = FILE;
         PRAGMA busy_timeout = 5000;",
    )?;
    conn.execute_batch(SCHEMA_SQL)?;
    // Incremental migrations for existing databases (ignore duplicate column errors)
    let _ = conn.execute("ALTER TABLE drafts ADD COLUMN remote_draft_uid INTEGER", []);
    let _ = conn.execute("ALTER TABLE drafts ADD COLUMN remote_draft_folder TEXT", []);
    Ok(conn)
}

#[derive(Debug, Clone)]
pub struct PendingRemoteOp {
    pub id: i64,
    pub account_id: String,
    pub op_type: String,
    pub folder_name: String,
    pub target_folder: Option<String>,
    pub uids: Vec<u32>,
    pub bool_val: bool,
    pub attempts: i64,
}

pub fn enqueue_pending_remote_op(
    conn: &Connection,
    account_id: &str,
    op_type: &str,
    folder_name: &str,
    target_folder: Option<&str>,
    uids: &[u32],
    bool_val: bool,
) -> Result<()> {
    if uids.is_empty() {
        return Ok(());
    }
    let uids_json = serde_json::to_string(uids).unwrap_or_else(|_| "[]".to_string());
    conn.execute(
        "INSERT INTO pending_remote_ops (account_id, op_type, folder_name, target_folder, uids_json, bool_val, attempts, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7)",
        params![
            account_id,
            op_type,
            folder_name,
            target_folder,
            uids_json,
            if bool_val { 1 } else { 0 },
            now_unix()
        ],
    )?;
    Ok(())
}

pub fn list_pending_remote_ops(conn: &Connection, account_id: &str) -> Result<Vec<PendingRemoteOp>> {
    let mut stmt = conn.prepare(
        "SELECT id, account_id, op_type, folder_name, target_folder, uids_json, bool_val, attempts
         FROM pending_remote_ops
         WHERE account_id = ?1
         ORDER BY id ASC",
    )?;
    let rows = stmt
        .query_map(params![account_id], |r| {
            let uids_str: String = r.get(5)?;
            let uids: Vec<u32> = serde_json::from_str(&uids_str).unwrap_or_default();
            Ok(PendingRemoteOp {
                id: r.get(0)?,
                account_id: r.get(1)?,
                op_type: r.get(2)?,
                folder_name: r.get(3)?,
                target_folder: r.get(4)?,
                uids,
                bool_val: r.get::<_, i64>(6)? != 0,
                attempts: r.get(7)?,
            })
        })?
        .filter_map(|x| x.ok())
        .collect();
    Ok(rows)
}

pub fn delete_pending_remote_op(conn: &Connection, id: i64) -> Result<()> {
    conn.execute("DELETE FROM pending_remote_ops WHERE id = ?1", params![id])?;
    Ok(())
}

pub fn bump_pending_remote_op_attempt(conn: &Connection, id: i64) -> Result<()> {
    conn.execute(
        "UPDATE pending_remote_ops SET attempts = attempts + 1 WHERE id = ?1",
        params![id],
    )?;
    Ok(())
}

/// Release SQLite page cache back to OS immediately after a sync or IPC write.
pub fn shrink_memory(conn: &Connection) {
    let _ = conn.execute_batch("PRAGMA shrink_memory;");
}

/// Concurrent read-only SQLite connection used ONLY by `seeyoumail-ui.exe`.
pub fn open_ui_reader(db_path: &Path) -> Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(db_path, flags)?;
    conn.execute_batch(
        "PRAGMA query_only = ON;
         PRAGMA busy_timeout = 3000;
         PRAGMA cache_size = -4096;",
    )?;
    Ok(conn)
}

pub fn now_unix() -> i64 {
    chrono::Utc::now().timestamp()
}

pub fn upsert_account(conn: &Connection, acc: &AccountSummary, secret_ref: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO accounts (
            id, email, display_name, provider_id, auth_type,
            imap_host, imap_port, imap_tls, smtp_host, smtp_port, smtp_tls,
            proxy_mode, proxy_url, sync_days, secret_ref, enabled, created_at
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
        ON CONFLICT(email) DO UPDATE SET
            display_name = excluded.display_name,
            provider_id = excluded.provider_id,
            auth_type = excluded.auth_type,
            imap_host = excluded.imap_host,
            imap_port = excluded.imap_port,
            imap_tls = excluded.imap_tls,
            smtp_host = excluded.smtp_host,
            smtp_port = excluded.smtp_port,
            smtp_tls = excluded.smtp_tls,
            proxy_mode = excluded.proxy_mode,
            proxy_url = excluded.proxy_url,
            sync_days = excluded.sync_days,
            secret_ref = excluded.secret_ref,
            enabled = excluded.enabled",
        params![
            acc.id,
            acc.email,
            acc.display_name,
            acc.provider_id,
            acc.auth_type.as_str(),
            acc.imap_host,
            acc.imap_port as i64,
            acc.imap_tls.as_str(),
            acc.smtp_host,
            acc.smtp_port as i64,
            acc.smtp_tls.as_str(),
            acc.proxy_mode.as_str(),
            acc.proxy_url,
            acc.sync_days,
            secret_ref,
            if acc.enabled { 1 } else { 0 },
            acc.created_at
        ],
    )?;
    Ok(())
}

pub fn list_accounts(conn: &Connection) -> Result<Vec<AccountSummary>> {
    let mut stmt = conn.prepare(
        "SELECT id, email, display_name, provider_id, auth_type,
                imap_host, imap_port, imap_tls, smtp_host, smtp_port, smtp_tls,
                proxy_mode, proxy_url, sync_days, enabled, created_at
         FROM accounts ORDER BY created_at ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(AccountSummary {
            id: row.get(0)?,
            email: row.get(1)?,
            display_name: row.get(2)?,
            provider_id: row.get(3)?,
            auth_type: AuthType::parse(&row.get::<_, String>(4)?),
            imap_host: row.get(5)?,
            imap_port: row.get::<_, i64>(6)? as u16,
            imap_tls: TlsMode::parse(&row.get::<_, String>(7)?),
            smtp_host: row.get(8)?,
            smtp_port: row.get::<_, i64>(9)? as u16,
            smtp_tls: TlsMode::parse(&row.get::<_, String>(10)?),
            proxy_mode: ProxyMode::parse(&row.get::<_, String>(11)?),
            proxy_url: row.get(12)?,
            sync_days: row.get(13)?,
            enabled: row.get::<_, i64>(14)? != 0,
            created_at: row.get(15)?,
        })
    })?;
    Ok(rows.filter_map(|r| r.ok()).collect())
}

pub fn get_account(conn: &Connection, account_id: &str) -> Result<Option<(AccountSummary, String)>> {
    conn.query_row(
        "SELECT id, email, display_name, provider_id, auth_type,
                imap_host, imap_port, imap_tls, smtp_host, smtp_port, smtp_tls,
                proxy_mode, proxy_url, sync_days, enabled, created_at, secret_ref
         FROM accounts WHERE id = ?1",
        params![account_id],
        |row| {
            Ok((
                AccountSummary {
                    id: row.get(0)?,
                    email: row.get(1)?,
                    display_name: row.get(2)?,
                    provider_id: row.get(3)?,
                    auth_type: AuthType::parse(&row.get::<_, String>(4)?),
                    imap_host: row.get(5)?,
                    imap_port: row.get::<_, i64>(6)? as u16,
                    imap_tls: TlsMode::parse(&row.get::<_, String>(7)?),
                    smtp_host: row.get(8)?,
                    smtp_port: row.get::<_, i64>(9)? as u16,
                    smtp_tls: TlsMode::parse(&row.get::<_, String>(10)?),
                    proxy_mode: ProxyMode::parse(&row.get::<_, String>(11)?),
                    proxy_url: row.get(12)?,
                    sync_days: row.get(13)?,
                    enabled: row.get::<_, i64>(14)? != 0,
                    created_at: row.get(15)?,
                },
                row.get(16)?,
            ))
        },
    )
    .optional()
    .map_err(Into::into)
}

pub fn ensure_folder(
    conn: &Connection,
    account_id: &str,
    remote_name: &str,
    display_name: &str,
    role: Option<&str>,
) -> Result<String> {
    if let Some(id) = conn
        .query_row(
            "SELECT id FROM folders WHERE account_id = ?1 AND remote_name = ?2",
            params![account_id, remote_name],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        return Ok(id);
    }
    let id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO folders (id, account_id, remote_name, display_name, role)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, account_id, remote_name, display_name, role],
    )?;
    Ok(id)
}

pub fn list_folders(conn: &Connection, account_id: Option<&str>) -> Result<Vec<FolderRow>> {
    let sql = if account_id.is_some() {
        "SELECT f.id, f.account_id, f.remote_name, f.display_name, f.role,
                (SELECT COUNT(*) FROM messages m WHERE m.folder_id = f.id AND m.is_read = 0),
                (SELECT COUNT(*) FROM messages m WHERE m.folder_id = f.id)
         FROM folders f WHERE f.account_id = ?1
         ORDER BY CASE f.role
            WHEN 'inbox' THEN 1 WHEN 'sent' THEN 2 WHEN 'drafts' THEN 3
            WHEN 'archive' THEN 4 WHEN 'junk' THEN 5 WHEN 'trash' THEN 6 ELSE 9 END, f.display_name"
    } else {
        "SELECT f.id, f.account_id, f.remote_name, f.display_name, f.role,
                (SELECT COUNT(*) FROM messages m WHERE m.folder_id = f.id AND m.is_read = 0),
                (SELECT COUNT(*) FROM messages m WHERE m.folder_id = f.id)
         FROM folders f
         ORDER BY f.account_id, CASE f.role
            WHEN 'inbox' THEN 1 WHEN 'sent' THEN 2 WHEN 'drafts' THEN 3
            WHEN 'archive' THEN 4 WHEN 'junk' THEN 5 WHEN 'trash' THEN 6 ELSE 9 END, f.display_name"
    };
    let mut stmt = conn.prepare(sql)?;
    let map_row = |row: &rusqlite::Row<'_>| {
        Ok(FolderRow {
            id: row.get(0)?,
            account_id: row.get(1)?,
            remote_name: row.get(2)?,
            display_name: row.get(3)?,
            role: row.get(4)?,
            unread_count: row.get(5)?,
            total_count: row.get(6)?,
        })
    };
    let out = if let Some(acc) = account_id {
        stmt.query_map(params![acc], map_row)?
            .filter_map(|r| r.ok())
            .collect()
    } else {
        stmt.query_map([], map_row)?
            .filter_map(|r| r.ok())
            .collect()
    };
    Ok(out)
}

pub fn get_sidebar_counts(conn: &Connection) -> Result<SidebarCounts> {
    let unified_unread: i64 = conn.query_row(
        "SELECT COUNT(*) FROM messages m JOIN folders f ON m.folder_id = f.id
         WHERE f.role = 'inbox' AND m.is_read = 0",
        [],
        |r| r.get(0),
    )?;
    let set_aside_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM messages WHERE is_set_aside = 1",
        [],
        |r| r.get(0),
    )?;
    let starred_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM messages WHERE is_starred = 1",
        [],
        |r| r.get(0),
    )?;
    let drafts_count: i64 =
        conn.query_row("SELECT COUNT(*) FROM drafts", [], |r| r.get(0))?;
    let outbox_pending: i64 = conn.query_row(
        "SELECT COUNT(*) FROM outbox_queue WHERE status IN ('pending_undo','queued','sending','retry_wait')",
        [],
        |r| r.get(0),
    )?;
    Ok(SidebarCounts {
        unified_unread,
        set_aside_count,
        starred_count,
        drafts_count,
        outbox_pending,
    })
}

pub fn is_sender_trusted(conn: &Connection, from_addr: &str) -> bool {
    let lower = from_addr.trim().to_ascii_lowercase();
    let domain = lower.rsplit('@').next().unwrap_or("");
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM trusted_senders
             WHERE (match_type = 'email' AND match_value = ?1)
                OR (match_type = 'domain' AND match_value = ?2)
             LIMIT 1",
            params![lower, domain],
            |r| r.get(0),
        )
        .optional()
        .unwrap_or(None);
    exists.is_some()
}

pub fn set_sender_trust(
    conn: &Connection,
    match_type: &str,
    match_value: &str,
    trust: bool,
) -> Result<()> {
    let val = match_value.trim().to_ascii_lowercase();
    if trust {
        conn.execute(
            "INSERT OR IGNORE INTO trusted_senders (match_type, match_value, created_at)
             VALUES (?1, ?2, ?3)",
            params![match_type, val, now_unix()],
        )?;
    } else {
        conn.execute(
            "DELETE FROM trusted_senders WHERE match_type = ?1 AND match_value = ?2",
            params![match_type, val],
        )?;
    }
    Ok(())
}

pub fn insert_parsed_message(
    conn: &Connection,
    blobs: &BlobStore,
    account_id: &str,
    folder_id: &str,
    remote_uid: u32,
    is_read: bool,
    is_starred: bool,
    parsed: &ParsedMessage,
    body_synced: bool,
    raw_eml_blob: Option<&str>,
    otp_code: Option<&str>,
) -> Result<String> {
    let id = uuid::Uuid::new_v4().to_string();
    let to_json = serde_json::to_string(&parsed.to).unwrap_or_else(|_| "[]".to_string());
    let cc_json = serde_json::to_string(&parsed.cc).unwrap_or_else(|_| "[]".to_string());
    let received_at = parsed.sent_at;

    let inserted = conn.execute(
        "INSERT OR IGNORE INTO messages (
            id, account_id, folder_id, remote_uid, message_id_hdr, in_reply_to, references_hdr,
            thread_key, subject, from_name, from_addr, to_json, cc_json, snippet,
            sent_at, received_at, is_read, is_starred, has_attachments, body_synced, otp_code, size_bytes
        ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22)",
        params![
            id,
            account_id,
            folder_id,
            remote_uid as i64,
            parsed.message_id_hdr,
            parsed.in_reply_to,
            parsed.references_hdr,
            parsed.thread_key,
            parsed.subject,
            parsed.from_name,
            parsed.from_addr,
            to_json,
            cc_json,
            parsed.snippet,
            parsed.sent_at,
            received_at,
            if is_read { 1 } else { 0 },
            if is_starred { 1 } else { 0 },
            if parsed.has_attachments { 1 } else { 0 },
            if body_synced { 1 } else { 0 },
            otp_code,
            parsed.size_bytes as i64
        ],
    )?;

    if inserted == 0 {
        // Already exists; return existing ID
        let existing: String = conn.query_row(
            "SELECT id FROM messages WHERE folder_id = ?1 AND remote_uid = ?2",
            params![folder_id, remote_uid as i64],
            |r| r.get(0),
        )?;
        return Ok(existing);
    }

    let rowid = conn.last_insert_rowid();

    if body_synced {
        let html_source = parsed
            .html_raw
            .clone()
            .unwrap_or_else(|| crate::sanitize::plain_text_to_html(&parsed.text_plain));
        let sanitized = crate::sanitize::sanitize_email_html(&html_source, true);
        let stored_html = blobs.store_html_or_inline(&sanitized.html)?;

        conn.execute(
            "INSERT OR REPLACE INTO message_bodies (message_id, text_plain, html_sanitized, raw_eml_blob, has_remote_imgs)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                id,
                parsed.text_plain,
                stored_html,
                raw_eml_blob,
                if sanitized.has_remote_imgs { 1 } else { 0 }
            ],
        )?;
    }

    for att in &parsed.attachments {
        insert_attachment_meta(conn, &id, att)?;
    }

    // Index in FTS5 trigram table (contentless; rowid matches messages.rowid)
    let _ = conn.execute(
        "INSERT INTO messages_fts(rowid, subject, from_name, from_addr, snippet, text_plain)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            rowid,
            parsed.subject,
            parsed.from_name,
            parsed.from_addr,
            parsed.snippet,
            if body_synced { &parsed.text_plain } else { "" }
        ],
    );

    Ok(id)
}

fn insert_attachment_meta(
    conn: &Connection,
    message_id: &str,
    att: &ParsedAttachmentMeta,
) -> Result<()> {
    let att_id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO attachments (id, message_id, part_id, filename, mime_type, content_id, size_bytes, is_inline)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            att_id,
            message_id,
            att.part_id,
            att.filename,
            att.mime_type,
            att.content_id,
            att.size_bytes as i64,
            if att.is_inline { 1 } else { 0 }
        ],
    )?;
    Ok(())
}

/// Query message list with view mode (`unified_inbox`, `set_aside`, `starred`, `sent`, `folder`),
/// filter (`all`, `unread`, `has_attachments`), and optional threading (`GROUP BY thread_key`).
pub fn query_messages(
    conn: &Connection,
    scope: &str,
    folder_id: Option<&str>,
    account_id: Option<&str>,
    filter: &str,
    threaded: bool,
    limit: i64,
    offset: i64,
) -> Result<Vec<MessageListItem>> {
    let mut clauses = Vec::new();
    let mut binds: Vec<rusqlite::types::Value> = Vec::new();

    match scope {
        "unified_inbox" => {
            clauses.push("f.role = 'inbox'".to_string());
        }
        "set_aside" => {
            clauses.push("m.is_set_aside = 1".to_string());
        }
        "starred" => {
            clauses.push("m.is_starred = 1".to_string());
        }
        "sent" => {
            clauses.push("f.role = 'sent'".to_string());
        }
        "trash" => {
            clauses.push("f.role = 'trash'".to_string());
        }
        "junk" => {
            clauses.push("f.role = 'junk'".to_string());
        }
        "folder" => {
            if let Some(fid) = folder_id {
                clauses.push("m.folder_id = ?".to_string());
                binds.push(fid.to_string().into());
            }
        }
        _ => {}
    }

    if let Some(acc) = account_id {
        if !acc.is_empty() && scope != "folder" {
            clauses.push("m.account_id = ?".to_string());
            binds.push(acc.to_string().into());
        }
    }

    match filter {
        "unread" => clauses.push("m.is_read = 0".to_string()),
        "attachments" | "has_attachments" => clauses.push("m.has_attachments = 1".to_string()),
        _ => {}
    }

    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };

    let sql = if threaded {
        format!(
            "SELECT m.id, m.account_id, m.folder_id, m.thread_key, COUNT(*) AS thread_count,
                    m.subject, m.from_name, m.from_addr, m.snippet, m.sent_at, MAX(m.received_at) AS max_rx,
                    MIN(m.is_read) AS all_read, MAX(m.is_starred) AS any_star, MAX(m.is_set_aside) AS any_aside,
                    m.set_aside_note, MAX(m.has_attachments) AS any_att, MAX(m.body_synced) AS any_body,
                    m.otp_code, m.to_json
             FROM messages m
             JOIN folders f ON m.folder_id = f.id
             {where_sql}
             GROUP BY m.thread_key
             ORDER BY max_rx DESC
             LIMIT ? OFFSET ?"
        )
    } else {
        format!(
            "SELECT m.id, m.account_id, m.folder_id, m.thread_key, 1 AS thread_count,
                    m.subject, m.from_name, m.from_addr, m.snippet, m.sent_at, m.received_at,
                    m.is_read, m.is_starred, m.is_set_aside,
                    m.set_aside_note, m.has_attachments, m.body_synced,
                    m.otp_code, m.to_json
             FROM messages m
             JOIN folders f ON m.folder_id = f.id
             {where_sql}
             ORDER BY m.received_at DESC
             LIMIT ? OFFSET ?"
        )
    };

    binds.push(limit.into());
    binds.push(offset.into());

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(binds), map_list_item)?;
    Ok(rows.filter_map(|r| r.ok()).collect())
}

/// Fast local Chinese + English search:
/// - Queries >= 3 chars hit SQLite FTS5 `trigram` index (< 30ms for 50k emails).
/// - Short queries (1-2 chars, e.g. "发票") fall back to indexed `LIKE` scan.
pub fn search_messages(conn: &Connection, query: &str, limit: i64) -> Result<Vec<MessageListItem>> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }

    let char_count = q.chars().count();
    if char_count >= 3 {
        let escaped = q.replace('"', "\"\"");
        let fts_query = format!("\"{escaped}\"");
        let mut stmt = conn.prepare(
            "SELECT m.id, m.account_id, m.folder_id, m.thread_key, 1 AS thread_count,
                    m.subject, m.from_name, m.from_addr, m.snippet, m.sent_at, m.received_at,
                    m.is_read, m.is_starred, m.is_set_aside, m.set_aside_note,
                    m.has_attachments, m.body_synced, m.otp_code, m.to_json
             FROM messages_fts
             JOIN messages m ON m.rowid = messages_fts.rowid
             WHERE messages_fts MATCH ?1
             ORDER BY m.received_at DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![fts_query, limit], map_list_item)?;
        let res: Vec<MessageListItem> = rows.filter_map(|r| r.ok()).collect();
        if !res.is_empty() {
            return Ok(res);
        }
    }

    // Fallback for 1-2 character CJK/ASCII queries
    let pattern = format!("%{q}%");
    let mut stmt = conn.prepare(
        "SELECT m.id, m.account_id, m.folder_id, m.thread_key, 1 AS thread_count,
                m.subject, m.from_name, m.from_addr, m.snippet, m.sent_at, m.received_at,
                m.is_read, m.is_starred, m.is_set_aside, m.set_aside_note,
                m.has_attachments, m.body_synced, m.otp_code, m.to_json
         FROM messages m
         WHERE m.subject LIKE ?1 OR m.from_name LIKE ?1 OR m.from_addr LIKE ?1 OR m.snippet LIKE ?1
         ORDER BY m.received_at DESC
         LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![pattern, limit], map_list_item)?;
    Ok(rows.filter_map(|r| r.ok()).collect())
}

fn format_to_display(to_json: &str) -> String {
    if let Ok(addrs) = serde_json::from_str::<Vec<crate::mime::MailAddress>>(to_json) {
        let parts: Vec<String> = addrs
            .into_iter()
            .filter_map(|a| {
                let name = a.name.trim();
                let addr = a.address.trim();
                if !name.is_empty() {
                    Some(name.to_string())
                } else if !addr.is_empty() {
                    Some(addr.to_string())
                } else {
                    None
                }
            })
            .collect();
        if !parts.is_empty() {
            return parts.join(", ");
        }
    }
    String::new()
}

fn map_list_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<MessageListItem> {
    let to_json: String = row.get::<_, Option<String>>(18)?.unwrap_or_default();
    Ok(MessageListItem {
        id: row.get(0)?,
        account_id: row.get(1)?,
        folder_id: row.get(2)?,
        thread_key: row.get(3)?,
        thread_count: row.get(4)?,
        subject: row.get(5)?,
        from_name: row.get(6)?,
        from_addr: row.get(7)?,
        to_display: format_to_display(&to_json),
        snippet: row.get(8)?,
        sent_at: row.get(9)?,
        received_at: row.get(10)?,
        is_read: row.get::<_, i64>(11)? != 0,
        is_starred: row.get::<_, i64>(12)? != 0,
        is_set_aside: row.get::<_, i64>(13)? != 0,
        set_aside_note: row.get(14)?,
        has_attachments: row.get::<_, i64>(15)? != 0,
        body_synced: row.get::<_, i64>(16)? != 0,
        otp_code: row.get(17)?,
    })
}

pub fn get_message_detail(
    conn: &Connection,
    blobs: &BlobStore,
    message_id: &str,
) -> Result<Option<MessageDetail>> {
    let row = conn
        .query_row(
            "SELECT m.id, m.account_id, m.folder_id, m.remote_uid,
                    m.message_id_hdr, m.in_reply_to, m.references_hdr,
                    m.thread_key, m.subject, m.from_name, m.from_addr,
                    m.to_json, m.cc_json, m.snippet, m.sent_at, m.received_at,
                    m.is_read, m.is_starred, m.is_set_aside, m.set_aside_note,
                    m.has_attachments, m.body_synced, m.otp_code,
                    COALESCE(b.text_plain, ''), COALESCE(b.html_sanitized, ''),
                    COALESCE(b.has_remote_imgs, 0)
             FROM messages m
             LEFT JOIN message_bodies b ON b.message_id = m.id
             WHERE m.id = ?1",
            params![message_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, String>(8)?,
                    row.get::<_, String>(9)?,
                    row.get::<_, String>(10)?,
                    row.get::<_, String>(11)?,
                    row.get::<_, String>(12)?,
                    row.get::<_, String>(13)?,
                    row.get::<_, i64>(14)?,
                    row.get::<_, i64>(15)?,
                    row.get::<_, i64>(16)? != 0,
                    row.get::<_, i64>(17)? != 0,
                    row.get::<_, i64>(18)? != 0,
                    row.get::<_, Option<String>>(19)?,
                    row.get::<_, i64>(20)? != 0,
                    row.get::<_, i64>(21)? != 0,
                    row.get::<_, Option<String>>(22)?,
                    row.get::<_, String>(23)?,
                    row.get::<_, String>(24)?,
                    row.get::<_, i64>(25)? != 0,
                ))
            },
        )
        .optional()?;

    let Some(r) = row else {
        return Ok(None);
    };

    let raw_html = blobs.load_html_or_inline(&r.24).unwrap_or_default();
    let sender_trusted = is_sender_trusted(conn, &r.10);
    let sanitized = crate::sanitize::sanitize_email_html(&raw_html, sender_trusted);

    let mut att_stmt = conn.prepare(
        "SELECT id, message_id, part_id, filename, mime_type, content_id, size_bytes, is_inline, local_blob_path
         FROM attachments WHERE message_id = ?1 ORDER BY is_inline ASC, filename ASC",
    )?;
    let attachments = att_stmt
        .query_map(params![message_id], |a| {
            Ok(AttachmentDetail {
                id: a.get(0)?,
                message_id: a.get(1)?,
                part_id: a.get(2)?,
                filename: a.get(3)?,
                mime_type: a.get(4)?,
                content_id: a.get(5)?,
                size_bytes: a.get(6)?,
                is_inline: a.get::<_, i64>(7)? != 0,
                local_blob_path: a.get(8)?,
            })
        })?
        .filter_map(|x| x.ok())
        .collect();

    Ok(Some(MessageDetail {
        id: r.0,
        account_id: r.1,
        folder_id: r.2,
        remote_uid: r.3,
        message_id_hdr: r.4,
        in_reply_to: r.5,
        references_hdr: r.6,
        thread_key: r.7,
        subject: r.8,
        from_name: r.9,
        from_addr: r.10,
        to_json: r.11,
        cc_json: r.12,
        snippet: r.13,
        sent_at: r.14,
        received_at: r.15,
        is_read: r.16,
        is_starred: r.17,
        is_set_aside: r.18,
        set_aside_note: r.19,
        has_attachments: r.20,
        body_synced: r.21,
        otp_code: r.22,
        text_plain: r.23,
        html_sanitized: sanitized.html,
        has_remote_imgs: sanitized.has_remote_imgs || r.25,
        sender_trusted,
        attachments,
    }))
}

pub fn get_thread_messages(
    conn: &Connection,
    blobs: &BlobStore,
    thread_key: &str,
) -> Result<Vec<MessageDetail>> {
    let mut stmt = conn.prepare(
        "SELECT id FROM messages WHERE thread_key = ?1 ORDER BY received_at ASC",
    )?;
    let ids: Vec<String> = stmt
        .query_map(params![thread_key], |r| r.get(0))?
        .filter_map(|r| r.ok())
        .collect();
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(detail) = get_message_detail(conn, blobs, &id)? {
            out.push(detail);
        }
    }
    Ok(out)
}

pub fn list_drafts(conn: &Connection) -> Result<Vec<DraftRow>> {
    let mut stmt = conn.prepare(
        "SELECT id, account_id, to_json, cc_json, bcc_json, subject,
                html_body, text_body, in_reply_to, references_hdr, attachments_json, updated_at
         FROM drafts ORDER BY updated_at DESC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(DraftRow {
            id: r.get(0)?,
            account_id: r.get(1)?,
            to_json: r.get(2)?,
            cc_json: r.get(3)?,
            bcc_json: r.get(4)?,
            subject: r.get(5)?,
            html_body: r.get(6)?,
            text_body: r.get(7)?,
            in_reply_to: r.get(8)?,
            references_hdr: r.get(9)?,
            attachments_json: r.get(10)?,
            updated_at: r.get(11)?,
        })
    })?;
    Ok(rows.filter_map(|r| r.ok()).collect())
}

pub fn list_outbox_due(conn: &Connection, now: i64) -> Result<Vec<OutboxRow>> {
    let mut stmt = conn.prepare(
        "SELECT id, account_id, idempotency_key, raw_rfc5322_blob, recipients_json,
                draft_id, status, send_after_at, retry_count, last_error, created_at
         FROM outbox_queue
         WHERE status IN ('pending_undo', 'queued', 'retry_wait') AND send_after_at <= ?1
         ORDER BY send_after_at ASC",
    )?;
    let rows = stmt.query_map(params![now], |r| {
        Ok(OutboxRow {
            id: r.get(0)?,
            account_id: r.get(1)?,
            idempotency_key: r.get(2)?,
            raw_rfc5322_blob: r.get(3)?,
            recipients_json: r.get(4)?,
            draft_id: r.get(5)?,
            status: r.get(6)?,
            send_after_at: r.get(7)?,
            retry_count: r.get(8)?,
            last_error: r.get(9)?,
            created_at: r.get(10)?,
        })
    })?;
    Ok(rows.filter_map(|r| r.ok()).collect())
}

pub fn list_outbox_all(conn: &Connection) -> Result<Vec<OutboxRow>> {
    let mut stmt = conn.prepare(
        "SELECT id, account_id, idempotency_key, raw_rfc5322_blob, recipients_json,
                draft_id, status, send_after_at, retry_count, last_error, created_at
         FROM outbox_queue
         ORDER BY created_at DESC LIMIT 50",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(OutboxRow {
            id: r.get(0)?,
            account_id: r.get(1)?,
            idempotency_key: r.get(2)?,
            raw_rfc5322_blob: r.get(3)?,
            recipients_json: r.get(4)?,
            draft_id: r.get(5)?,
            status: r.get(6)?,
            send_after_at: r.get(7)?,
            retry_count: r.get(8)?,
            last_error: r.get(9)?,
            created_at: r.get(10)?,
        })
    })?;
    Ok(rows.filter_map(|r| r.ok()).collect())
}

/// Replace all CardDAV-synced directory contacts for an account.
pub fn replace_carddav_contacts(
    conn: &Connection,
    account_id: &str,
    contacts: &[FetchedCardDavContact],
) -> Result<usize> {
    let now = now_unix();
    conn.execute(
        "DELETE FROM directory_contacts WHERE account_id = ?1 AND source = 'carddav'",
        params![account_id],
    )?;
    let mut inserted = 0usize;
    let mut stmt = conn.prepare(
        "INSERT OR REPLACE INTO directory_contacts
            (id, account_id, email, display_name, group_path, title, phone, source, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'carddav', ?8)",
    )?;
    for c in contacts {
        let email_clean = c.email.trim().to_ascii_lowercase();
        if email_clean.is_empty() || !email_clean.contains('@') {
            continue;
        }
        let id = uuid::Uuid::new_v4().to_string();
        if stmt
            .execute(params![
                id,
                account_id,
                email_clean,
                c.display_name.trim(),
                c.group_path.trim(),
                c.title.trim(),
                c.phone.trim(),
                now
            ])
            .is_ok()
        {
            inserted += 1;
        }
    }
    Ok(inserted)
}

/// List directory contacts grouped by account:
/// 1. Includes all CardDAV-synced enterprise/org contacts (with multi-level `group_path`).
/// 2. Automatically infers same-domain colleagues from historical messages for enterprise-domain accounts
///    as a fallback (deduplicated against CardDAV contacts).
pub fn list_account_directories(conn: &Connection) -> Result<Vec<AccountDirectory>> {
    let accounts = list_accounts(conn)?;
    let mut result = Vec::new();

    for acc in accounts {
        let domain = extract_email_domain(&acc.email);
        if domain.is_empty() {
            continue;
        }
        let is_enterprise = !is_public_email_domain(&domain);
        let self_email_lower = acc.email.trim().to_ascii_lowercase();

        // 1. Load CardDAV-synced contacts for this account
        let mut contacts: Vec<DirectoryContact> = Vec::new();
        let mut known_emails = std::collections::HashSet::<String>::new();
        {
            let mut stmt = conn.prepare(
                "SELECT id, account_id, email, display_name, group_path, title, phone, source
                 FROM directory_contacts
                 WHERE account_id = ?1
                 ORDER BY group_path ASC, display_name ASC, email ASC",
            )?;
            let rows = stmt.query_map(params![acc.id], |r| {
                Ok(DirectoryContact {
                    id: r.get(0)?,
                    account_id: r.get(1)?,
                    email: r.get(2)?,
                    display_name: r.get(3)?,
                    group_path: r.get(4)?,
                    title: r.get(5)?,
                    phone: r.get(6)?,
                    source: r.get(7)?,
                })
            })?;
            for c in rows.flatten() {
                known_emails.insert(c.email.to_ascii_lowercase());
                contacts.push(c);
            }
        }
        let synced_count = contacts.len();

        // 2. For enterprise domains, infer same-domain contacts from sent/received messages as fallback
        let mut inferred_count = 0usize;
        if is_enterprise {
            let suffix = format!("@{domain}");
            let mut inferred_map = std::collections::BTreeMap::<String, String>::new();

            let mut stmt = conn.prepare(
                "SELECT from_addr, from_name, to_json, cc_json
                 FROM messages
                 WHERE account_id = ?1
                 ORDER BY sent_at DESC
                 LIMIT 2000",
            )?;
            let rows = stmt.query_map(params![acc.id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?;

            let mut collect_addr = |addr_raw: &str, name_raw: &str| {
                let addr = addr_raw.trim().to_ascii_lowercase();
                if addr.is_empty()
                    || addr == self_email_lower
                    || !addr.ends_with(&suffix)
                    || known_emails.contains(&addr)
                {
                    return;
                }
                let name = name_raw.trim().trim_matches('"').trim();
                let entry = inferred_map.entry(addr.clone()).or_default();
                if entry.is_empty() && !name.is_empty() && !name.eq_ignore_ascii_case(&addr) {
                    *entry = name.to_string();
                }
            };

            for row in rows.flatten() {
                let (from_addr, from_name, to_json, cc_json) = row;
                collect_addr(&from_addr, &from_name);
                if let Ok(list) = serde_json::from_str::<Vec<MailAddress>>(&to_json) {
                    for item in list {
                        collect_addr(&item.address, &item.name);
                    }
                }
                if let Ok(list) = serde_json::from_str::<Vec<MailAddress>>(&cc_json) {
                    for item in list {
                        collect_addr(&item.address, &item.name);
                    }
                }
            }

            for (email, name) in inferred_map {
                let display_name = if name.is_empty() {
                    email.split('@').next().unwrap_or(&email).to_string()
                } else {
                    name
                };
                contacts.push(DirectoryContact {
                    id: format!("inferred:{}:{}", acc.id, email),
                    account_id: acc.id.clone(),
                    email,
                    display_name,
                    group_path: "同域名往来联系人".to_string(),
                    title: String::new(),
                    phone: String::new(),
                    source: "domain_inferred".to_string(),
                });
                inferred_count += 1;
            }
        }

        // Show enterprise-domain accounts always (even if 0 contacts yet, so user can click sync),
        // and show consumer-domain accounts only if they actually synced CardDAV contacts.
        if is_enterprise || !contacts.is_empty() {
            result.push(AccountDirectory {
                account_id: acc.id,
                account_email: acc.email,
                account_display_name: acc.display_name,
                domain,
                is_enterprise_domain: is_enterprise,
                synced_count,
                inferred_count,
                contacts,
            });
        }
    }

    Ok(result)
}

/// Seed an elegant welcome experience when the database has zero accounts,
/// so first-time users can immediately preview threading, OTP pill, privacy shield, and Set Aside.
pub fn seed_welcome_data_if_empty(conn: &Connection, blobs: &BlobStore) -> Result<()> {
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM accounts", [], |r| r.get(0))?;
    if count > 0 {
        return Ok(());
    }
    let now = now_unix();
    let acc_id = "demo-local";
    let acc = AccountSummary {
        id: acc_id.to_string(),
        email: "welcome@seeyoumail.local".to_string(),
        display_name: "思邮体验邮箱".to_string(),
        provider_id: "custom".to_string(),
        auth_type: AuthType::Password,
        imap_host: "localhost".to_string(),
        imap_port: 993,
        imap_tls: TlsMode::Tls,
        smtp_host: "localhost".to_string(),
        smtp_port: 465,
        smtp_tls: TlsMode::Tls,
        proxy_mode: ProxyMode::Direct,
        proxy_url: None,
        sync_days: 90,
        enabled: false,
        created_at: now,
    };
    upsert_account(conn, &acc, "demo-local")?;
    let inbox = ensure_folder(conn, acc_id, "INBOX", "收件箱", Some("inbox"))?;
    let _sent = ensure_folder(conn, acc_id, "Sent", "已发送", Some("sent"))?;
    let _trash = ensure_folder(conn, acc_id, "Trash", "已删除", Some("trash"))?;

    let msg1 = ParsedMessage {
        message_id_hdr: Some("<welcome-1@seeyoumail.local>".to_string()),
        in_reply_to: None,
        references_hdr: None,
        thread_key: "sub:welcome-seeyoumail".to_string(),
        subject: "欢迎使用 SeeYouMail（思邮）— 后台常驻 ≤ 5 MB".to_string(),
        from_name: "SeeYouMail 团队".to_string(),
        from_addr: "hello@seeyoumail.local".to_string(),
        to: vec![MailAddress {
            name: "您".to_string(),
            address: "welcome@seeyoumail.local".to_string(),
        }],
        cc: vec![],
        sent_at: now - 120,
        snippet: "点击左侧「添加邮箱账号」即可直连 QQ、163、企业邮、Gmail 或 Outlook。".to_string(),
        text_plain: "欢迎使用 SeeYouMail（思邮）！\n\n您的后台常驻守护进程仅占用 2–5 MB 内存，关闭窗口 30 秒后前台 WebView2 内存将彻底归零。\n点击左侧「添加邮箱账号」即可接入真实邮箱。".to_string(),
        html_raw: Some(
            r#"<div style="font-family:system-ui,'Microsoft YaHei UI',sans-serif;line-height:1.7;">
            <h2 style="margin-top:0;">欢迎使用 SeeYouMail（思邮）</h2>
            <p>这是一款<strong>0 自建服务器、纯本地优先、高颜值</strong>的桌面邮箱客户端：</p>
            <ul>
              <li><strong>冷热双进程分离</strong>：后台守护进程 <code>seeyoumail-daemon.exe</code> 常驻 2–5 MB，关闭窗口 30 秒后彻底释放 UI 内存。</li>
              <li><strong>隐私防追踪</strong>：默认拦截外链追踪像素与远程图片，零静默外连。</li>
              <li><strong>本地验证码提取</strong>：收到验证码邮件时，无需开窗即可从系统通知一键复制。</li>
            </ul>
            <p>示例拦截外链图（仅演示隐私防护条）：<img src="https://tracker.example.com/pixel.gif" width="1" height="1" alt="tracker"/></p>
            </div>"#.to_string(),
        ),
        attachments: vec![],
        has_attachments: false,
        size_bytes: 2048,
    };
    insert_parsed_message(conn, blobs, acc_id, &inbox, 1, false, true, &msg1, true, None, None)?;

    let msg2 = ParsedMessage {
        message_id_hdr: Some("<otp-demo@seeyoumail.local>".to_string()),
        in_reply_to: None,
        references_hdr: None,
        thread_key: "sub:otp-demo".to_string(),
        subject: "[演示] 您的登录安全验证码为 849201".to_string(),
        from_name: "GitHub Security (演示)".to_string(),
        from_addr: "noreply@github.com".to_string(),
        to: vec![MailAddress {
            name: "您".to_string(),
            address: "welcome@seeyoumail.local".to_string(),
        }],
        cc: vec![],
        sent_at: now - 300,
        snippet: "Verification code: 849201 — 本地正则引擎自动提取，0 AI 成本。".to_string(),
        text_plain: "Your verification code is: 849201\n本地正则引擎自动提取，无需调用付费 AI 接口。".to_string(),
        html_raw: Some(
            r#"<div style="font-family:system-ui,'Microsoft YaHei UI',sans-serif;line-height:1.7;">
            <p>您的登录安全验证码为：</p>
            <div style="font-size:28px;font-weight:700;letter-spacing:6px;padding:12px 20px;background:#EFF6FF;color:#1D4ED8;border-radius:10px;display:inline-block;">849201</div>
            <p style="color:#64748B;font-size:13px;">真实新邮件到达时，Windows 原生 Toast 通知会直接附带「复制验证码」按钮，点击不拉起主窗口！</p>
            </div>"#.to_string(),
        ),
        attachments: vec![],
        has_attachments: false,
        size_bytes: 1024,
    };
    insert_parsed_message(conn, blobs, acc_id, &inbox, 2, false, false, &msg2, true, None, Some("849201"))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_schema_fts_and_short_query_fallback_work() {
        let dir = std::env::temp_dir().join(format!("seeyoumail_db_{}", uuid::Uuid::new_v4()));
        let blobs = BlobStore::new(dir.join("blobs")).expect("blobs");
        let conn = open_daemon_writer(&dir.join("mail.db")).expect("db");
        seed_welcome_data_if_empty(&conn, &blobs).expect("seed");

        let list = query_messages(&conn, "unified_inbox", None, None, "all", true, 50, 0).expect("list");
        assert_eq!(list.len(), 2);

        // 3+ chars -> FTS5 trigram
        let fts_hits = search_messages(&conn, "验证码", 20).expect("fts");
        assert_eq!(fts_hits.len(), 1);
        assert_eq!(fts_hits[0].otp_code.as_deref(), Some("849201"));

        // 2 chars -> LIKE fallback
        let short_hits = search_messages(&conn, "思邮", 20).expect("like");
        assert_eq!(short_hits.len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
