use std::path::Path;

use regex::Regex;
use serde::{Deserialize, Serialize};

const EMBEDDED_OTP_RULES_JSON: &str = include_str!("../../../assets/otp-rules.json");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SenderOtpRule {
    pub name: String,
    pub sender_contains: String,
    pub regex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OtpRulesConfig {
    pub version: u32,
    pub max_age_secs: i64,
    pub max_scan_chars: usize,
    pub window_chars: usize,
    pub min_code_len: usize,
    pub max_code_len: usize,
    pub exclude_year_min: u32,
    pub exclude_year_max: u32,
    pub keywords_zh: Vec<String>,
    pub keywords_en: Vec<String>,
    #[serde(default)]
    pub sender_rules: Vec<SenderOtpRule>,
}

pub struct OtpExtractor {
    rules: OtpRulesConfig,
    compiled_sender_rules: Vec<(String, Regex)>,
    candidate_re: Regex,
}

impl OtpExtractor {
    pub fn load_default() -> Self {
        let rules: OtpRulesConfig = serde_json::from_str(EMBEDDED_OTP_RULES_JSON)
            .expect("embedded assets/otp-rules.json must be valid JSON");
        Self::from_config(rules)
    }

    pub fn load_with_override(data_dir: &Path) -> Self {
        let custom = data_dir.join("otp-rules.json");
        if let Ok(bytes) = std::fs::read(&custom) {
            if let Ok(rules) = serde_json::from_slice::<OtpRulesConfig>(&bytes) {
                return Self::from_config(rules);
            }
        }
        Self::load_default()
    }

    pub fn from_config(rules: OtpRulesConfig) -> Self {
        let compiled_sender_rules = rules
            .sender_rules
            .iter()
            .filter_map(|r| {
                Regex::new(&format!("(?is){}", r.regex))
                    .ok()
                    .map(|re| (r.sender_contains.to_ascii_lowercase(), re))
            })
            .collect();

        // Matches 4-8 character numeric or uppercase-alphanumeric tokens, avoiding adjacent alnum
        let candidate_re = Regex::new(
            r"(?i)(?:^|[^A-Za-z0-9#￥¥$€])([0-9]{4,8}|[A-Z0-9]{5,8})(?:$|[^A-Za-z0-9])",
        )
        .expect("valid candidate regex");

        Self {
            rules,
            compiled_sender_rules,
            candidate_re,
        }
    }

    pub fn max_age_secs(&self) -> i64 {
        self.rules.max_age_secs
    }

    /// Extract a verification / OTP code from subject and plain text body.
    /// Scans at most `max_scan_chars` (default 1500) to guarantee <1ms runtime.
    pub fn extract(&self, from_addr: &str, subject: &str, text_plain: &str) -> Option<String> {
        let truncated_body: String = text_plain.chars().take(self.rules.max_scan_chars).collect();
        let combined = format!("{subject}\n{truncated_body}");
        let sender_lower = from_addr.to_ascii_lowercase();

        // Stage 0: Sender-specific high-confidence regex overrides
        for (needle, re) in &self.compiled_sender_rules {
            if sender_lower.contains(needle) {
                for caps in re.captures_iter(&combined) {
                    if let Some(m) = caps.get(1) {
                        let code = m.as_str().trim();
                        if self.is_valid_candidate(code, &combined, m.start(), m.end()) {
                            return Some(code.to_string());
                        }
                    }
                }
            }
        }

        // Stage 1: Keyword gating (ZH exact + EN case-insensitive)
        let combined_lower = combined.to_lowercase();
        let mut keyword_positions: Vec<(usize, usize)> = Vec::new();

        for kw in &self.rules.keywords_zh {
            for (idx, _) in combined.match_indices(kw.as_str()) {
                keyword_positions.push((idx, idx + kw.len()));
            }
        }
        for kw in &self.rules.keywords_en {
            let kw_lower = kw.to_lowercase();
            for (idx, _) in combined_lower.match_indices(&kw_lower) {
                keyword_positions.push((idx, idx + kw_lower.len()));
            }
        }

        if keyword_positions.is_empty() {
            return None;
        }

        // Stage 2: Extract candidates around keyword windows and score them
        let mut best: Option<(i32, String)> = None;

        for (kw_start, kw_end) in keyword_positions {
            let win_start = floor_char_boundary_back(&combined, kw_start, self.rules.window_chars);
            let win_end = ceil_char_boundary_fwd(&combined, kw_end, self.rules.window_chars * 2);
            let window = &combined[win_start..win_end];

            for caps in self.candidate_re.captures_iter(window) {
                let Some(m) = caps.get(1) else { continue };
                let token = m.as_str();
                let abs_start = win_start + m.start();
                let abs_end = win_start + m.end();

                if !self.is_valid_candidate(token, &combined, abs_start, abs_end) {
                    continue;
                }

                let score = self.score_candidate(token, abs_start, kw_start, kw_end);
                match &best {
                    Some((best_score, _)) if *best_score >= score => {}
                    _ => best = Some((score, token.to_string())),
                }
            }
        }

        best.map(|(_, code)| code)
    }

    fn is_valid_candidate(
        &self,
        token: &str,
        full_text: &str,
        start: usize,
        end: usize,
    ) -> bool {
        let len = token.len();
        if len < self.rules.min_code_len || len > self.rules.max_code_len {
            return false;
        }
        // Must contain at least one digit (reject pure English words like "login" / "valid")
        if !token.bytes().any(|b| b.is_ascii_digit()) {
            return false;
        }
        // Reject lowercase-containing alphanumeric words unless pure numeric
        let is_pure_digits = token.bytes().all(|b| b.is_ascii_digit());
        if !is_pure_digits && token.bytes().any(|b| b.is_ascii_lowercase()) {
            return false;
        }

        // Exclude years like 2024..2035
        if is_pure_digits && len == 4 {
            if let Ok(year) = token.parse::<u32>() {
                if year >= self.rules.exclude_year_min && year <= self.rules.exclude_year_max {
                    return false;
                }
            }
        }

        // Context checks before and after token
        let before = &full_text[..start];
        let after = &full_text[end..];

        // Exclude hex color codes (#123456)
        if before.ends_with('#') {
            return false;
        }
        // Exclude currency amounts (¥1000, $2026, 1000.00, 1000元)
        if before.ends_with('¥') || before.ends_with('￥') || before.ends_with('$') || before.ends_with('€') {
            return false;
        }
        if after.starts_with('.') || after.starts_with("元") || after.starts_with("RMB") || after.starts_with("USD") || after.starts_with('%') {
            return false;
        }
        // Exclude date/time fragments like 2026-12-28 or 12:30:00
        if before.ends_with('-') && after.starts_with('-') {
            return false;
        }
        if before.ends_with('/') && after.starts_with('/') {
            return false;
        }
        // Exclude part of longer numeric/phone/order strings separated by '-' (e.g. 400-8888-9999)
        if let Some(prev_ch) = before.chars().next_back() {
            if prev_ch.is_ascii_digit() {
                return false;
            }
        }
        if let Some(next_ch) = after.chars().next() {
            if next_ch.is_ascii_digit() {
                return false;
            }
        }
        // Exclude minutes/seconds wording right after a short number ("5分钟" / "10 minutes")
        if len <= 4 && (after.trim_start().starts_with("分钟") || after.trim_start().starts_with("秒") || after.trim_start().to_ascii_lowercase().starts_with("min")) {
            return false;
        }

        true
    }

    fn score_candidate(&self, token: &str, pos: usize, kw_start: usize, kw_end: usize) -> i32 {
        let mut score: i32 = 100;
        let is_pure_digits = token.bytes().all(|b| b.is_ascii_digit());
        if is_pure_digits {
            score += 30;
        }
        // 6-digit OTPs are by far the most common standard
        match token.len() {
            6 => score += 25,
            4 | 5 | 8 => score += 10,
            _ => {}
        }
        // Prefer tokens appearing shortly AFTER the keyword
        if pos >= kw_end {
            let dist = pos - kw_end;
            score += 20;
            score -= (dist as i32).min(80) / 2;
        } else {
            let dist = kw_start.saturating_sub(pos);
            score -= (dist as i32).min(80);
        }
        score
    }
}

fn floor_char_boundary_back(s: &str, byte_idx: usize, chars_back: usize) -> usize {
    let mut idx = byte_idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    for _ in 0..chars_back {
        if idx == 0 {
            break;
        }
        idx -= 1;
        while idx > 0 && !s.is_char_boundary(idx) {
            idx -= 1;
        }
    }
    idx
}

fn ceil_char_boundary_fwd(s: &str, byte_idx: usize, chars_fwd: usize) -> usize {
    let mut idx = byte_idx.min(s.len());
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    for _ in 0..chars_fwd {
        if idx >= s.len() {
            break;
        }
        idx += 1;
        while idx < s.len() && !s.is_char_boundary(idx) {
            idx += 1;
        }
    }
    idx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_chinese_and_english_otps_accurately() {
        let ext = OtpExtractor::load_default();

        assert_eq!(
            ext.extract(
                "noreply@github.com",
                "[GitHub] Please verify your device",
                "Verification code: 849201\nIf you did not request this, ignore it."
            )
            .as_deref(),
            Some("849201")
        );

        assert_eq!(
            ext.extract(
                "service@qq.com",
                "登录安全验证码",
                "尊敬的用户，您本次的邮箱验证码为：593827，10分钟内有效，请勿泄露。2026年12月28日"
            )
            .as_deref(),
            Some("593827")
        );

        assert_eq!(
            ext.extract(
                "noreply@steampowered.com",
                "Your Steam account: Access from new computer",
                "Here is the Steam Guard code you need to login: K7P9X"
            )
            .as_deref(),
            Some("K7P9X")
        );
    }

    #[test]
    fn rejects_false_positives_like_years_colors_amounts() {
        let ext = OtpExtractor::load_default();

        // No keyword at all -> None
        assert_eq!(
            ext.extract("news@shop.com", "双十二大促", "全场满 ¥1999 减 300，颜色 #123456"),
            None
        );

        // Keyword present, but only year & color & price near it -> None
        assert_eq!(
            ext.extract(
                "info@demo.com",
                "验证码说明文档",
                "本系统于 2026 年升级，费用 ¥1280，主题色 #456789，有效期 15分钟。"
            ),
            None
        );
    }
}
