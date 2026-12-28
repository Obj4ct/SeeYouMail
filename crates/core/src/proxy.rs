use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use seeyoumail_platform::read_system_proxy;
use seeyoumail_proto::ProxyMode;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_native_tls::TlsStream;
use tokio_socks::tcp::Socks5Stream;
use url::Url;

use crate::{CoreError, Result};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// Resolve the effective proxy URL for an account based on its `ProxyMode`.
pub fn resolve_proxy_url(mode: ProxyMode, custom_url: Option<&str>) -> Option<String> {
    match mode {
        ProxyMode::Direct => None,
        ProxyMode::System => read_system_proxy(),
        ProxyMode::Custom => custom_url
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    }
}

/// Establish a raw TCP connection to `host:port`, optionally tunneling through a SOCKS5 or HTTP CONNECT proxy.
pub async fn connect_tcp(
    host: &str,
    port: u16,
    proxy_mode: ProxyMode,
    proxy_url: Option<&str>,
) -> Result<TcpStream> {
    let effective = resolve_proxy_url(proxy_mode, proxy_url);
    match effective {
        None => tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect((host, port)))
            .await
            .map_err(|_| CoreError::Network(format!("连接 {host}:{port} 超时")))?
            .map_err(|e| CoreError::Network(format!("连接 {host}:{port} 失败: {e}"))),
        Some(proxy_str) => {
            let parsed = Url::parse(&proxy_str)
                .map_err(|e| CoreError::InvalidArg(format!("无效代理地址 {proxy_str}: {e}")))?;
            let scheme = parsed.scheme().to_ascii_lowercase();
            let p_host = parsed
                .host_str()
                .ok_or_else(|| CoreError::InvalidArg(format!("代理缺少主机名: {proxy_str}")))?;
            let p_port = parsed.port().unwrap_or(match scheme.as_str() {
                "socks5" | "socks5h" | "socks" => 1080,
                _ => 7890,
            });
            let user = if parsed.username().is_empty() {
                None
            } else {
                Some(parsed.username().to_string())
            };
            let pass = parsed.password().map(str::to_string);

            match scheme.as_str() {
                "socks5" | "socks5h" | "socks" => {
                    let fut = async {
                        let stream = match (user.as_deref(), pass.as_deref()) {
                            (Some(u), Some(p)) => {
                                Socks5Stream::connect_with_password(
                                    (p_host, p_port),
                                    (host, port),
                                    u,
                                    p,
                                )
                                .await
                            }
                            _ => Socks5Stream::connect((p_host, p_port), (host, port)).await,
                        }
                        .map_err(|e| CoreError::Network(format!("SOCKS5 代理连接失败: {e}")))?;
                        Ok::<TcpStream, CoreError>(stream.into_inner())
                    };
                    tokio::time::timeout(CONNECT_TIMEOUT, fut)
                        .await
                        .map_err(|_| CoreError::Network("SOCKS5 代理连接超时".into()))?
                }
                "http" | "https" => {
                    tokio::time::timeout(
                        CONNECT_TIMEOUT,
                        http_connect_tunnel(p_host, p_port, host, port, user.as_deref(), pass.as_deref()),
                    )
                    .await
                    .map_err(|_| CoreError::Network("HTTP 代理连接超时".into()))?
                }
                other => Err(CoreError::InvalidArg(format!("不支持的代理协议: {other}"))),
            }
        }
    }
}

async fn http_connect_tunnel(
    proxy_host: &str,
    proxy_port: u16,
    target_host: &str,
    target_port: u16,
    username: Option<&str>,
    password: Option<&str>,
) -> Result<TcpStream> {
    let mut stream = TcpStream::connect((proxy_host, proxy_port))
        .await
        .map_err(|e| CoreError::Network(format!("连接 HTTP 代理 {proxy_host}:{proxy_port} 失败: {e}")))?;

    let mut req = format!(
        "CONNECT {target_host}:{target_port} HTTP/1.1\r\nHost: {target_host}:{target_port}\r\nProxy-Connection: keep-alive\r\n"
    );
    if let (Some(u), Some(p)) = (username, password) {
        let auth = BASE64.encode(format!("{u}:{p}"));
        req.push_str(&format!("Proxy-Authorization: Basic {auth}\r\n"));
    }
    req.push_str("\r\n");

    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| CoreError::Network(format!("HTTP CONNECT 发送失败: {e}")))?;

    let mut buf = vec![0u8; 4096];
    let mut total = 0usize;
    loop {
        let n = stream
            .read(&mut buf[total..])
            .await
            .map_err(|e| CoreError::Network(format!("HTTP CONNECT 响应读取失败: {e}")))?;
        if n == 0 {
            return Err(CoreError::Network("HTTP 代理提前关闭连接".into()));
        }
        total += n;
        if let Some(pos) = buf[..total].windows(4).position(|w| w == b"\r\n\r\n") {
            let status_line = String::from_utf8_lossy(&buf[..pos])
                .lines()
                .next()
                .unwrap_or("")
                .to_string();
            if status_line.contains(" 200 ") || status_line.ends_with(" 200") {
                return Ok(stream);
            }
            return Err(CoreError::Network(format!(
                "HTTP 代理拒绝连接: {status_line}"
            )));
        }
        if total >= buf.len() {
            return Err(CoreError::Network("HTTP 代理响应头过长".into()));
        }
    }
}

/// Upgrade a connected `TcpStream` to TLS using the OS native TLS stack (Windows Schannel).
pub async fn upgrade_tls(stream: TcpStream, host: &str) -> Result<TlsStream<TcpStream>> {
    let connector = native_tls::TlsConnector::builder()
        .build()
        .map_err(|e| CoreError::Network(format!("TLS 初始化失败: {e}")))?;
    let async_connector = tokio_native_tls::TlsConnector::from(connector);
    tokio::time::timeout(CONNECT_TIMEOUT, async_connector.connect(host, stream))
        .await
        .map_err(|_| CoreError::Network(format!("TLS 握手 {host} 超时")))?
        .map_err(|e| CoreError::Network(format!("TLS 握手 {host} 失败: {e}")))
}

/// Connect directly over TLS (Schannel) with optional per-account proxy.
pub async fn connect_tls(
    host: &str,
    port: u16,
    proxy_mode: ProxyMode,
    proxy_url: Option<&str>,
) -> Result<TlsStream<TcpStream>> {
    let tcp = connect_tcp(host, port, proxy_mode, proxy_url).await?;
    upgrade_tls(tcp, host).await
}
