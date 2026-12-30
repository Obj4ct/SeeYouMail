pub mod blobs;
pub mod carddav;
pub mod db;
pub mod export;
pub mod imap;
pub mod mime;
pub mod oauth;
pub mod otp;
pub mod providers;
pub mod proxy;
pub mod sanitize;
pub mod smtp;
pub mod thread;
pub mod updater;

use std::path::Path;
use seeyoumail_proto::AppConfig;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("platform error: {0}")]
    Platform(#[from] seeyoumail_platform::PlatformError),
    #[error("authentication error: {0}")]
    Auth(String),
    #[error("network error: {0}")]
    Network(String),
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid argument: {0}")]
    InvalidArg(String),
}

pub type Result<T> = std::result::Result<T, CoreError>;

/// Load non-sensitive AppConfig from `<DataDir>/config.json`, returning defaults if absent.
pub fn load_config(path: &Path) -> AppConfig {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Err(_) => AppConfig::default(),
    }
}

/// Atomically persist AppConfig to `<DataDir>/config.json`.
pub fn save_config(path: &Path, cfg: &AppConfig) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let data = serde_json::to_vec_pretty(cfg)?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}
