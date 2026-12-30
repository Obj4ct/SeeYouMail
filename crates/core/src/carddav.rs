use std::collections::HashSet;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use seeyoumail_proto::{AccountSummary, AuthType};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;

use crate::proxy::{connect_tcp, connect_tls};
use crate::{CoreError, Result};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(12);
const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct FetchedCardDavContact {
    pub email: String,
    pub display_name: String,
    pub group_path: String,
    pub title: String,
    pub phone: String,
}

/// Common public consumer email domains (non-enterprise).
pub fn is_public_email_domain(domain: &str) -> bool {
    matches!(
        domain.trim().to_ascii_lowercase().as_str(),
        "qq.com"
            | "vip.qq.com"
            | "foxmail.com"
            | "163.com"
            | "vip.163.com"
            | "126.com"
            | "yeah.net"
            | "gmail.com"
            | "googlemail.com"
            | "outlook.com"
            | "hotmail.com"
            | "live.com"
            | "msn.com"
            | "outlook.cn"
            | "icloud.com"
            | "me.com"
            | "mac.com"
            | "aliyun.com"
            | "sina.com"
            | "sina.cn"
            | "sohu.com"
            | "yahoo.com"
            | "proton.me"
            | "protonmail.com"
            | "seeyoumail.local"
    )
}

pub fn extract_email_domain(email: &str) -> String {
    email
        .rsplit_once('@')
        .map(|(_, d)| d.trim().to_ascii_lowercase())
        .unwrap_or_default()
}

/// Auto-discover CardDAV endpoints for an account and fetch contacts + org groups.
pub async fn discover_and_fetch_contacts(
    acc: &AccountSummary,
    secret: &str,
) -> Result<Vec<FetchedCardDavContact>> {
    let domain = extract_email_domain(&acc.email);
    if domain.is_empty() {
        return Err(CoreError::InvalidArg("无效的邮箱地址".into()));
    }

    let auth_header = match acc.auth_type {
        AuthType::Password => {
            let token = BASE64.encode(format!("{}:{}", acc.email, secret));
            format!("Basic {token}")
        }
        AuthType::Oauth2 => format!("Bearer {secret}"),
    };

    let candidates = build_candidate_urls(acc, &domain);
    let mut last_err: Option<String> = None;

    for candidate in candidates {
        match try_fetch_from_endpoint(acc, &auth_header, &candidate).await {
            Ok(contacts) if !contacts.is_empty() => return Ok(contacts),
            Ok(_) => {
                // Endpoint responded validly with CardDAV, just 0 contacts
                return Ok(Vec::new());
            }
            Err(e) => {
                last_err = Some(e.to_string());
            }
        }
    }

    Err(CoreError::NotFound(last_err.unwrap_or_else(|| {
        "未检测到该邮箱域名可用的 CardDAV 通讯录服务".into()
    })))
}

fn build_candidate_urls(acc: &AccountSummary, domain: &str) -> Vec<String> {
    let mut urls = Vec::new();
    let imap_lower = acc.imap_host.trim().to_ascii_lowercase();

    // Known Chinese enterprise mail providers
    if acc.provider_id == "aliyun_qiye" || imap_lower.contains("qiye.aliyun.com") {
        urls.push("https://carddav.qiye.aliyun.com/.well-known/carddav".to_string());
        urls.push("https://carddav.qiye.aliyun.com/".to_string());
    } else if acc.provider_id == "tencent_exmail" || imap_lower.contains("exmail.qq.com") {
        urls.push("https://dav.exmail.qq.com/.well-known/carddav".to_string());
        urls.push("https://carddav.exmail.qq.com/.well-known/carddav".to_string());
    } else if imap_lower.contains("qiye.163.com") {
        urls.push("https://contacts.qiye.163.com/.well-known/carddav".to_string());
        urls.push("https://contactshz.qiye.163.com/.well-known/carddav".to_string());
    }

    // Derive from IMAP host if custom/self-hosted (e.g. imap.kingtopinfo.com -> carddav.kingtopinfo.com / mail.kingtopinfo.com)
    if let Some(stripped) = imap_lower.strip_prefix("imap.") {
        if stripped != domain {
            urls.push(format!("https://carddav.{stripped}/.well-known/carddav"));
            urls.push(format!("https://dav.{stripped}/.well-known/carddav"));
            urls.push(format!("https://mail.{stripped}/.well-known/carddav"));
        }
    }

    // Standard RFC 6764 well-known paths on the email domain
    urls.push(format!("https://carddav.{domain}/.well-known/carddav"));
    urls.push(format!("https://dav.{domain}/.well-known/carddav"));
    urls.push(format!("https://mail.{domain}/.well-known/carddav"));
    urls.push(format!("https://{domain}/.well-known/carddav"));
    urls.push(format!("https://contacts.{domain}/.well-known/carddav"));

    // Deduplicate while preserving priority order
    let mut seen = HashSet::new();
    urls.retain(|u| seen.insert(u.clone()));
    urls
}

async fn try_fetch_from_endpoint(
    acc: &AccountSummary,
    auth_header: &str,
    entry_url: &str,
) -> Result<Vec<FetchedCardDavContact>> {
    // Step 1: Discover current-user-principal
    let principal_body = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:">
  <d:prop>
    <d:current-user-principal/>
  </d:prop>
</d:propfind>"#;

    let (status, final_url, body) =
        dav_request(acc, "PROPFIND", entry_url, auth_header, Some("0"), principal_body).await?;
    if status == 401 || status == 403 {
        return Err(CoreError::Auth("CardDAV 认证失败，请检查账号密码或授权码".into()));
    }
    if !(200..300).contains(&status) {
        return Err(CoreError::Network(format!("HTTP {status}")));
    }

    let principal_href = extract_nested_href(&body, "current-user-principal")
        .unwrap_or_else(|| final_url.clone());
    let principal_url = resolve_url(&final_url, &principal_href)?;

    // Step 2: Discover addressbook-home-set
    let home_body = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:carddav">
  <d:prop>
    <c:addressbook-home-set/>
  </d:prop>
</d:propfind>"#;

    let (status2, home_base_url, body2) =
        dav_request(acc, "PROPFIND", &principal_url, auth_header, Some("0"), home_body).await?;
    if !(200..300).contains(&status2) {
        return Err(CoreError::Protocol(format!("addressbook-home-set HTTP {status2}")));
    }

    let home_href = extract_nested_href(&body2, "addressbook-home-set")
        .unwrap_or_else(|| home_base_url.clone());
    let home_url = resolve_url(&home_base_url, &home_href)?;

    // Step 3: List addressbook collections
    let list_body = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:carddav">
  <d:prop>
    <d:resourcetype/>
    <d:displayname/>
  </d:prop>
</d:propfind>"#;

    let (status3, list_base_url, body3) =
        dav_request(acc, "PROPFIND", &home_url, auth_header, Some("1"), list_body).await?;
    if !(200..300).contains(&status3) {
        return Err(CoreError::Protocol(format!("list addressbooks HTTP {status3}")));
    }

    let collections = parse_addressbook_collections(&body3, &list_base_url);
    let mut all_contacts = Vec::new();
    let mut seen_keys = HashSet::new();

    let query_body = r#"<?xml version="1.0" encoding="utf-8"?>
<c:addressbook-query xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:carddav">
  <d:prop>
    <d:getetag/>
    <c:address-data/>
  </d:prop>
</c:addressbook-query>"#;

    for (ab_url, ab_name) in collections {
        if let Ok((st, _, rep_body)) =
            dav_request(acc, "REPORT", &ab_url, auth_header, Some("1"), query_body).await
        {
            if (200..300).contains(&st) {
                for vcard in extract_address_data_blocks(&rep_body) {
                    for mut c in parse_vcard(&vcard) {
                        if c.group_path.is_empty() && !ab_name.is_empty() {
                            c.group_path = ab_name.clone();
                        }
                        let key = format!("{}|{}", c.email.to_ascii_lowercase(), c.group_path);
                        if seen_keys.insert(key) {
                            all_contacts.push(c);
                        }
                    }
                }
            }
        }
    }

    Ok(all_contacts)
}

async fn dav_request(
    acc: &AccountSummary,
    method: &str,
    url_str: &str,
    auth_header: &str,
    depth: Option<&str>,
    body: &str,
) -> Result<(u16, String, String)> {
    let mut current_url = url_str.to_string();
    for _ in 0..4 {
        let parsed = Url::parse(&current_url)
            .map_err(|e| CoreError::InvalidArg(format!("无效 URL {current_url}: {e}")))?;
        let is_https = parsed.scheme().eq_ignore_ascii_case("https");
        let host = parsed
            .host_str()
            .ok_or_else(|| CoreError::InvalidArg("URL 缺少主机名".into()))?
            .to_string();
        let port = parsed.port().unwrap_or(if is_https { 443 } else { 80 });
        let mut path = parsed.path().to_string();
        if path.is_empty() {
            path.push('/');
        }
        if let Some(q) = parsed.query() {
            path.push('?');
            path.push_str(q);
        }

        let mut req = format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: SeeYouMail/1.0\r\nAuthorization: {auth_header}\r\nContent-Type: application/xml; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n",
            body.len()
        );
        if let Some(d) = depth {
            req.push_str(&format!("Depth: {d}\r\n"));
        }
        req.push_str("\r\n");
        req.push_str(body);

        let raw_resp = tokio::time::timeout(REQUEST_TIMEOUT, async {
            let mut buf = Vec::new();
            if is_https {
                let mut tls = connect_tls(&host, port, acc.proxy_mode, acc.proxy_url.as_deref()).await?;
                tls.write_all(req.as_bytes())
                    .await
                    .map_err(|e| CoreError::Network(format!("CardDAV 发送失败: {e}")))?;
                let mut chunk = [0u8; 8192];
                loop {
                    let n = tls
                        .read(&mut chunk)
                        .await
                        .map_err(|e| CoreError::Network(format!("CardDAV 读取失败: {e}")))?;
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.len() > MAX_RESPONSE_BYTES {
                        break;
                    }
                }
            } else {
                let mut tcp = connect_tcp(&host, port, acc.proxy_mode, acc.proxy_url.as_deref()).await?;
                tcp.write_all(req.as_bytes())
                    .await
                    .map_err(|e| CoreError::Network(format!("CardDAV 发送失败: {e}")))?;
                let mut chunk = [0u8; 8192];
                loop {
                    let n = tcp
                        .read(&mut chunk)
                        .await
                        .map_err(|e| CoreError::Network(format!("CardDAV 读取失败: {e}")))?;
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.len() > MAX_RESPONSE_BYTES {
                        break;
                    }
                }
            }
            Ok::<Vec<u8>, CoreError>(buf)
        })
        .await
        .map_err(|_| CoreError::Network(format!("CardDAV 请求超时: {host}")))??;

        let (status, location, resp_body) = parse_http_response(&raw_resp)?;
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if let Some(loc) = location {
                current_url = resolve_url(&current_url, &loc)?;
                continue;
            }
        }
        return Ok((status, current_url, resp_body));
    }
    Err(CoreError::Network("CardDAV 重定向次数过多".into()))
}

fn parse_http_response(raw: &[u8]) -> Result<(u16, Option<String>, String)> {
    let sep = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| CoreError::Protocol("无效 HTTP 响应".into()))?;
    let header_str = String::from_utf8_lossy(&raw[..sep]);
    let mut lines = header_str.lines();
    let status_line = lines
        .next()
        .ok_or_else(|| CoreError::Protocol("缺少 HTTP 状态行".into()))?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| CoreError::Protocol(format!("无法解析状态码: {status_line}")))?;

    let mut location = None;
    let mut is_chunked = false;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if kl == "location" {
                location = Some(val.to_string());
            } else if kl == "transfer-encoding" && val.to_ascii_lowercase().contains("chunked") {
                is_chunked = true;
            }
        }
    }

    let body_bytes = &raw[sep + 4..];
    let decoded = if is_chunked {
        decode_chunked(body_bytes)
    } else {
        body_bytes.to_vec()
    };
    Ok((status, location, String::from_utf8_lossy(&decoded).to_string()))
}

fn decode_chunked(mut data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let Some(pos) = data.windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let size_str = String::from_utf8_lossy(&data[..pos]);
        let hex_part = size_str.split(';').next().unwrap_or("").trim();
        let Ok(len) = usize::from_str_radix(hex_part, 16) else {
            break;
        };
        if len == 0 {
            break;
        }
        let start = pos + 2;
        if start + len > data.len() {
            out.extend_from_slice(&data[start..]);
            break;
        }
        out.extend_from_slice(&data[start..start + len]);
        let next_start = start + len;
        if next_start + 2 <= data.len() && &data[next_start..next_start + 2] == b"\r\n" {
            data = &data[next_start + 2..];
        } else {
            data = &data[next_start..];
        }
    }
    out
}

fn resolve_url(base: &str, href: &str) -> Result<String> {
    let base_url = Url::parse(base).map_err(|e| CoreError::InvalidArg(e.to_string()))?;
    let joined = base_url
        .join(href.trim())
        .map_err(|e| CoreError::InvalidArg(e.to_string()))?;
    Ok(joined.to_string())
}

fn extract_tag_inner(xml: &str, local_name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let lower = xml.to_ascii_lowercase();
    let mut cursor = 0usize;
    let target = local_name.to_ascii_lowercase();

    while cursor < lower.len() {
        let Some(lt_rel) = lower[cursor..].find('<') else {
            break;
        };
        let lt = cursor + lt_rel;
        let Some(gt_rel) = lower[lt..].find('>') else {
            break;
        };
        let gt = lt + gt_rel;
        let tag_raw = lower[lt + 1..gt].trim();
        if tag_raw.starts_with('/') || tag_raw.starts_with('?') || tag_raw.starts_with('!') {
            cursor = gt + 1;
            continue;
        }
        let self_closing = tag_raw.ends_with('/');
        let tag_name = tag_raw
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_end_matches('/');
        let tag_local = tag_name.rsplit(':').next().unwrap_or(tag_name);

        if tag_local == target {
            if self_closing {
                out.push(String::new());
                cursor = gt + 1;
                continue;
            }
            // Find matching closing tag
            let content_start = gt + 1;
            let mut search_pos = content_start;
            let mut found_end = None;
            while let Some(c_rel) = lower[search_pos..].find("</") {
                let c_lt = search_pos + c_rel;
                let Some(c_gt_rel) = lower[c_lt..].find('>') else {
                    break;
                };
                let c_gt = c_lt + c_gt_rel;
                let close_name = lower[c_lt + 2..c_gt].trim();
                let close_local = close_name.rsplit(':').next().unwrap_or(close_name);
                if close_local == target {
                    found_end = Some((c_lt, c_gt + 1));
                    break;
                }
                search_pos = c_gt + 1;
            }
            if let Some((end_idx, next_cursor)) = found_end {
                out.push(xml[content_start..end_idx].to_string());
                cursor = next_cursor;
                continue;
            }
        }
        cursor = gt + 1;
    }
    out
}

fn extract_nested_href(xml: &str, outer_tag: &str) -> Option<String> {
    for block in extract_tag_inner(xml, outer_tag) {
        if let Some(href) = extract_tag_inner(&block, "href").into_iter().next() {
            let trimmed = xml_unescape(href.trim());
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

fn parse_addressbook_collections(xml: &str, base_url: &str) -> Vec<(String, String)> {
    let mut result = Vec::new();
    for resp in extract_tag_inner(xml, "response") {
        let rtype = extract_tag_inner(&resp, "resourcetype")
            .into_iter()
            .next()
            .unwrap_or_default();
        if !rtype.to_ascii_lowercase().contains("addressbook") {
            continue;
        }
        let Some(href) = extract_tag_inner(&resp, "href").into_iter().next() else {
            continue;
        };
        let Ok(abs_url) = resolve_url(base_url, &xml_unescape(href.trim())) else {
            continue;
        };
        let display_name = extract_tag_inner(&resp, "displayname")
            .into_iter()
            .next()
            .map(|s| xml_unescape(s.trim()))
            .unwrap_or_default();
        result.push((abs_url, display_name));
    }
    result
}

fn extract_address_data_blocks(xml: &str) -> Vec<String> {
    extract_tag_inner(xml, "address-data")
        .into_iter()
        .map(|s| {
            let trimmed = s.trim();
            if let Some(inner) = trimmed
                .strip_prefix("<![CDATA[")
                .and_then(|v| v.strip_suffix("]]>"))
            {
                inner.to_string()
            } else {
                xml_unescape(trimmed)
            }
        })
        .filter(|s| !s.is_empty())
        .collect()
}

fn xml_unescape(input: &str) -> String {
    input
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Parse a single vCard (3.0 / 4.0) into one or more `FetchedCardDavContact` entries (one per EMAIL).
pub fn parse_vcard(raw: &str) -> Vec<FetchedCardDavContact> {
    // Unfold RFC 6350 folded lines (CRLF/LF followed by space or tab)
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<String> = Vec::new();
    for line in normalized.split('\n') {
        if let Some(rest) = line.strip_prefix(' ').or_else(|| line.strip_prefix('\t')) {
            if let Some(last) = lines.last_mut() {
                last.push_str(rest);
            }
        } else if !line.trim().is_empty() {
            lines.push(line.to_string());
        }
    }

    let mut fn_name = String::new();
    let mut n_name = String::new();
    let mut org_path = String::new();
    let mut categories = String::new();
    let mut title = String::new();
    let mut phone = String::new();
    let mut emails: Vec<String> = Vec::new();

    for line in lines {
        let Some((lhs, rhs)) = line.split_once(':') else {
            continue;
        };
        let prop = lhs
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_uppercase();
        let val = vcard_unescape(rhs.trim());
        match prop.as_str() {
            "FN" if fn_name.is_empty() => fn_name = val,
            "N" if n_name.is_empty() => {
                let parts: Vec<&str> = val
                    .split(';')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect();
                if !parts.is_empty() {
                    n_name = parts.join(" ");
                }
            }
            "ORG" if org_path.is_empty() => {
                let segments: Vec<&str> = rhs
                    .trim()
                    .split(';')
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .collect();
                if !segments.is_empty() {
                    org_path = segments
                        .into_iter()
                        .map(vcard_unescape)
                        .collect::<Vec<_>>()
                        .join("/");
                }
            }
            "CATEGORIES" if categories.is_empty() => {
                let first = rhs
                    .trim()
                    .split(',')
                    .map(str::trim)
                    .find(|s| !s.is_empty());
                if let Some(c) = first {
                    categories = vcard_unescape(c);
                }
            }
            "TITLE" if title.is_empty() => title = val,
            "TEL" if phone.is_empty() => phone = val,
            "EMAIL" => {
                let clean = val
                    .trim()
                    .trim_start_matches("mailto:")
                    .trim_start_matches("MAILTO:")
                    .trim()
                    .to_string();
                if clean.contains('@') && !emails.iter().any(|e| e.eq_ignore_ascii_case(&clean)) {
                    emails.push(clean);
                }
            }
            _ => {}
        }
    }

    let display_name = if !fn_name.is_empty() { fn_name } else { n_name };
    let group_path = if !org_path.is_empty() {
        org_path
    } else {
        categories
    };

    emails
        .into_iter()
        .map(|email| FetchedCardDavContact {
            display_name: if display_name.is_empty() {
                email.clone()
            } else {
                display_name.clone()
            },
            email,
            group_path: group_path.clone(),
            title: title.clone(),
            phone: phone.clone(),
        })
        .collect()
}

fn vcard_unescape(input: &str) -> String {
    input
        .replace("\\n", " ")
        .replace("\\N", " ")
        .replace("\\,", ",")
        .replace("\\;", ";")
        .replace("\\\\", "\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_enterprise_vcard_with_multilevel_org() {
        let sample = "\
BEGIN:VCARD\r\n\
VERSION:3.0\r\n\
FN:张三\r\n\
ORG:飞利信;厦门精图;研发部\r\n\
TITLE:高级工程师\r\n\
EMAIL;TYPE=WORK:zhangsan@kingtopinfo.com\r\n\
TEL;TYPE=CELL:13800138000\r\n\
END:VCARD\r\n";
        let list = parse_vcard(sample);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].display_name, "张三");
        assert_eq!(list[0].email, "zhangsan@kingtopinfo.com");
        assert_eq!(list[0].group_path, "飞利信/厦门精图/研发部");
        assert_eq!(list[0].title, "高级工程师");
        assert_eq!(list[0].phone, "13800138000");
    }

    #[test]
    fn identifies_public_vs_enterprise_domains() {
        assert!(is_public_email_domain("qq.com"));
        assert!(is_public_email_domain("163.com"));
        assert!(!is_public_email_domain("kingtopinfo.com"));
    }
}
