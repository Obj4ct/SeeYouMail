use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use seeyoumail_proto::ExportEmlResult;
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

use crate::blobs::BlobStore;
use crate::{CoreError, Result};

/// Build a safe filesystem filename in the canonical format:
/// `YYYYMMDD_HHMMSS_<sanitized_subject>.eml`
pub fn build_eml_filename(sent_at: i64, subject: &str, suffix: Option<&str>) -> String {
    let dt = DateTime::<Utc>::from_timestamp(sent_at, 0).unwrap_or_else(Utc::now);
    let ts = dt.format("%Y%m%d_%H%M%S");
    let clean_subject: String = subject
        .chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\r' | '\n' | '\t' => '_',
            _ => c,
        })
        .take(48)
        .collect();
    let trimmed = clean_subject.trim().trim_matches('.').to_string();
    let title = if trimmed.is_empty() {
        "message"
    } else {
        &trimmed
    };
    match suffix {
        Some(s) => format!("{ts}_{title}_{s}.eml"),
        None => format!("{ts}_{title}.eml"),
    }
}

/// Export one or more local messages as `.eml` files or a single `.zip` archive.
pub fn export_messages_eml(
    conn: &Connection,
    blobs: &BlobStore,
    message_ids: &[String],
    target_dir: &Path,
    as_zip: bool,
    zip_path: Option<&Path>,
) -> Result<ExportEmlResult> {
    if message_ids.is_empty() {
        return Err(CoreError::InvalidArg("未选择需要导出的邮件".into()));
    }
    fs::create_dir_all(target_dir)?;

    let mut exported_count = 0usize;
    let mut output_paths = Vec::new();
    let mut errors = Vec::new();

    if as_zip {
        let final_zip = zip_path
            .map(Path::to_path_buf)
            .unwrap_or_else(|| target_dir.join(format!("seeyoumail_export_{}.zip", crate::db::now_unix())));
        let file = fs::File::create(&final_zip)?;
        let mut zip = ZipWriter::new(file);
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

        for (idx, msg_id) in message_ids.iter().enumerate() {
            match load_or_synthesize_eml(conn, blobs, msg_id) {
                Ok((sent_at, subject, bytes)) => {
                    let suffix_str = (idx + 1).to_string();
                    let name = build_eml_filename(
                        sent_at,
                        &subject,
                        if message_ids.len() > 1 {
                            Some(suffix_str.as_str())
                        } else {
                            None
                        },
                    );
                    if let Err(e) = zip
                        .start_file(&name, opts)
                        .map_err(|err| std::io::Error::other(err.to_string()))
                        .and_then(|_| zip.write_all(&bytes))
                    {
                        errors.push(format!("{msg_id}: 写入 ZIP 失败: {e}"));
                    } else {
                        exported_count += 1;
                    }
                }
                Err(e) => errors.push(format!("{msg_id}: {e}")),
            }
        }
        zip.finish().map_err(|e| CoreError::Io(std::io::Error::other(e.to_string())))?;
        output_paths.push(final_zip.to_string_lossy().to_string());
    } else {
        for (idx, msg_id) in message_ids.iter().enumerate() {
            match load_or_synthesize_eml(conn, blobs, msg_id) {
                Ok((sent_at, subject, bytes)) => {
                    let mut out_path = target_dir.join(build_eml_filename(sent_at, &subject, None));
                    if out_path.exists() {
                        out_path = target_dir.join(build_eml_filename(
                            sent_at,
                            &subject,
                            Some(&(idx + 1).to_string()),
                        ));
                    }
                    fs::write(&out_path, bytes)?;
                    output_paths.push(out_path.to_string_lossy().to_string());
                    exported_count += 1;
                }
                Err(e) => errors.push(format!("{msg_id}: {e}")),
            }
        }
    }

    Ok(ExportEmlResult {
        exported_count,
        output_paths,
        errors,
    })
}

fn load_or_synthesize_eml(
    conn: &Connection,
    blobs: &BlobStore,
    message_id: &str,
) -> Result<(i64, String, Vec<u8>)> {
    let row: Option<(i64, String, String, String, Option<String>, Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT m.sent_at, m.subject, m.from_name, m.from_addr, m.message_id_hdr,
                    b.raw_eml_blob, b.text_plain
             FROM messages m
             LEFT JOIN message_bodies b ON b.message_id = m.id
             WHERE m.id = ?1",
            params![message_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
        )
        .optional()?;

    let Some((sent_at, subject, from_name, from_addr, msg_id_hdr, raw_blob, text_plain)) = row else {
        return Err(CoreError::NotFound("邮件不存在".into()));
    };

    if let Some(blob_rel) = raw_blob {
        let p: PathBuf = blobs.resolve(&blob_rel);
        if p.exists() {
            return Ok((sent_at, subject, fs::read(p)?));
        }
    }

    // Fallback RFC 5322 synthesis from local DB fields if raw .eml wasn't cached
    let date = DateTime::<Utc>::from_timestamp(sent_at, 0)
        .unwrap_or_else(Utc::now)
        .to_rfc2822();
    let mid = msg_id_hdr.unwrap_or_else(|| format!("<{message_id}@seeyoumail.local>"));
    let from = if from_name.is_empty() {
        from_addr
    } else {
        format!("{from_name} <{from_addr}>")
    };
    let body = text_plain.unwrap_or_default();
    let eml = format!(
        "From: {from}\r\nSubject: {subject}\r\nDate: {date}\r\nMessage-ID: {mid}\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{body}\r\n"
    );
    Ok((sent_at, subject, eml.into_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_eml_filename_properly() {
        let name = build_eml_filename(1700000000, "报销单: Q4/2026*?", None);
        assert!(name.ends_with(".eml"));
        assert!(!name.contains(':'));
        assert!(!name.contains('/'));
        assert!(!name.contains('*'));
        assert!(!name.contains('?'));
    }
}
