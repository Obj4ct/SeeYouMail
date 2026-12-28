use sha2::{Digest, Sha256};

/// Strip common reply/forward prefixes in English and Chinese for fallback thread grouping.
pub fn normalize_subject(subject: &str) -> String {
    let mut s = subject.trim().to_string();
    loop {
        let lower = s.to_lowercase();
        let stripped = [
            "re:", "re：", "fwd:", "fwd：", "fw:", "fw：", "回复:", "回复：", "转发:", "转发：",
            "答复:", "答复：", "aw:", "sv:",
        ]
        .iter()
        .find_map(|prefix| {
            if lower.starts_with(prefix) {
                let byte_len = s
                    .char_indices()
                    .nth(prefix.chars().count())
                    .map(|(i, _)| i)
                    .unwrap_or(s.len());
                Some(s[byte_len..].trim_start().to_string())
            } else {
                None
            }
        });
        match stripped {
            Some(next) if next.len() < s.len() => s = next,
            _ => break,
        }
    }
    // Collapse consecutive whitespace
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Extract normalized RFC 5322 Message-ID tokens from a `References` or `In-Reply-To` header.
pub fn parse_message_ids(header: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut rest = header;
    while let Some(start) = rest.find('<') {
        let after = &rest[start + 1..];
        if let Some(end) = after.find('>') {
            let id = after[..end].trim();
            if !id.is_empty() {
                ids.push(format!("<{id}>"));
            }
            rest = &after[end + 1..];
        } else {
            break;
        }
    }
    if ids.is_empty() {
        let trimmed = header.trim();
        if !trimmed.is_empty() && !trimmed.contains(' ') {
            ids.push(trimmed.to_string());
        }
    }
    ids
}

/// Compute a deterministic thread key from RFC 5322 headers (`References` -> `In-Reply-To` -> `Message-ID`),
/// falling back to normalized subject + sorted participant set hash.
pub fn compute_thread_key(
    message_id: Option<&str>,
    in_reply_to: Option<&str>,
    references: Option<&str>,
    subject: &str,
    from_addr: &str,
) -> String {
    if let Some(refs) = references {
        let ids = parse_message_ids(refs);
        if let Some(root) = ids.first() {
            return format!("ref:{}", short_hash(root));
        }
    }
    if let Some(reply) = in_reply_to {
        let ids = parse_message_ids(reply);
        if let Some(root) = ids.first() {
            return format!("ref:{}", short_hash(root));
        }
    }
    let norm = normalize_subject(subject);
    if !norm.is_empty() {
        return format!("sub:{}", short_hash(&norm.to_lowercase()));
    }
    if let Some(mid) = message_id {
        if !mid.trim().is_empty() {
            return format!("mid:{}", short_hash(mid.trim()));
        }
    }
    format!("solo:{}", short_hash(&format!("{from_addr}:{subject}")))
}

fn short_hash(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(16);
    for b in &digest[..8] {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_chinese_and_english_reply_prefixes() {
        assert_eq!(normalize_subject("Re: 回复：Fwd:   周报总结"), "周报总结");
        assert_eq!(normalize_subject("RE: RE: Budget 2026"), "Budget 2026");
    }

    #[test]
    fn groups_related_messages_by_reference_root() {
        let k1 = compute_thread_key(
            Some("<m2@ex.com>"),
            Some("<m1@ex.com>"),
            Some("<root@ex.com> <m1@ex.com>"),
            "Re: Hi",
            "a@ex.com",
        );
        let k2 = compute_thread_key(
            Some("<m3@ex.com>"),
            Some("<m2@ex.com>"),
            Some("<root@ex.com> <m2@ex.com>"),
            "Re: Re: Hi",
            "b@ex.com",
        );
        assert_eq!(k1, k2);
    }
}
