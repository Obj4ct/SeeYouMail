use std::collections::HashMap;
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use seeyoumail_proto::ProxyMode;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use url::Url;

use crate::providers::OAuthProviderConfig;
use crate::proxy::connect_tls;
use crate::{CoreError, Result};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthTokenBundle {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at: i64,
    pub token_type: String,
    pub scope: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PkcePair {
    pub verifier: String,
    pub challenge: String,
    pub state: String,
}

/// Generate a cryptographically random PKCE S256 verifier/challenge and CSRF state.
pub fn generate_pkce_pair() -> PkcePair {
    let mut verifier_bytes = [0u8; 32];
    let mut state_bytes = [0u8; 16];
    let mut rng = rand::thread_rng();
    rng.fill_bytes(&mut verifier_bytes);
    rng.fill_bytes(&mut state_bytes);

    let verifier = URL_SAFE_NO_PAD.encode(verifier_bytes);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = URL_SAFE_NO_PAD.encode(state_bytes);
    PkcePair {
        verifier,
        challenge,
        state,
    }
}

/// Build the authorization URL for opening in the user's default system browser (RFC 8252).
pub fn build_authorization_url(
    cfg: &OAuthProviderConfig,
    client_id: &str,
    redirect_uri: &str,
    pkce: &PkcePair,
    login_hint: Option<&str>,
) -> Result<String> {
    let mut url = Url::parse(&cfg.auth_url)
        .map_err(|e| CoreError::InvalidArg(format!("无效 OAuth auth_url: {e}")))?;
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("response_type", "code");
        q.append_pair("client_id", client_id);
        q.append_pair("redirect_uri", redirect_uri);
        q.append_pair("scope", &cfg.scopes.join(" "));
        q.append_pair("state", &pkce.state);
        q.append_pair("code_challenge", &pkce.challenge);
        q.append_pair("code_challenge_method", "S256");
        if let Some(hint) = login_hint {
            if !hint.trim().is_empty() {
                q.append_pair("login_hint", hint.trim());
            }
        }
        for (k, v) in &cfg.extra_auth_params {
            q.append_pair(k, v);
        }
    }
    Ok(url.to_string())
}

/// Wait for a single OAuth loopback callback on an already-bound `TcpListener`.
/// Automatically times out after `timeout` (default 5 minutes).
pub async fn wait_for_oauth_callback(
    listener: TcpListener,
    expected_state: &str,
    timeout: Duration,
) -> Result<String> {
    let (mut stream, _) = tokio::time::timeout(timeout, listener.accept())
        .await
        .map_err(|_| CoreError::Auth("OAuth 授权超时（5 分钟未完成回调）".into()))?
        .map_err(|e| CoreError::Network(format!("OAuth 回调监听失败: {e}")))?;

    let mut buf = vec![0u8; 8192];
    let n = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut buf))
        .await
        .map_err(|_| CoreError::Network("读取 OAuth 回调请求超时".into()))?
        .map_err(|e| CoreError::Network(format!("读取 OAuth 回调请求失败: {e}")))?;

    let req = String::from_utf8_lossy(&buf[..n]);
    let first_line = req.lines().next().unwrap_or("");
    let path_and_query = first_line.split_whitespace().nth(1).unwrap_or("/");
    let parsed_url = Url::parse(&format!("http://127.0.0.1{path_and_query}"))
        .map_err(|e| CoreError::Protocol(format!("无效 OAuth 回调 URL: {e}")))?;

    let params: HashMap<String, String> = parsed_url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();

    let result = if let Some(err) = params.get("error") {
        let desc = params
            .get("error_description")
            .cloned()
            .unwrap_or_default();
        Err(CoreError::Auth(format!("授权被拒绝: {err} {desc}")))
    } else if params.get("state").map(String::as_str) != Some(expected_state) {
        Err(CoreError::Auth("OAuth state 校验失败，请重新发起授权".into()))
    } else if let Some(code) = params.get("code") {
        Ok(code.clone())
    } else {
        Err(CoreError::Auth("OAuth 回调中缺少授权码 code".into()))
    };

    let (status, html_body) = match &result {
        Ok(_) => (
            "200 OK",
            "<!doctype html><html lang='zh-CN'><head><meta charset='utf-8'><title>SeeYouMail 授权成功</title></head><body style='font-family:system-ui,sans-serif;text-align:center;padding:64px;background:#f8fafc;color:#0f172a;'><h2>授权成功</h2><p>您可以关闭此浏览器标签页并返回 <strong>SeeYouMail（思邮）</strong>。</p></body></html>",
        ),
        Err(e) => (
            "400 Bad Request",
            if e.to_string().is_empty() {
                "<!doctype html><html><body><h2>Authorization Failed</h2></body></html>"
            } else {
                "<!doctype html><html lang='zh-CN'><head><meta charset='utf-8'><title>SeeYouMail 授权失败</title></head><body style='font-family:system-ui,sans-serif;text-align:center;padding:64px;background:#fef2f2;color:#991b1b;'><h2>授权未完成</h2><p>请返回 SeeYouMail（思邮）重试。</p></body></html>"
            },
        ),
    };

    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html_body}",
        html_body.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.flush().await;
    result
}

/// Exchange an authorization code for access + refresh tokens over the account's configured proxy.
pub async fn exchange_code_for_tokens(
    token_url: &str,
    client_id: &str,
    client_secret: Option<&str>,
    code: &str,
    redirect_uri: &str,
    code_verifier: &str,
    proxy_mode: ProxyMode,
    proxy_url: Option<&str>,
) -> Result<OAuthTokenBundle> {
    let mut form = vec![
        ("grant_type", "authorization_code"),
        ("client_id", client_id),
        ("code", code),
        ("redirect_uri", redirect_uri),
        ("code_verifier", code_verifier),
    ];
    if let Some(secret) = client_secret {
        if !secret.trim().is_empty() {
            form.push(("client_secret", secret.trim()));
        }
    }
    post_token_form(token_url, &form, proxy_mode, proxy_url).await
}

/// Refresh an expired OAuth2 access token silently using its `refresh_token`.
pub async fn refresh_access_token(
    token_url: &str,
    client_id: &str,
    client_secret: Option<&str>,
    refresh_token: &str,
    proxy_mode: ProxyMode,
    proxy_url: Option<&str>,
) -> Result<OAuthTokenBundle> {
    let mut form = vec![
        ("grant_type", "refresh_token"),
        ("client_id", client_id),
        ("refresh_token", refresh_token),
    ];
    if let Some(secret) = client_secret {
        if !secret.trim().is_empty() {
            form.push(("client_secret", secret.trim()));
        }
    }
    let mut bundle = post_token_form(token_url, &form, proxy_mode, proxy_url).await?;
    if bundle.refresh_token.is_none() {
        bundle.refresh_token = Some(refresh_token.to_string());
    }
    Ok(bundle)
}

/// Build the raw XOAUTH2 SASL authentication string for IMAP/SMTP.
pub fn build_xoauth2_string(email: &str, access_token: &str) -> String {
    format!("user={email}\x01auth=Bearer {access_token}\x01\x01")
}

/// Minimal HTTP/1.1 POST client over Schannel TLS + account proxy (avoids pulling in reqwest/hyper).
async fn post_token_form(
    token_url: &str,
    form: &[(&str, &str)],
    proxy_mode: ProxyMode,
    proxy_url: Option<&str>,
) -> Result<OAuthTokenBundle> {
    let parsed = Url::parse(token_url)
        .map_err(|e| CoreError::InvalidArg(format!("无效 token_url: {e}")))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| CoreError::InvalidArg("token_url 缺少主机名".into()))?;
    let port = parsed.port().unwrap_or(443);
    let path = if let Some(q) = parsed.query() {
        format!("{}?{}", parsed.path(), q)
    } else {
        parsed.path().to_string()
    };

    let body = form_urlencoded_body(form);
    let mut tls = connect_tls(host, port, proxy_mode, proxy_url).await?;

    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/x-www-form-urlencoded\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    tls.write_all(req.as_bytes())
        .await
        .map_err(|e| CoreError::Network(format!("发送 OAuth 请求失败: {e}")))?;
    tls.flush()
        .await
        .map_err(|e| CoreError::Network(format!("刷新 OAuth 请求失败: {e}")))?;

    let mut resp_bytes = Vec::with_capacity(4096);
    tls.read_to_end(&mut resp_bytes)
        .await
        .map_err(|e| CoreError::Network(format!("读取 OAuth 响应失败: {e}")))?;

    let resp_str = String::from_utf8_lossy(&resp_bytes);
    let (_, raw_body) = resp_str
        .split_once("\r\n\r\n")
        .ok_or_else(|| CoreError::Protocol("OAuth 响应缺少 HTTP 头分隔符".into()))?;

    let json: serde_json::Value = serde_json::from_str(raw_body.trim())
        .map_err(|e| CoreError::Protocol(format!("解析 OAuth 响应 JSON 失败: {e}")))?;

    if let Some(err) = json.get("error").and_then(|v| v.as_str()) {
        let desc = json
            .get("error_description")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        return Err(CoreError::Auth(format!("OAuth 令牌交换失败: {err} {desc}")));
    }

    let access_token = json
        .get("access_token")
        .and_then(|v| v.as_str())
        .ok_or_else(|| CoreError::Auth("OAuth 响应缺少 access_token".into()))?
        .to_string();
    let refresh_token = json
        .get("refresh_token")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let expires_in = json
        .get("expires_in")
        .and_then(|v| v.as_i64())
        .unwrap_or(3600);
    let token_type = json
        .get("token_type")
        .and_then(|v| v.as_str())
        .unwrap_or("Bearer")
        .to_string();
    let scope = json
        .get("scope")
        .and_then(|v| v.as_str())
        .map(str::to_string);

    Ok(OAuthTokenBundle {
        access_token,
        refresh_token,
        expires_at: chrono::Utc::now().timestamp() + expires_in,
        token_type,
        scope,
    })
}

fn form_urlencoded_body(pairs: &[(&str, &str)]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        serializer.append_pair(k, v);
    }
    serializer.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_and_xoauth2_format_are_valid() {
        let pair = generate_pkce_pair();
        assert!(pair.verifier.len() >= 40);
        assert!(pair.challenge.len() >= 40);
        assert!(pair.state.len() >= 16);

        let xoauth = build_xoauth2_string("alice@gmail.com", "ya29.tok");
        assert_eq!(xoauth, "user=alice@gmail.com\x01auth=Bearer ya29.tok\x01\x01");
    }
}
