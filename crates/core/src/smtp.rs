use std::path::Path;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use lettre::message::{header::ContentType, Attachment, Mailbox, MultiPart, SinglePart};
use lettre::Message;
use seeyoumail_proto::{AccountSummary, DraftAttachmentInput, ProxyMode, TlsMode};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

use crate::oauth::build_xoauth2_string;
use crate::proxy::{connect_tcp, connect_tls, upgrade_tls};
use crate::{CoreError, Result};

#[derive(Debug, Clone)]
pub enum SmtpAuth {
    Password(String),
    OAuth2 { access_token: String },
}

/// Build a standards-compliant RFC 5322 email with a globally unique `Message-ID`
/// (also used as the idempotency key in `outbox_queue`).
pub fn build_rfc5322_message(
    from_name: &str,
    from_addr: &str,
    to: &[String],
    cc: &[String],
    bcc: &[String],
    subject: &str,
    html_body: &str,
    text_body: &str,
    in_reply_to: Option<&str>,
    references: Option<&str>,
    attachments: &[DraftAttachmentInput],
) -> Result<(String, Vec<u8>)> {
    let domain = from_addr
        .rsplit('@')
        .next()
        .unwrap_or("seeyoumail.local")
        .trim();
    let message_id = format!("<{}.{}@{domain}>", uuid::Uuid::new_v4(), crate::db::now_unix());

    let from_mb: Mailbox = if from_name.trim().is_empty() {
        from_addr
            .parse()
            .map_err(|e| CoreError::InvalidArg(format!("发件人地址无效: {e}")))?
    } else {
        Mailbox::new(
            Some(from_name.trim().to_string()),
            from_addr
                .parse()
                .map_err(|e| CoreError::InvalidArg(format!("发件人地址无效: {e}")))?,
        )
    };

    let mut builder = Message::builder()
        .from(from_mb)
        .message_id(Some(message_id.clone()))
        .subject(subject);

    for addr in to {
        let trimmed = addr.trim();
        if !trimmed.is_empty() {
            let mb: Mailbox = trimmed
                .parse()
                .map_err(|e| CoreError::InvalidArg(format!("收件人地址无效 '{trimmed}': {e}")))?;
            builder = builder.to(mb);
        }
    }
    for addr in cc {
        let trimmed = addr.trim();
        if !trimmed.is_empty() {
            let mb: Mailbox = trimmed
                .parse()
                .map_err(|e| CoreError::InvalidArg(format!("抄送地址无效 '{trimmed}': {e}")))?;
            builder = builder.cc(mb);
        }
    }
    for addr in bcc {
        let trimmed = addr.trim();
        if !trimmed.is_empty() {
            let mb: Mailbox = trimmed
                .parse()
                .map_err(|e| CoreError::InvalidArg(format!("密送地址无效 '{trimmed}': {e}")))?;
            builder = builder.bcc(mb);
        }
    }
    if let Some(reply) = in_reply_to.filter(|s| !s.trim().is_empty()) {
        builder = builder.in_reply_to(reply.trim().to_string());
    }
    if let Some(refs) = references.filter(|s| !s.trim().is_empty()) {
        builder = builder.references(refs.trim().to_string());
    }

    let plain_part = SinglePart::builder()
        .header(ContentType::TEXT_PLAIN)
        .body(text_body.to_string());
    let html_part = SinglePart::builder()
        .header(ContentType::TEXT_HTML)
        .body(html_body.to_string());
    let alt = MultiPart::alternative().singlepart(plain_part).singlepart(html_part);

    let msg = if attachments.is_empty() {
        builder
            .multipart(alt)
            .map_err(|e| CoreError::Protocol(format!("构建邮件失败: {e}")))?
    } else {
        let mut mixed = MultiPart::mixed().multipart(alt);
        for att in attachments {
            let p = Path::new(&att.path);
            let bytes = std::fs::read(p)
                .map_err(|e| CoreError::Io(std::io::Error::new(e.kind(), format!("读取附件 {} 失败: {e}", att.path))))?;
            let ct = ContentType::parse(&att.mime_type)
                .unwrap_or(ContentType::parse("application/octet-stream").unwrap());
            let part = if att.is_inline {
                if let Some(cid) = &att.content_id {
                    Attachment::new_inline(cid.clone()).body(bytes, ct)
                } else {
                    Attachment::new(att.filename.clone()).body(bytes, ct)
                }
            } else {
                Attachment::new(att.filename.clone()).body(bytes, ct)
            };
            mixed = mixed.singlepart(part);
        }
        builder
            .multipart(mixed)
            .map_err(|e| CoreError::Protocol(format!("构建带附件邮件失败: {e}")))?
    };

    Ok((message_id, msg.formatted()))
}

/// Send raw RFC 5322 bytes directly over OS Schannel TLS / STARTTLS + optional per-account proxy.
pub async fn send_raw_smtp(
    account: &AccountSummary,
    auth: &SmtpAuth,
    recipients: &[String],
    raw_rfc5322: &[u8],
) -> Result<()> {
    match account.smtp_tls {
        TlsMode::Tls => {
            let tls = connect_tls(
                &account.smtp_host,
                account.smtp_port,
                account.proxy_mode,
                account.proxy_url.as_deref(),
            )
            .await?;
            drive_smtp(tls, &account.email, auth, recipients, raw_rfc5322, false).await
        }
        TlsMode::Starttls => {
            let mut tcp = connect_tcp(
                &account.smtp_host,
                account.smtp_port,
                account.proxy_mode,
                account.proxy_url.as_deref(),
            )
            .await?;
            let mut reader = BufReader::new(&mut tcp);
            let _banner = read_smtp_reply(&mut reader).await?;
            send_smtp_cmd(reader.get_mut(), "EHLO seeyoumail.local").await?;
            let _ehlo = read_smtp_reply(&mut reader).await?;
            send_smtp_cmd(reader.get_mut(), "STARTTLS").await?;
            let (code, msg) = read_smtp_reply(&mut reader).await?;
            if code != 220 {
                return Err(CoreError::Network(format!("SMTP 拒绝 STARTTLS: {code} {msg}")));
            }
            drop(reader);
            let tls = upgrade_tls(tcp, &account.smtp_host).await?;
            drive_smtp(tls, &account.email, auth, recipients, raw_rfc5322, true).await
        }
    }
}

/// Test SMTP connectivity & authentication without sending any email.
pub async fn test_smtp_login(
    host: &str,
    port: u16,
    tls_mode: TlsMode,
    proxy_mode: ProxyMode,
    proxy_url: Option<&str>,
    email: &str,
    auth: &SmtpAuth,
) -> Result<()> {
    let mut tls = match tls_mode {
        TlsMode::Tls => connect_tls(host, port, proxy_mode, proxy_url).await?,
        TlsMode::Starttls => {
            let mut tcp = connect_tcp(host, port, proxy_mode, proxy_url).await?;
            let mut reader = BufReader::new(&mut tcp);
            let _ = read_smtp_reply(&mut reader).await?;
            send_smtp_cmd(reader.get_mut(), "EHLO seeyoumail.local").await?;
            let _ = read_smtp_reply(&mut reader).await?;
            send_smtp_cmd(reader.get_mut(), "STARTTLS").await?;
            let (code, msg) = read_smtp_reply(&mut reader).await?;
            if code != 220 {
                return Err(CoreError::Network(format!("SMTP 拒绝 STARTTLS: {code} {msg}")));
            }
            drop(reader);
            upgrade_tls(tcp, host).await?
        }
    };
    let mut reader = BufReader::new(&mut tls);
    if matches!(tls_mode, TlsMode::Tls) {
        let _ = read_smtp_reply(&mut reader).await?;
    }
    send_smtp_cmd(reader.get_mut(), "EHLO seeyoumail.local").await?;
    let _ = read_smtp_reply(&mut reader).await?;
    authenticate_smtp(&mut reader, email, auth).await?;
    let _ = send_smtp_cmd(reader.get_mut(), "QUIT").await;
    Ok(())
}

async fn drive_smtp<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    from_email: &str,
    auth: &SmtpAuth,
    recipients: &[String],
    raw_rfc5322: &[u8],
    already_upgraded: bool,
) -> Result<()> {
    let mut reader = BufReader::new(stream);
    if !already_upgraded {
        let (code, msg) = read_smtp_reply(&mut reader).await?;
        if code != 220 {
            return Err(CoreError::Network(format!("SMTP 连接失败: {code} {msg}")));
        }
    }
    send_smtp_cmd(reader.get_mut(), "EHLO seeyoumail.local").await?;
    let (code, msg) = read_smtp_reply(&mut reader).await?;
    if code >= 400 {
        return Err(CoreError::Protocol(format!("EHLO 失败: {code} {msg}")));
    }

    authenticate_smtp(&mut reader, from_email, auth).await?;

    send_smtp_cmd(reader.get_mut(), &format!("MAIL FROM:<{from_email}>")).await?;
    let (code, msg) = read_smtp_reply(&mut reader).await?;
    if code >= 400 {
        return Err(classify_smtp_error(code, &msg));
    }

    for rcpt in recipients {
        let trimmed = rcpt.trim();
        if trimmed.is_empty() {
            continue;
        }
        send_smtp_cmd(reader.get_mut(), &format!("RCPT TO:<{trimmed}>")).await?;
        let (code, msg) = read_smtp_reply(&mut reader).await?;
        if code >= 400 {
            return Err(classify_smtp_error(code, &msg));
        }
    }

    send_smtp_cmd(reader.get_mut(), "DATA").await?;
    let (code, msg) = read_smtp_reply(&mut reader).await?;
    if code != 354 {
        return Err(classify_smtp_error(code, &msg));
    }

    // Dot-stuffing per RFC 5321 Section 4.5.2
    let mut body = Vec::with_capacity(raw_rfc5322.len() + 64);
    for line in raw_rfc5322.split(|&b| b == b'\n') {
        let clean = line.strip_suffix(b"\r").unwrap_or(line);
        if clean.starts_with(b".") {
            body.push(b'.');
        }
        body.extend_from_slice(clean);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(b".\r\n");

    reader
        .get_mut()
        .write_all(&body)
        .await
        .map_err(|e| CoreError::Network(format!("SMTP DATA 写入失败: {e}")))?;
    reader
        .get_mut()
        .flush()
        .await
        .map_err(|e| CoreError::Network(format!("SMTP DATA 刷新失败: {e}")))?;

    let (code, msg) = read_smtp_reply(&mut reader).await?;
    if code >= 400 {
        return Err(classify_smtp_error(code, &msg));
    }

    let _ = send_smtp_cmd(reader.get_mut(), "QUIT").await;
    Ok(())
}

async fn authenticate_smtp<S: AsyncRead + AsyncWrite + Unpin>(
    reader: &mut BufReader<S>,
    email: &str,
    auth: &SmtpAuth,
) -> Result<()> {
    match auth {
        SmtpAuth::OAuth2 { access_token } => {
            let xoauth = BASE64.encode(build_xoauth2_string(email, access_token));
            send_smtp_cmd(reader.get_mut(), &format!("AUTH XOAUTH2 {xoauth}")).await?;
            let (code, msg) = read_smtp_reply(reader).await?;
            if code != 235 {
                return Err(CoreError::Auth(format!("SMTP XOAUTH2 认证失败: {code} {msg}")));
            }
            Ok(())
        }
        SmtpAuth::Password(pass) => {
            let plain = BASE64.encode(format!("\0{email}\0{pass}"));
            send_smtp_cmd(reader.get_mut(), &format!("AUTH PLAIN {plain}")).await?;
            let (code, msg) = read_smtp_reply(reader).await?;
            if code == 235 {
                return Ok(());
            }
            // Fallback to AUTH LOGIN for legacy mail servers
            send_smtp_cmd(reader.get_mut(), "AUTH LOGIN").await?;
            let (c1, _) = read_smtp_reply(reader).await?;
            if c1 != 334 {
                return Err(CoreError::Auth(format!("SMTP 认证失败: {code} {msg}")));
            }
            send_smtp_cmd(reader.get_mut(), &BASE64.encode(email)).await?;
            let (c2, _) = read_smtp_reply(reader).await?;
            if c2 != 334 {
                return Err(CoreError::Auth("SMTP AUTH LOGIN 用户名被拒绝".into()));
            }
            send_smtp_cmd(reader.get_mut(), &BASE64.encode(pass)).await?;
            let (c3, m3) = read_smtp_reply(reader).await?;
            if c3 != 235 {
                return Err(CoreError::Auth(format!("SMTP 密码/授权码认证失败: {c3} {m3}")));
            }
            Ok(())
        }
    }
}

async fn send_smtp_cmd<S: AsyncWrite + Unpin>(stream: &mut S, cmd: &str) -> Result<()> {
    stream
        .write_all(format!("{cmd}\r\n").as_bytes())
        .await
        .map_err(|e| CoreError::Network(format!("SMTP 命令发送失败: {e}")))?;
    stream
        .flush()
        .await
        .map_err(|e| CoreError::Network(format!("SMTP 刷新失败: {e}")))?;
    Ok(())
}

async fn read_smtp_reply<S: AsyncRead + Unpin>(reader: &mut BufReader<S>) -> Result<(u16, String)> {
    let mut lines = Vec::new();
    let mut code = 0u16;
    loop {
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .await
            .map_err(|e| CoreError::Network(format!("SMTP 读取响应失败: {e}")))?;
        if n == 0 {
            return Err(CoreError::Network("SMTP 服务器关闭连接".into()));
        }
        let trimmed = line.trim_end();
        if trimmed.len() >= 3 {
            if let Ok(c) = trimmed[..3].parse::<u16>() {
                code = c;
            }
        }
        let is_last = trimmed.len() < 4 || trimmed.as_bytes()[3] == b' ';
        lines.push(trimmed.to_string());
        if is_last {
            break;
        }
    }
    Ok((code, lines.join(" | ")))
}

fn classify_smtp_error(code: u16, msg: &str) -> CoreError {
    if (500..600).contains(&code) {
        CoreError::Protocol(format!("PERMANENT({code}): {msg}"))
    } else {
        CoreError::Network(format!("TEMPORARY({code}): {msg}"))
    }
}
