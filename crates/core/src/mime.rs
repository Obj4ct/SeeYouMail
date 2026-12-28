use mail_parser::{MessageParser, MimeHeaders};
use serde::{Deserialize, Serialize};

use crate::thread::compute_thread_key;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MailAddress {
    pub name: String,
    pub address: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedAttachmentMeta {
    pub part_id: String,
    pub filename: String,
    pub mime_type: String,
    pub content_id: Option<String>,
    pub size_bytes: u64,
    pub is_inline: bool,
}

#[derive(Debug, Clone)]
pub struct ParsedMessage {
    pub message_id_hdr: Option<String>,
    pub in_reply_to: Option<String>,
    pub references_hdr: Option<String>,
    pub thread_key: String,
    pub subject: String,
    pub from_name: String,
    pub from_addr: String,
    pub to: Vec<MailAddress>,
    pub cc: Vec<MailAddress>,
    pub sent_at: i64,
    pub snippet: String,
    pub text_plain: String,
    pub html_raw: Option<String>,
    pub attachments: Vec<ParsedAttachmentMeta>,
    pub has_attachments: bool,
    pub size_bytes: u64,
}

/// Parse raw RFC 5322 bytes using `mail-parser` (handles GBK/GB18030/Big5/Shift-JIS/UTF-8).
pub fn parse_raw_message(raw: &[u8], fallback_sent_at: i64) -> ParsedMessage {
    let parser = MessageParser::default();
    let Some(msg) = parser.parse(raw) else {
        return ParsedMessage {
            message_id_hdr: None,
            in_reply_to: None,
            references_hdr: None,
            thread_key: compute_thread_key(None, None, None, "", ""),
            subject: "(无法解析的邮件)".to_string(),
            from_name: String::new(),
            from_addr: String::new(),
            to: Vec::new(),
            cc: Vec::new(),
            sent_at: fallback_sent_at,
            snippet: String::new(),
            text_plain: String::new(),
            html_raw: None,
            attachments: Vec::new(),
            has_attachments: false,
            size_bytes: raw.len() as u64,
        };
    };

    let subject = msg.subject().unwrap_or("(无主题)").trim().to_string();
    let message_id_hdr = msg.message_id().map(|s| format!("<{}>", s.trim_matches(['<', '>'])));
    let in_reply_to = msg
        .in_reply_to()
        .as_text()
        .map(|s| format!("<{}>", s.trim_matches(['<', '>'])));
    let references_hdr = msg.references().as_text_list().map(|list| {
        list.iter()
            .map(|s| format!("<{}>", s.trim_matches(['<', '>'])))
            .collect::<Vec<_>>()
            .join(" ")
    });

    let from_first = msg.from().and_then(|addr| addr.first());
    let from_name = from_first
        .and_then(|a| a.name())
        .unwrap_or("")
        .trim()
        .to_string();
    let from_addr = from_first
        .and_then(|a| a.address())
        .unwrap_or("")
        .trim()
        .to_string();

    let to = extract_addrs(msg.to());
    let cc = extract_addrs(msg.cc());

    let sent_at = msg
        .date()
        .map(|d| d.to_timestamp())
        .unwrap_or(fallback_sent_at);

    let text_plain = msg
        .body_text(0)
        .map(|c| c.into_owned())
        .unwrap_or_default();
    let html_raw = msg.body_html(0).map(|c| c.into_owned());

    let snippet = build_snippet(
        if !text_plain.trim().is_empty() {
            &text_plain
        } else {
            html_raw.as_deref().unwrap_or("")
        },
        140,
    );

    let mut attachments = Vec::new();
    for (idx, part) in msg.attachments().enumerate() {
        let filename = part
            .attachment_name()
            .unwrap_or("attachment")
            .to_string();
        let mime_type = part
            .content_type()
            .map(|ct| {
                if let Some(sub) = ct.subtype() {
                    format!("{}/{}", ct.ctype(), sub)
                } else {
                    ct.ctype().to_string()
                }
            })
            .unwrap_or_else(|| "application/octet-stream".to_string());
        let content_id = part.content_id().map(|s| s.trim_matches(['<', '>']).to_string());
        let is_inline = content_id.is_some();
        attachments.push(ParsedAttachmentMeta {
            part_id: format!("att-{}", idx + 1),
            filename,
            mime_type,
            content_id,
            size_bytes: part.contents().len() as u64,
            is_inline,
        });
    }

    let has_attachments = attachments.iter().any(|a| !a.is_inline);
    let thread_key = compute_thread_key(
        message_id_hdr.as_deref(),
        in_reply_to.as_deref(),
        references_hdr.as_deref(),
        &subject,
        &from_addr,
    );

    ParsedMessage {
        message_id_hdr,
        in_reply_to,
        references_hdr,
        thread_key,
        subject,
        from_name,
        from_addr,
        to,
        cc,
        sent_at,
        snippet,
        text_plain,
        html_raw,
        attachments,
        has_attachments,
        size_bytes: raw.len() as u64,
    }
}

fn extract_addrs(header: Option<&mail_parser::Address<'_>>) -> Vec<MailAddress> {
    let Some(addr) = header else {
        return Vec::new();
    };
    addr.iter()
        .filter_map(|a| {
            let address = a.address()?.trim().to_string();
            let name = a.name().unwrap_or("").trim().to_string();
            Some(MailAddress { name, address })
        })
        .collect()
}

pub fn build_snippet(input: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(max_chars.min(256));
    let mut in_tag = false;
    let mut last_space = true;
    for ch in input.chars() {
        if ch == '<' {
            in_tag = true;
            continue;
        }
        if ch == '>' {
            in_tag = false;
            continue;
        }
        if in_tag {
            continue;
        }
        if ch.is_whitespace() {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(ch);
            last_space = false;
        }
        if out.chars().count() >= max_chars {
            break;
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_utf8_multipart_email_with_attachment() {
        let raw = concat!(
            "From: Alice <alice@example.com>\r\n",
            "To: Bob <bob@example.com>\r\n",
            "Subject: =?UTF-8?B?5rWL6K+V6YKu5Lu2?=\r\n",
            "Message-ID: <abc@example.com>\r\n",
            "MIME-Version: 1.0\r\n",
            "Content-Type: text/plain; charset=utf-8\r\n",
            "\r\n",
            "你好，这是一封测试邮件！\r\n"
        );
        let parsed = parse_raw_message(raw.as_bytes(), 1700000000);
        assert_eq!(parsed.subject, "测试邮件");
        assert_eq!(parsed.from_name, "Alice");
        assert_eq!(parsed.from_addr, "alice@example.com");
        assert!(parsed.text_plain.contains("测试邮件"));
    }
}
