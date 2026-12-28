use std::collections::BTreeMap;
use std::path::PathBuf;
use std::ptr;
use std::sync::Mutex;

use windows_sys::Win32::Foundation::{GetLastError, LocalFree, ERROR_NOT_FOUND};
use windows_sys::Win32::Security::Credentials::{
    CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
    CRED_TYPE_GENERIC,
};
use windows_sys::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

use crate::{CredentialStore, PlatformError, Result};

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Standard install mode credential storage backed by Windows Credential Manager.
pub struct WindowsCredManStore {
    prefix: String,
}

impl WindowsCredManStore {
    pub fn new(prefix: impl Into<String>) -> Self {
        Self {
            prefix: prefix.into(),
        }
    }

    fn target_name(&self, key: &str) -> String {
        format!("{}:{}", self.prefix, key)
    }
}

impl CredentialStore for WindowsCredManStore {
    fn set_secret(&self, key: &str, secret: &str) -> Result<()> {
        let mut target = to_wide_null(&self.target_name(key));
        let mut user = to_wide_null(key);
        let mut blob_bytes = secret.as_bytes().to_vec();

        let cred = CREDENTIALW {
            Flags: 0,
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            Comment: ptr::null_mut(),
            LastWritten: unsafe { std::mem::zeroed() },
            CredentialBlobSize: blob_bytes.len() as u32,
            CredentialBlob: if blob_bytes.is_empty() {
                ptr::null_mut()
            } else {
                blob_bytes.as_mut_ptr()
            },
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            AttributeCount: 0,
            Attributes: ptr::null_mut(),
            TargetAlias: ptr::null_mut(),
            UserName: user.as_mut_ptr(),
        };

        let ok = unsafe { CredWriteW(&cred, 0) };
        if ok == 0 {
            return Err(PlatformError::WinApi {
                op: "CredWriteW",
                code: unsafe { GetLastError() },
            });
        }
        Ok(())
    }

    fn get_secret(&self, key: &str) -> Result<Option<String>> {
        let target = to_wide_null(&self.target_name(key));
        let mut cred_ptr: *mut CREDENTIALW = ptr::null_mut();
        let ok = unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred_ptr) };
        if ok == 0 {
            let code = unsafe { GetLastError() };
            if code == ERROR_NOT_FOUND {
                return Ok(None);
            }
            return Err(PlatformError::WinApi {
                op: "CredReadW",
                code,
            });
        }

        let result = unsafe {
            let cred = &*cred_ptr;
            if cred.CredentialBlob.is_null() || cred.CredentialBlobSize == 0 {
                Ok(Some(String::new()))
            } else {
                let slice =
                    std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize);
                String::from_utf8(slice.to_vec())
                    .map(Some)
                    .map_err(|e| PlatformError::Other(format!("invalid UTF-8 secret: {e}")))
            }
        };
        unsafe { CredFree(cred_ptr as *const _) };
        result
    }

    fn delete_secret(&self, key: &str) -> Result<()> {
        let target = to_wide_null(&self.target_name(key));
        let ok = unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) };
        if ok == 0 {
            let code = unsafe { GetLastError() };
            if code == ERROR_NOT_FOUND {
                return Ok(());
            }
            return Err(PlatformError::WinApi {
                op: "CredDeleteW",
                code,
            });
        }
        Ok(())
    }
}

/// Portable mode credential storage encrypted with Windows DPAPI (current user scope).
pub struct DpapiCredentialStore {
    path: PathBuf,
    lock: Mutex<()>,
}

impl DpapiCredentialStore {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            lock: Mutex::new(()),
        }
    }

    fn load_map(&self) -> Result<BTreeMap<String, String>> {
        if !self.path.exists() {
            return Ok(BTreeMap::new());
        }
        let encrypted = std::fs::read(&self.path)?;
        if encrypted.is_empty() {
            return Ok(BTreeMap::new());
        }
        let plain = dpapi_unprotect(&encrypted)?;
        serde_json::from_slice(&plain)
            .map_err(|e| PlatformError::Other(format!("corrupt dpapi vault: {e}")))
    }

    fn save_map(&self, map: &BTreeMap<String, String>) -> Result<()> {
        let plain = serde_json::to_vec(map)
            .map_err(|e| PlatformError::Other(format!("serialize vault: {e}")))?;
        let encrypted = dpapi_protect(&plain)?;
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = self.path.with_extension("dpapi.tmp");
        std::fs::write(&tmp, &encrypted)?;
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }
}

impl CredentialStore for DpapiCredentialStore {
    fn set_secret(&self, key: &str, secret: &str) -> Result<()> {
        let _guard = self.lock.lock().unwrap();
        let mut map = self.load_map().unwrap_or_default();
        map.insert(key.to_string(), secret.to_string());
        self.save_map(&map)
    }

    fn get_secret(&self, key: &str) -> Result<Option<String>> {
        let _guard = self.lock.lock().unwrap();
        let map = self.load_map()?;
        Ok(map.get(key).cloned())
    }

    fn delete_secret(&self, key: &str) -> Result<()> {
        let _guard = self.lock.lock().unwrap();
        let mut map = self.load_map().unwrap_or_default();
        map.remove(key);
        self.save_map(&map)
    }
}

pub fn dpapi_protect(data: &[u8]) -> Result<Vec<u8>> {
    let mut input = data.to_vec();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_mut_ptr(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };

    let ok = unsafe {
        CryptProtectData(
            &in_blob,
            ptr::null(),
            ptr::null(),
            ptr::null_mut(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 {
        return Err(PlatformError::WinApi {
            op: "CryptProtectData",
            code: unsafe { GetLastError() },
        });
    }
    let result = unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize).to_vec() };
    unsafe { LocalFree(out_blob.pbData as *mut _) };
    Ok(result)
}

pub fn dpapi_unprotect(encrypted: &[u8]) -> Result<Vec<u8>> {
    let mut input = encrypted.to_vec();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_mut_ptr(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };

    let ok = unsafe {
        CryptUnprotectData(
            &in_blob,
            ptr::null_mut(),
            ptr::null(),
            ptr::null_mut(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 {
        return Err(PlatformError::WinApi {
            op: "CryptUnprotectData",
            code: unsafe { GetLastError() },
        });
    }
    let result = unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize).to_vec() };
    unsafe { LocalFree(out_blob.pbData as *mut _) };
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpapi_roundtrip_works() {
        let dir = std::env::temp_dir().join(format!("seeyoumail_dpapi_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let store = DpapiCredentialStore::new(dir.join("secrets.dpapi"));
        store.set_secret("acc1", "super-secret-token").expect("set");
        assert_eq!(
            store.get_secret("acc1").expect("get").as_deref(),
            Some("super-secret-token")
        );
        store.delete_secret("acc1").expect("delete");
        assert_eq!(store.get_secret("acc1").expect("get2"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
