use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use sha2::{Digest, Sha256};

use crate::Result;

/// Inline HTML bodies larger than 64 KiB are offloaded to content-addressed blob files.
pub const LARGE_BODY_THRESHOLD: usize = 64 * 1024;
pub const BLOB_POINTER_PREFIX: &str = "@blob:";

/// Content-addressed local blob storage sharded by first two hex chars of SHA-256:
/// `<DataDir>/blobs/<aa>/<sha256>.<ext>`
#[derive(Debug, Clone)]
pub struct BlobStore {
    root: PathBuf,
}

impl BlobStore {
    pub fn new(root: PathBuf) -> Result<Self> {
        fs::create_dir_all(&root)?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Persist bytes under `<root>/<sha[0..2]>/<sha>.<ext>` and return the relative path.
    pub fn put_bytes(&self, bytes: &[u8], ext: &str) -> Result<String> {
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        let hex = hex_encode(&hasher.finalize());
        let shard = &hex[..2];
        let clean_ext = ext.trim_start_matches('.');
        let rel = if clean_ext.is_empty() {
            format!("{shard}/{hex}.bin")
        } else {
            format!("{shard}/{hex}.{clean_ext}")
        };
        let full = self.root.join(&rel);
        if full.exists() {
            return Ok(rel);
        }
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = full.with_extension("tmp");
        {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(bytes)?;
            f.flush()?;
        }
        if !full.exists() {
            fs::rename(&tmp, &full)?;
        } else {
            let _ = fs::remove_file(&tmp);
        }
        Ok(rel)
    }

    pub fn resolve(&self, rel: &str) -> PathBuf {
        let trimmed = rel.strip_prefix(BLOB_POINTER_PREFIX).unwrap_or(rel);
        let p = Path::new(trimmed);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            self.root.join(p)
        }
    }

    pub fn read_bytes(&self, rel: &str) -> Result<Vec<u8>> {
        let full = self.resolve(rel);
        Ok(fs::read(full)?)
    }

    pub fn read_string(&self, rel: &str) -> Result<String> {
        let bytes = self.read_bytes(rel)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Store HTML inline if `<= 64 KiB`, otherwise store as blob and return `@blob:<rel>`.
    pub fn store_html_or_inline(&self, html: &str) -> Result<String> {
        if html.len() <= LARGE_BODY_THRESHOLD {
            Ok(html.to_string())
        } else {
            let rel = self.put_bytes(html.as_bytes(), "html")?;
            Ok(format!("{BLOB_POINTER_PREFIX}{rel}"))
        }
    }

    /// Materialize HTML whether stored inline or via `@blob:<rel>` pointer.
    pub fn load_html_or_inline(&self, stored: &str) -> Result<String> {
        if let Some(rel) = stored.strip_prefix(BLOB_POINTER_PREFIX) {
            self.read_string(rel)
        } else {
            Ok(stored.to_string())
        }
    }

    /// Evict oldest `.eml` cache files when total `.eml` cache exceeds `max_bytes` (LRU by mtime).
    pub fn prune_eml_cache(&self, max_bytes: u64) -> Result<usize> {
        let mut entries: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
        let mut total_size: u64 = 0;

        if let Ok(shards) = fs::read_dir(&self.root) {
            for shard in shards.flatten() {
                if !shard.path().is_dir() {
                    continue;
                }
                if let Ok(files) = fs::read_dir(shard.path()) {
                    for file in files.flatten() {
                        let path = file.path();
                        if path.extension().and_then(|e| e.to_str()) != Some("eml") {
                            continue;
                        }
                        if let Ok(meta) = file.metadata() {
                            let len = meta.len();
                            let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                            total_size = total_size.saturating_add(len);
                            entries.push((path, len, mtime));
                        }
                    }
                }
            }
        }

        if total_size <= max_bytes {
            return Ok(0);
        }

        entries.sort_by_key(|(_, _, mtime)| *mtime);
        let mut removed = 0usize;
        for (path, len, _) in entries {
            if total_size <= max_bytes {
                break;
            }
            if fs::remove_file(&path).is_ok() {
                total_size = total_size.saturating_sub(len);
                removed += 1;
            }
        }
        Ok(removed)
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blob_store_put_and_inline_threshold() {
        let dir = std::env::temp_dir().join(format!("seeyoumail_blob_{}", uuid::Uuid::new_v4()));
        let store = BlobStore::new(dir.clone()).expect("init");
        let small = store.store_html_or_inline("<p>hello</p>").expect("small");
        assert_eq!(small, "<p>hello</p>");

        let large_html = "<p>".to_string() + &"a".repeat(70_000) + "</p>";
        let ptr = store.store_html_or_inline(&large_html).expect("large");
        assert!(ptr.starts_with(BLOB_POINTER_PREFIX));
        let loaded = store.load_html_or_inline(&ptr).expect("load");
        assert_eq!(loaded, large_html);

        let _ = fs::remove_dir_all(&dir);
    }
}
