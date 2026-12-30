use std::collections::HashSet;
use std::time::Duration;

use async_imap::types::NameAttribute;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use futures::StreamExt;
use seeyoumail_proto::{AccountSummary, AuthType, ProxyMode, TlsMode};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::oauth::build_xoauth2_string;
use crate::providers::ProviderRegistry;
use crate::proxy::{connect_tcp, connect_tls, upgrade_tls};
use crate::{CoreError, Result};

/// Recommended IDLE refresh interval (22 min < RFC 29 min limit & NAT timeouts).
pub const IDLE_REFRESH_DURATION: Duration = Duration::from_secs(22 * 60);

#[derive(Debug, Clone)]
pub enum ImapAuth {
    Password(String),
    OAuth2 { access_token: String },
}

#[derive(Debug, Clone)]
pub struct DiscoveredFolder {
    pub remote_name: String,
    pub display_name: String,
    pub role: Option<String>,
}

#[derive(Debug, Clone)]
pub struct FetchedRawMessage {
    pub uid: u32,
    pub is_read: bool,
    pub is_starred: bool,
    pub internal_date_unix: i64,
    pub raw_bytes: Vec<u8>,
}

struct Xoauth2Authenticator {
    raw: String,
}

impl async_imap::Authenticator for Xoauth2Authenticator {
    type Response = String;

    fn process(&mut self, _challenge: &[u8]) -> Self::Response {
        self.raw.clone()
    }
}

/// Wrapper over a unified async-imap session (TLS or STARTTLS) backed by OS Schannel + per-account proxy.
pub enum ImapStream {
    Tls(tokio_native_tls::TlsStream<tokio::net::TcpStream>),
}

impl AsyncRead for ImapStream {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let _ = (cx, buf);
        unreachable!("use inner compat directly")
    }
}

impl AsyncWrite for ImapStream {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        let _ = (cx, buf);
        unreachable!("use inner compat directly")
    }
    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let _ = cx;
        unreachable!("use inner compat directly")
    }
    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let _ = cx;
        unreachable!("use inner compat directly")
    }
}

pub type TlsImapSession =
    async_imap::Session<tokio_native_tls::TlsStream<tokio::net::TcpStream>>;

/// Connect, perform TLS (or STARTTLS), authenticate (Password or XOAUTH2),
/// and automatically send RFC 2971 `IMAP ID` for NetEase 163/126/Yeah mailboxes.
pub async fn connect_and_login(
    host: &str,
    port: u16,
    tls_mode: TlsMode,
    proxy_mode: ProxyMode,
    proxy_url: Option<&str>,
    provider_id: &str,
    email: &str,
    auth: &ImapAuth,
) -> Result<TlsImapSession> {
    let tls_stream = match tls_mode {
        TlsMode::Tls => connect_tls(host, port, proxy_mode, proxy_url).await?,
        TlsMode::Starttls => {
            let mut tcp = connect_tcp(host, port, proxy_mode, proxy_url).await?;
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut buf = vec![0u8; 1024];
            let _ = tcp.read(&mut buf).await;
            tcp.write_all(b"A001 STARTTLS\r\n")
                .await
                .map_err(|e| CoreError::Network(format!("STARTTLS 发送失败: {e}")))?;
            let n = tcp
                .read(&mut buf)
                .await
                .map_err(|e| CoreError::Network(format!("STARTTLS 响应失败: {e}")))?;
            let resp = String::from_utf8_lossy(&buf[..n]);
            if !resp.contains("OK") {
                return Err(CoreError::Network(format!("服务器拒绝 STARTTLS: {resp}")));
            }
            upgrade_tls(tcp, host).await?
        }
    };

    let mut client = async_imap::Client::new(tls_stream);
    let _greeting = tokio::time::timeout(Duration::from_secs(15), client.read_response())
        .await
        .map_err(|_| CoreError::Network("等待 IMAP 欢迎语超时".into()))?
        .ok_or_else(|| CoreError::Network("IMAP 服务器提前关闭连接".into()))?
        .map_err(|e| CoreError::Protocol(format!("IMAP 欢迎语错误: {e}")))?;

    let mut session = match auth {
        ImapAuth::Password(pass) => client
            .login(email, pass)
            .await
            .map_err(|(e, _)| CoreError::Auth(format!("IMAP 登录失败: {e}")))?,
        ImapAuth::OAuth2 { access_token } => {
            let raw = build_xoauth2_string(email, access_token);
            let authenticator = Xoauth2Authenticator {
                raw: BASE64.encode(raw),
            };
            client
                .authenticate("XOAUTH2", authenticator)
                .await
                .map_err(|(e, _)| CoreError::Auth(format!("IMAP XOAUTH2 登录失败: {e}")))?
        }
    };

    // Critical compatibility fix for NetEase 163 / 126 / Yeah mail servers (RFC 2971 IMAP ID)
    let reg = ProviderRegistry::load_default();
    if reg.requires_imap_id(provider_id, host) {
        let _ = session
            .id([
                ("name", Some("SeeYouMail")),
                ("version", Some(env!("CARGO_PKG_VERSION"))),
                ("vendor", Some("SeeYouMail Contributors")),
                ("support-email", Some("support@seeyoumail.local")),
            ])
            .await;
    }

    Ok(session)
}

/// Discover remote IMAP folders and map special-use attributes (`\Inbox`, `\Sent`, `\Drafts`, `\Trash`, `\Junk`, `\Archive`).
pub async fn discover_folders(session: &mut TlsImapSession) -> Result<Vec<DiscoveredFolder>> {
    let list_stream = session
        .list(None, Some("*"))
        .await
        .map_err(|e| CoreError::Protocol(format!("IMAP LIST 失败: {e}")))?;
    let names: Vec<_> = list_stream
        .filter_map(|r| async { r.ok() })
        .collect()
        .await;

    let mut folders = Vec::new();
    for name in names {
        if name
            .attributes()
            .iter()
            .any(|a| matches!(a, NameAttribute::NoSelect))
        {
            continue;
        }
        let remote_name = name.name().to_string();
        let role = detect_folder_role(&remote_name, name.attributes());
        let display_name = localized_folder_name(&remote_name, role.as_deref());
        folders.push(DiscoveredFolder {
            remote_name,
            display_name,
            role,
        });
    }
    if !folders.iter().any(|f| f.role.as_deref() == Some("inbox")) {
        folders.insert(
            0,
            DiscoveredFolder {
                remote_name: "INBOX".to_string(),
                display_name: "收件箱".to_string(),
                role: Some("inbox".to_string()),
            },
        );
    }
    Ok(folders)
}

fn detect_folder_role(remote_name: &str, attrs: &[NameAttribute<'_>]) -> Option<String> {
    if remote_name.eq_ignore_ascii_case("INBOX") {
        return Some("inbox".to_string());
    }
    for attr in attrs {
        match attr {
            NameAttribute::Sent => return Some("sent".to_string()),
            NameAttribute::Drafts => return Some("drafts".to_string()),
            NameAttribute::Trash => return Some("trash".to_string()),
            NameAttribute::Junk => return Some("junk".to_string()),
            NameAttribute::Archive => return Some("archive".to_string()),
            _ => {}
        }
    }
    let decoded = decode_imap_utf7(remote_name);
    let lower = decoded.to_ascii_lowercase();
    if lower.contains("sent") || decoded.contains("已发送") {
        Some("sent".to_string())
    } else if lower.contains("draft") || decoded.contains("草稿") {
        Some("drafts".to_string())
    } else if lower.contains("trash") || lower.contains("deleted") || decoded.contains("已删除") {
        Some("trash".to_string())
    } else if lower.contains("junk") || lower.contains("spam") || decoded.contains("垃圾") {
        Some("junk".to_string())
    } else if lower.contains("archive") || decoded.contains("归档") {
        Some("archive".to_string())
    } else {
        None
    }
}

fn localized_folder_name(remote_name: &str, role: Option<&str>) -> String {
    match role {
        Some("inbox") => "收件箱".to_string(),
        Some("sent") => "已发送".to_string(),
        Some("drafts") => "草稿箱".to_string(),
        Some("trash") => "已删除".to_string(),
        Some("junk") => "垃圾邮件".to_string(),
        Some("archive") => "归档".to_string(),
        _ => {
            let decoded = decode_imap_utf7(remote_name);
            decoded
                .rsplit(['/', '.'])
                .next()
                .unwrap_or(&decoded)
                .to_string()
        }
    }
}

/// Decode IMAP Modified UTF-7 folder names (RFC 3501 Section 5.1.3) into UTF-8.
pub fn decode_imap_utf7(input: &str) -> String {
    fn b64_val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b',' => Some(63),
            _ => None,
        }
    }

    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'-' {
                out.push('&');
                i += 2;
                continue;
            }
            if let Some(rel_end) = bytes[i + 1..].iter().position(|&b| b == b'-') {
                let end = i + 1 + rel_end;
                let encoded = &bytes[i + 1..end];
                let mut acc: u32 = 0;
                let mut bits: u32 = 0;
                let mut raw: Vec<u8> = Vec::with_capacity(encoded.len());
                let mut ok = true;
                for &ch in encoded {
                    if let Some(v) = b64_val(ch) {
                        acc = (acc << 6) | (v as u32);
                        bits += 6;
                        if bits >= 8 {
                            bits -= 8;
                            raw.push(((acc >> bits) & 0xff) as u8);
                        }
                    } else {
                        ok = false;
                        break;
                    }
                }
                if ok && raw.len() >= 2 && raw.len() % 2 == 0 {
                    let u16s: Vec<u16> = raw
                        .chunks_exact(2)
                        .map(|c| u16::from_be_bytes([c[0], c[1]]))
                        .collect();
                    out.push_str(&String::from_utf16_lossy(&u16s));
                    i = end + 1;
                    continue;
                }
            }
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

/// Encode a UTF-8 folder name into IMAP Modified UTF-7 (RFC 3501 Section 5.1.3).
pub fn encode_imap_utf7(input: &str) -> String {
    const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+,";
    let mut out = String::with_capacity(input.len() * 2);
    let mut non_ascii = Vec::<u16>::new();

    let flush = |buf: &mut Vec<u16>, out: &mut String| {
        if buf.is_empty() {
            return;
        }
        out.push('&');
        let mut bytes = Vec::with_capacity(buf.len() * 2);
        for &u in buf.iter() {
            bytes.extend_from_slice(&u.to_be_bytes());
        }
        let mut i = 0;
        while i < bytes.len() {
            let b0 = bytes[i];
            let b1 = bytes.get(i + 1).copied().unwrap_or(0);
            let b2 = bytes.get(i + 2).copied().unwrap_or(0);
            let rem = bytes.len() - i;
            out.push(B64[(b0 >> 2) as usize] as char);
            out.push(B64[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
            if rem >= 2 {
                out.push(B64[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
            }
            if rem >= 3 {
                out.push(B64[(b2 & 0x3f) as usize] as char);
            }
            i += 3;
        }
        out.push('-');
        buf.clear();
    };

    for ch in input.chars() {
        let code = ch as u32;
        if (0x20..=0x7e).contains(&code) {
            flush(&mut non_ascii, &mut out);
            if ch == '&' {
                out.push_str("&-");
            } else {
                out.push(ch);
            }
        } else {
            let mut u16_buf = [0u16; 2];
            for &u in ch.encode_utf16(&mut u16_buf).iter() {
                non_ascii.push(u);
            }
        }
    }
    flush(&mut non_ascii, &mut out);
    out
}

/// Create a remote IMAP folder (`CREATE`).
pub async fn create_remote_folder(session: &mut TlsImapSession, remote_name: &str) -> Result<()> {
    session
        .create(remote_name)
        .await
        .map_err(|e| CoreError::Protocol(format!("IMAP CREATE {remote_name} 失败: {e}")))?;
    Ok(())
}

/// Rename a remote IMAP folder (`RENAME`).
pub async fn rename_remote_folder(
    session: &mut TlsImapSession,
    old_remote_name: &str,
    new_remote_name: &str,
) -> Result<()> {
    session
        .rename(old_remote_name, new_remote_name)
        .await
        .map_err(|e| {
            CoreError::Protocol(format!(
                "IMAP RENAME {old_remote_name} -> {new_remote_name} 失败: {e}"
            ))
        })?;
    Ok(())
}

/// Delete a remote IMAP folder (`DELETE`).
pub async fn delete_remote_folder(session: &mut TlsImapSession, remote_name: &str) -> Result<()> {
    session
        .delete(remote_name)
        .await
        .map_err(|e| CoreError::Protocol(format!("IMAP DELETE {remote_name} 失败: {e}")))?;
    Ok(())
}

/// Fetch new UIDs strictly greater than `since_uid` (capped to `max_batch` most recent).
pub async fn fetch_new_messages(
    session: &mut TlsImapSession,
    folder_name: &str,
    since_uid: u32,
    max_batch: usize,
) -> Result<Vec<FetchedRawMessage>> {
    session
        .select(folder_name)
        .await
        .map_err(|e| CoreError::Protocol(format!("SELECT {folder_name} 失败: {e}")))?;

    let search_query = if since_uid > 0 {
        format!("UID {}:*", since_uid.saturating_add(1))
    } else {
        "ALL".to_string()
    };

    let uid_set = session
        .uid_search(search_query)
        .await
        .map_err(|e| CoreError::Protocol(format!("UID SEARCH 失败: {e}")))?;

    let mut uids: Vec<u32> = uid_set.into_iter().filter(|&u| u > since_uid).collect();
    uids.sort_unstable();
    if uids.len() > max_batch {
        uids = uids[uids.len() - max_batch..].to_vec();
    }
    if uids.is_empty() {
        return Ok(Vec::new());
    }

    let uid_spec = uids
        .iter()
        .map(|u| u.to_string())
        .collect::<Vec<_>>()
        .join(",");

    let mut stream = session
        .uid_fetch(uid_spec, "(UID FLAGS INTERNALDATE BODY.PEEK[])")
        .await
        .map_err(|e| CoreError::Protocol(format!("UID FETCH 失败: {e}")))?;

    let mut out = Vec::new();
    while let Some(item) = stream.next().await {
        let Ok(fetch) = item else { continue };
        let Some(uid) = fetch.uid else { continue };
        let is_read = fetch
            .flags()
            .any(|f| matches!(f, async_imap::types::Flag::Seen));
        let is_starred = fetch
            .flags()
            .any(|f| matches!(f, async_imap::types::Flag::Flagged));
        let internal_date_unix = fetch
            .internal_date()
            .map(|d| d.timestamp())
            .unwrap_or_else(|| chrono::Utc::now().timestamp());
        let raw_bytes = fetch.body().map(|b| b.to_vec()).unwrap_or_default();
        if !raw_bytes.is_empty() {
            out.push(FetchedRawMessage {
                uid,
                is_read,
                is_starred,
                internal_date_unix,
                raw_bytes,
            });
        }
    }
    Ok(out)
}

#[derive(Debug, Clone)]
pub struct RemoteMessageFlag {
    pub uid: u32,
    pub is_read: bool,
    pub is_starred: bool,
}

#[derive(Debug, Clone)]
pub struct FolderReconcileSnapshot {
    pub uid_validity: Option<u32>,
    pub existing_uids: HashSet<u32>,
    pub flags: Vec<RemoteMessageFlag>,
}

/// Reconcile a remote IMAP folder against locally cached UIDs:
/// - returns the full remote UID existence set (for removing locally deleted/moved messages)
/// - fetches latest `\Seen` and `\Flagged` flags ONLY for UIDs still present both locally & remotely
pub async fn fetch_folder_reconcile_snapshot(
    session: &mut TlsImapSession,
    folder_name: &str,
    local_uids: &[u32],
) -> Result<FolderReconcileSnapshot> {
    let mailbox = session
        .select(folder_name)
        .await
        .map_err(|e| CoreError::Protocol(format!("SELECT {folder_name} 失败: {e}")))?;
    let uid_validity = mailbox.uid_validity;

    let existing_uids: HashSet<u32> = session
        .uid_search("ALL")
        .await
        .map_err(|e| CoreError::Protocol(format!("UID SEARCH ALL 失败: {e}")))?
        .into_iter()
        .collect();

    let mut target_uids: Vec<u32> = local_uids
        .iter()
        .copied()
        .filter(|u| existing_uids.contains(u))
        .collect();
    target_uids.sort_unstable();
    target_uids.dedup();

    let mut flags = Vec::with_capacity(target_uids.len());
    for chunk in target_uids.chunks(200) {
        let uid_spec = chunk
            .iter()
            .map(|u| u.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let mut stream = session
            .uid_fetch(uid_spec, "(UID FLAGS)")
            .await
            .map_err(|e| CoreError::Protocol(format!("UID FETCH FLAGS 失败: {e}")))?;
        while let Some(item) = stream.next().await {
            let Ok(fetch) = item else { continue };
            let Some(uid) = fetch.uid else { continue };
            let is_read = fetch
                .flags()
                .any(|f| matches!(f, async_imap::types::Flag::Seen));
            let is_starred = fetch
                .flags()
                .any(|f| matches!(f, async_imap::types::Flag::Flagged));
            flags.push(RemoteMessageFlag {
                uid,
                is_read,
                is_starred,
            });
        }
    }

    Ok(FolderReconcileSnapshot {
        uid_validity,
        existing_uids,
        flags,
    })
}

/// Fetch a single message's full RFC 5322 raw bytes on demand (for older metadata-only messages or `.eml` export).
pub async fn fetch_single_raw(
    session: &mut TlsImapSession,
    folder_name: &str,
    uid: u32,
) -> Result<Vec<u8>> {
    session
        .select(folder_name)
        .await
        .map_err(|e| CoreError::Protocol(format!("SELECT {folder_name} 失败: {e}")))?;

    let mut stream = session
        .uid_fetch(uid.to_string(), "(UID BODY.PEEK[])")
        .await
        .map_err(|e| CoreError::Protocol(format!("UID FETCH {uid} 失败: {e}")))?;

    while let Some(item) = stream.next().await {
        if let Ok(fetch) = item {
            if let Some(body) = fetch.body() {
                return Ok(body.to_vec());
            }
        }
    }
    Err(CoreError::NotFound(format!("远端未找到 UID={uid} 的邮件")))
}

/// Update `\Seen` or `\Flagged` flag on the remote IMAP server for a single UID.
pub async fn update_remote_flag(
    session: &mut TlsImapSession,
    folder_name: &str,
    uid: u32,
    flag: &str,
    add: bool,
) -> Result<()> {
    update_remote_flags_batch(session, folder_name, &[uid], flag, add).await
}

/// Batch-update `\Seen` or `\Flagged` flag on the remote IMAP server for multiple UIDs in one folder.
pub async fn update_remote_flags_batch(
    session: &mut TlsImapSession,
    folder_name: &str,
    uids: &[u32],
    flag: &str,
    add: bool,
) -> Result<()> {
    if uids.is_empty() {
        return Ok(());
    }
    session
        .select(folder_name)
        .await
        .map_err(|e| CoreError::Protocol(format!("SELECT {folder_name} 失败: {e}")))?;
    let cmd = if add {
        format!("+FLAGS.SILENT ({flag})")
    } else {
        format!("-FLAGS.SILENT ({flag})")
    };
    for chunk in uids.chunks(100) {
        let uid_set = chunk
            .iter()
            .map(|u| u.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let mut stream = session
            .uid_store(uid_set, &cmd)
            .await
            .map_err(|e| CoreError::Protocol(format!("UID STORE 失败: {e}")))?;
        while let Some(_) = stream.next().await {}
    }
    Ok(())
}

/// Permanently delete a remote message via `STORE +FLAGS.SILENT (\Deleted)` + `EXPUNGE`.
pub async fn delete_remote_message(
    session: &mut TlsImapSession,
    folder_name: &str,
    uid: u32,
) -> Result<()> {
    update_remote_flag(session, folder_name, uid, "\\Deleted", true).await?;
    let expunge_stream = session
        .expunge()
        .await
        .map_err(|e| CoreError::Protocol(format!("IMAP EXPUNGE 失败: {e}")))?;
    futures::pin_mut!(expunge_stream);
    while let Some(_) = expunge_stream.next().await {}
    Ok(())
}

/// Move one or more messages between remote IMAP folders via `UID COPY` + `\Deleted` + `EXPUNGE`.
pub async fn move_remote_messages_batch(
    session: &mut TlsImapSession,
    src_folder: &str,
    dst_folder: &str,
    uids: &[u32],
) -> Result<()> {
    if uids.is_empty() || src_folder == dst_folder {
        return Ok(());
    }
    session
        .select(src_folder)
        .await
        .map_err(|e| CoreError::Protocol(format!("SELECT {src_folder} 失败: {e}")))?;
    for chunk in uids.chunks(100) {
        let uid_set = chunk
            .iter()
            .map(|u| u.to_string())
            .collect::<Vec<_>>()
            .join(",");
        session
            .uid_copy(&uid_set, dst_folder)
            .await
            .map_err(|e| CoreError::Protocol(format!("UID COPY -> {dst_folder} 失败: {e}")))?;
        let mut store_stream = session
            .uid_store(&uid_set, "+FLAGS.SILENT (\\Deleted)")
            .await
            .map_err(|e| CoreError::Protocol(format!("UID STORE \\Deleted 失败: {e}")))?;
        while let Some(_) = store_stream.next().await {}
    }
    let expunge_stream = session
        .expunge()
        .await
        .map_err(|e| CoreError::Protocol(format!("IMAP EXPUNGE 失败: {e}")))?;
    futures::pin_mut!(expunge_stream);
    while let Some(_) = expunge_stream.next().await {}
    Ok(())
}

/// Append a saved draft RFC 5322 message to the remote Drafts folder and return its new UID if discoverable.
pub async fn append_draft_message(
    session: &mut TlsImapSession,
    drafts_folder: &str,
    raw_rfc5322: &[u8],
) -> Result<Option<u32>> {
    session
        .append(drafts_folder, Some("\\Draft \\Seen"), None, raw_rfc5322)
        .await
        .map_err(|e| CoreError::Protocol(format!("IMAP APPEND 草稿失败: {e}")))?;

    // Best-effort lookup of the newly appended draft's UID so later saves/deletes can replace or remove it
    let new_uid = if session.select(drafts_folder).await.is_ok() {
        session
            .uid_search("ALL")
            .await
            .ok()
            .and_then(|uids| uids.into_iter().max())
    } else {
        None
    };
    Ok(new_uid)
}

/// Append a sent RFC 5322 message to the remote Sent folder (skipped automatically for Gmail/QQ/Outlook).
pub async fn append_sent_message(
    session: &mut TlsImapSession,
    sent_folder: &str,
    raw_rfc5322: &[u8],
) -> Result<()> {
    session
        .append(sent_folder, Some("\\Seen"), None, raw_rfc5322)
        .await
        .map_err(|e| CoreError::Protocol(format!("IMAP APPEND 失败: {e}")))?;
    Ok(())
}

/// Test connectivity & authentication for an account configuration.
pub async fn test_imap_login(
    account: &AccountSummary,
    auth: &ImapAuth,
) -> Result<usize> {
    let mut session = connect_and_login(
        &account.imap_host,
        account.imap_port,
        account.imap_tls,
        account.proxy_mode,
        account.proxy_url.as_deref(),
        &account.provider_id,
        &account.email,
        auth,
    )
    .await?;
    let folders = discover_folders(&mut session).await?;
    let count = folders.len();
    let _ = session.logout().await;
    Ok(count)
}

/// Build an `ImapAuth` value from account auth type and stored secret string.
pub fn auth_from_secret(auth_type: AuthType, secret: &str) -> ImapAuth {
    match auth_type {
        AuthType::Password => ImapAuth::Password(secret.to_string()),
        AuthType::Oauth2 => ImapAuth::OAuth2 {
            access_token: secret.to_string(),
        },
    }
}

/// Hold an IMAP IDLE session on INBOX until new data arrives or `timeout` elapses.
/// Returns `Ok(true)` when the server signaled new mailbox activity, or `Ok(false)` on timeout/interrupt.
pub async fn wait_inbox_idle(
    mut session: TlsImapSession,
    timeout: std::time::Duration,
) -> Result<bool> {
    session
        .select("INBOX")
        .await
        .map_err(|e| CoreError::Protocol(format!("IMAP SELECT INBOX 失败: {e}")))?;
    let mut idle = session.idle();
    idle.init()
        .await
        .map_err(|e| CoreError::Protocol(format!("IMAP IDLE init 失败: {e}")))?;
    let (wait_fut, _interrupt) = idle.wait_with_timeout(timeout);
    let resp = wait_fut
        .await
        .map_err(|e| CoreError::Protocol(format!("IMAP IDLE wait 失败: {e}")))?;
    let has_new = matches!(resp, async_imap::extensions::idle::IdleResponse::NewData(_));
    if let Ok(mut s) = idle.done().await {
        let _ = s.logout().await;
    }
    Ok(has_new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imap_utf7_roundtrip() {
        for sample in [
            "Work",
            "工作/项目",
            "重要&通知",
            "账单2026",
            "A&B/中文测试",
        ] {
            let encoded = encode_imap_utf7(sample);
            let decoded = decode_imap_utf7(&encoded);
            assert_eq!(decoded, sample, "roundtrip failed for {sample} -> {encoded}");
        }
    }
}
