use std::collections::HashSet;

use regex::Regex;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SanitizedHtml {
    pub html: String,
    pub blocked_images: usize,
    pub blocked_trackers: usize,
    pub has_remote_imgs: bool,
}

/// Known tracking pixel / analytics domains and path markers.
const TRACKER_MARKERS: &[&str] = &[
    "open.php",
    "/track/",
    "/tracker/",
    "/pixel",
    "1x1",
    "spy.gif",
    "beacon",
    "mailtrack",
    "sendgrid.net/wf/open",
    "mandrillapp.com/track",
    "list-manage.com/track",
    "mailchimp.com/track",
    "hubspot.com/e2t",
    "postmarkapp.com/open",
    "sparkpostmail.com/q/",
    "doubleclick.net",
    "google-analytics.com",
    "t.co/i/",
];

/// Sanitize untrusted email HTML using `ammonia`, strip dangerous scripts/frames/handlers,
/// and optionally block external images & tracking pixels by rewriting `src` -> `data-blocked-src`.
pub fn sanitize_email_html(raw_html: &str, trust_remote_images: bool) -> SanitizedHtml {
    let mut builder = ammonia::Builder::default();

    // Allow common safe email layout tags and attributes
    let mut tags = HashSet::new();
    for t in [
        "a", "abbr", "b", "blockquote", "br", "caption", "center", "code", "col", "colgroup",
        "dd", "del", "div", "dl", "dt", "em", "font", "h1", "h2", "h3", "h4", "h5", "h6", "hr",
        "i", "img", "ins", "li", "mark", "ol", "p", "pre", "q", "s", "small", "span", "strong",
        "sub", "sup", "table", "tbody", "td", "tfoot", "th", "thead", "tr", "u", "ul",
    ] {
        tags.insert(t);
    }
    builder.tags(tags);

    let mut generic_attrs = HashSet::new();
    for a in ["class", "style", "dir", "lang", "title", "align", "valign"] {
        generic_attrs.insert(a);
    }
    builder.generic_attributes(generic_attrs);

    builder.add_tag_attributes("a", &["href", "name", "target"]);
    builder.add_tag_attributes("img", &["src", "alt", "width", "height", "border", "data-blocked-src"]);
    builder.add_tag_attributes("font", &["color", "face", "size"]);
    builder.add_tag_attributes("table", &["width", "height", "cellpadding", "cellspacing", "border", "bgcolor"]);
    builder.add_tag_attributes("td", &["colspan", "rowspan", "width", "height", "bgcolor", "nowrap"]);
    builder.add_tag_attributes("th", &["colspan", "rowspan", "width", "height", "bgcolor", "nowrap"]);
    builder.add_tag_attributes("tr", &["bgcolor"]);

    // Restrict URL schemes strictly (allow cid: and data: for inline images)
    let mut schemes = HashSet::new();
    for s in ["http", "https", "mailto", "tel", "cid", "data"] {
        schemes.insert(s);
    }
    builder.url_schemes(schemes);
    builder.link_rel(Some("noopener noreferrer nofollow"));

    // Clean XSS vectors first
    let cleaned = builder.clean(raw_html).to_string();

    // Rewrite external <img> sources and neutralize CSS url(http...)
    let mut blocked_images = 0usize;
    let mut blocked_trackers = 0usize;

    let img_re = Regex::new(r#"(?is)<img\b([^>]*?)>"#).expect("valid img regex");
    let src_re = Regex::new(r#"(?is)\bsrc\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#)
        .expect("valid src regex");
    let width_re = Regex::new(r#"(?is)\bwidth\s*=\s*["']?(\d+)"#).expect("valid width regex");
    let height_re = Regex::new(r#"(?is)\bheight\s*=\s*["']?(\d+)"#).expect("valid height regex");
    let css_url_re = Regex::new(r#"(?is)url\(\s*['"]?(https?://[^'")\s]+)['"]?\s*\)"#)
        .expect("valid css url regex");

    let rewritten = img_re
        .replace_all(&cleaned, |caps: &regex::Captures| {
            let attrs = caps.get(1).map(|m| m.as_str()).unwrap_or("");
            let Some(src_caps) = src_re.captures(attrs) else {
                return caps[0].to_string();
            };
            let src = src_caps
                .get(1)
                .or_else(|| src_caps.get(2))
                .or_else(|| src_caps.get(3))
                .map(|m| m.as_str())
                .unwrap_or("");

            let src_lower = src.to_ascii_lowercase();
            let is_remote = src_lower.starts_with("http://") || src_lower.starts_with("https://");
            if !is_remote {
                return caps[0].to_string();
            }

            let w = width_re
                .captures(attrs)
                .and_then(|c| c.get(1))
                .and_then(|m| m.as_str().parse::<u32>().ok());
            let h = height_re
                .captures(attrs)
                .and_then(|c| c.get(1))
                .and_then(|m| m.as_str().parse::<u32>().ok());
            let is_tiny = matches!(w, Some(0..=2)) || matches!(h, Some(0..=2));
            let is_tracker_url = TRACKER_MARKERS.iter().any(|m| src_lower.contains(m));
            let is_tracker = is_tiny || is_tracker_url;

            if is_tracker {
                blocked_trackers += 1;
                let replaced = src_re.replace(attrs, |_: &regex::Captures| {
                    format!(r#"data-blocked-tracker="{src}""#)
                });
                return format!(r#"<img{replaced}>"#);
            }

            if !trust_remote_images {
                blocked_images += 1;
                let replaced = src_re.replace(attrs, |_: &regex::Captures| {
                    format!(r#"data-blocked-src="{src}""#)
                });
                format!(r#"<img{replaced}>"#)
            } else {
                caps[0].to_string()
            }
        })
        .to_string();

    let final_html = if !trust_remote_images {
        css_url_re
            .replace_all(&rewritten, |_caps: &regex::Captures| {
                blocked_images += 1;
                "none".to_string()
            })
            .to_string()
    } else {
        rewritten
    };

    SanitizedHtml {
        html: final_html,
        blocked_images,
        blocked_trackers,
        has_remote_imgs: blocked_images > 0 || blocked_trackers > 0,
    }
}

/// Convert plain text into safe, lightly formatted HTML when an email lacks an HTML part.
pub fn plain_text_to_html(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len() + 64);
    for ch in text.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\n' => escaped.push_str("<br/>"),
            _ => escaped.push(ch),
        }
    }
    format!(r#"<div style="font-family:system-ui,'Microsoft YaHei UI',sans-serif;line-height:1.6;white-space:pre-wrap;">{escaped}</div>"#)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_scripts_and_blocks_remote_images_and_trackers() {
        let raw = r#"
            <div>Hello <script>alert(1)</script>
            <img src="https://example.com/photo.png" width="400" height="300">
            <img src="https://tracker.sendgrid.net/wf/open?id=123" width="1" height="1">
            <img src="cid:inline1">
            <a href="javascript:alert(2)">Bad</a></div>
        "#;
        let out = sanitize_email_html(raw, false);
        assert!(!out.html.contains("<script"));
        assert!(!out.html.contains("javascript:"));
        assert!(out.html.contains(r#"data-blocked-src="https://example.com/photo.png""#));
        assert!(out.html.contains("data-blocked-tracker="));
        assert!(out.html.contains(r#"src="cid:inline1""#));
        assert_eq!(out.blocked_images, 1);
        assert_eq!(out.blocked_trackers, 1);
        assert!(out.has_remote_imgs);
    }
}
