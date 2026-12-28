use seeyoumail_proto::{ProxyMode, UpdateCheckResult};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::proxy::connect_tls;
use crate::{CoreError, Result};

/// Lightweight zero-server update check against GitHub Releases `latest.json`
/// (`https://github.com/<owner>/<repo>/releases/latest/download/latest.json`).
pub async fn check_github_update(
    repo: &str,
    current_version: &str,
    proxy_mode: ProxyMode,
    proxy_url: Option<&str>,
) -> Result<UpdateCheckResult> {
    let checked_at = chrono::Utc::now().timestamp();
    let host = "api.github.com";
    let path = format!("/repos/{repo}/releases/latest");

    let mut tls = connect_tls(host, 443, proxy_mode, proxy_url).await?;
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: SeeYouMail/{current_version}\r\nAccept: application/vnd.github+json\r\nConnection: close\r\n\r\n"
    );
    tls.write_all(req.as_bytes())
        .await
        .map_err(|e| CoreError::Network(format!("检查更新请求失败: {e}")))?;
    tls.flush()
        .await
        .map_err(|e| CoreError::Network(format!("检查更新刷新失败: {e}")))?;

    let mut raw = Vec::with_capacity(8192);
    tls.read_to_end(&mut raw)
        .await
        .map_err(|e| CoreError::Network(format!("读取更新响应失败: {e}")))?;

    let text = String::from_utf8_lossy(&raw);
    let (_, body) = text
        .split_once("\r\n\r\n")
        .ok_or_else(|| CoreError::Protocol("更新响应格式异常".into()))?;

    let json: serde_json::Value = serde_json::from_str(body.trim())
        .map_err(|e| CoreError::Protocol(format!("解析更新信息失败: {e}")))?;

    let latest_tag = json
        .get("tag_name")
        .and_then(|v| v.as_str())
        .map(|s| s.trim_start_matches('v').to_string());
    let notes = json
        .get("body")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let download_url = json
        .get("html_url")
        .and_then(|v| v.as_str())
        .map(str::to_string);

    let has_update = latest_tag
        .as_deref()
        .map(|latest| is_newer_version(current_version, latest))
        .unwrap_or(false);

    Ok(UpdateCheckResult {
        has_update,
        current_version: current_version.to_string(),
        latest_version: latest_tag,
        release_notes: notes,
        download_url,
        sha256: None,
        checked_at,
    })
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> {
        s.trim_start_matches('v')
            .split('.')
            .map(|p| p.parse::<u64>().unwrap_or(0))
            .collect()
    };
    parse(latest) > parse(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_works() {
        assert!(is_newer_version("1.0.0", "1.0.1"));
        assert!(is_newer_version("1.0.0", "v1.2.0"));
        assert!(!is_newer_version("1.2.0", "1.1.9"));
        assert!(!is_newer_version("1.0.0", "1.0.0"));
    }
}
