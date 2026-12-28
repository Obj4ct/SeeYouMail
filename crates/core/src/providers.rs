use std::collections::HashMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

const EMBEDDED_PROVIDERS_JSON: &str = include_str!("../../../assets/providers.json");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthProviderConfig {
    pub auth_url: String,
    pub token_url: String,
    pub scopes: Vec<String>,
    #[serde(default)]
    pub default_client_id: String,
    #[serde(default)]
    pub extra_auth_params: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderPreset {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub domains: Vec<String>,
    pub imap_host: String,
    pub imap_port: u16,
    pub imap_tls: String,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_tls: String,
    pub default_auth: String,
    #[serde(default)]
    pub supported_auth: Vec<String>,
    #[serde(default)]
    pub requires_imap_id: bool,
    #[serde(default)]
    pub server_auto_saves_sent: bool,
    #[serde(default)]
    pub recommend_proxy: bool,
    #[serde(default)]
    pub oauth: Option<OAuthProviderConfig>,
    #[serde(default)]
    pub auth_hint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderRegistry {
    pub version: u32,
    pub providers: Vec<ProviderPreset>,
}

impl ProviderRegistry {
    pub fn load_default() -> Self {
        serde_json::from_str(EMBEDDED_PROVIDERS_JSON)
            .expect("embedded assets/providers.json must be valid JSON")
    }

    pub fn load_with_override(data_dir: &Path) -> Self {
        let custom = data_dir.join("providers.json");
        if let Ok(bytes) = std::fs::read(&custom) {
            if let Ok(reg) = serde_json::from_slice::<Self>(&bytes) {
                return reg;
            }
        }
        Self::load_default()
    }

    pub fn by_id(&self, id: &str) -> Option<&ProviderPreset> {
        self.providers.iter().find(|p| p.id.eq_ignore_ascii_case(id))
    }

    /// Detect provider preset automatically from an email address domain.
    pub fn detect_by_email(&self, email: &str) -> &ProviderPreset {
        let domain = email
            .rsplit('@')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();

        if !domain.is_empty() {
            for provider in &self.providers {
                if provider
                    .domains
                    .iter()
                    .any(|d| d.eq_ignore_ascii_case(&domain))
                {
                    return provider;
                }
            }
        }
        self.by_id("custom").unwrap_or(&self.providers[0])
    }

    pub fn requires_imap_id(&self, provider_id: &str, imap_host: &str) -> bool {
        if let Some(p) = self.by_id(provider_id) {
            if p.requires_imap_id {
                return true;
            }
        }
        let h = imap_host.to_ascii_lowercase();
        h.ends_with(".163.com") || h.ends_with(".126.com") || h.ends_with(".yeah.net")
    }

    pub fn server_auto_saves_sent(&self, provider_id: &str, smtp_host: &str) -> bool {
        if let Some(p) = self.by_id(provider_id) {
            return p.server_auto_saves_sent;
        }
        let h = smtp_host.to_ascii_lowercase();
        h.contains("gmail.com") || h.contains("office365.com") || h.contains("qq.com")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_detection_and_163_imap_id_work() {
        let reg = ProviderRegistry::load_default();
        assert_eq!(reg.detect_by_email("alice@163.com").id, "163");
        assert!(reg.requires_imap_id("163", "imap.163.com"));
        assert_eq!(reg.detect_by_email("bob@foxmail.com").id, "qq");
        assert_eq!(reg.detect_by_email("carol@gmail.com").id, "gmail");
        assert!(reg.server_auto_saves_sent("gmail", "smtp.gmail.com"));
        assert_eq!(reg.detect_by_email("dave@outlook.com").id, "outlook");
        assert_eq!(reg.detect_by_email("unknown@example.org").id, "custom");
    }
}
