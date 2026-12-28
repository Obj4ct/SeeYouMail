use std::path::Path;
use std::ptr;

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, ERROR_ALREADY_EXISTS, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::System::ProcessStatus::{
    K32EmptyWorkingSet, K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_DWORD, REG_SZ,
};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, OpenProcessToken, ReleaseMutex,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::{MemoryStats, MemoryTrimmer, PlatformError, Result, SystemProxyReader};

const CF_UNICODETEXT: u32 = 13;

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub struct WindowsMemoryTrimmer;

impl MemoryTrimmer for WindowsMemoryTrimmer {
    fn trim_working_set(&self) -> Result<()> {
        let handle = unsafe { GetCurrentProcess() };
        let ok = unsafe { K32EmptyWorkingSet(handle) };
        if ok == 0 {
            return Err(PlatformError::WinApi {
                op: "K32EmptyWorkingSet",
                code: unsafe { GetLastError() },
            });
        }
        Ok(())
    }

    fn memory_stats(&self) -> Result<MemoryStats> {
        let handle = unsafe { GetCurrentProcess() };
        let mut counters: PROCESS_MEMORY_COUNTERS_EX = unsafe { std::mem::zeroed() };
        counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        let ok = unsafe {
            K32GetProcessMemoryInfo(
                handle,
                &mut counters as *mut PROCESS_MEMORY_COUNTERS_EX as *mut _,
                counters.cb,
            )
        };
        if ok == 0 {
            return Err(PlatformError::WinApi {
                op: "K32GetProcessMemoryInfo",
                code: unsafe { GetLastError() },
            });
        }
        Ok(MemoryStats {
            working_set_bytes: counters.WorkingSetSize as u64,
            private_bytes: counters.PrivateUsage as u64,
        })
    }
}

pub struct WindowsSystemProxyReader;

impl SystemProxyReader for WindowsSystemProxyReader {
    fn read_system_proxy(&self) -> Option<String> {
        let subkey = to_wide_null(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings");
        let mut hkey: HKEY = ptr::null_mut();
        let status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
        if status != 0 {
            return None;
        }

        let enabled = reg_query_dword(hkey, "ProxyEnable").unwrap_or(0);
        let server = if enabled != 0 {
            reg_query_string(hkey, "ProxyServer")
        } else {
            None
        };
        unsafe { RegCloseKey(hkey) };

        let raw = server?.trim().to_string();
        if raw.is_empty() {
            return None;
        }
        normalize_windows_proxy_string(&raw)
    }
}

fn normalize_windows_proxy_string(raw: &str) -> Option<String> {
    // Windows ProxyServer can be:
    // - "127.0.0.1:7890"
    // - "http=127.0.0.1:7890;https=127.0.0.1:7890;socks=127.0.0.1:7891"
    // - "socks=127.0.0.1:1080"
    if raw.contains('=') {
        let mut socks_val = None;
        let mut https_val = None;
        let mut http_val = None;
        for part in raw.split(';') {
            let mut kv = part.splitn(2, '=');
            let k = kv.next()?.trim().to_ascii_lowercase();
            let v = kv.next()?.trim();
            if v.is_empty() {
                continue;
            }
            match k.as_str() {
                "socks" | "socks5" => socks_val = Some(format!("socks5://{v}")),
                "https" => https_val = Some(format!("http://{v}")),
                "http" => http_val = Some(format!("http://{v}")),
                _ => {}
            }
        }
        socks_val.or(https_val).or(http_val)
    } else if raw.contains("://") {
        Some(raw.to_string())
    } else {
        Some(format!("http://{raw}"))
    }
}

fn reg_query_dword(hkey: HKEY, name: &str) -> Option<u32> {
    let wname = to_wide_null(name);
    let mut val: u32 = 0;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;
    let mut kind: u32 = 0;
    let status = unsafe {
        RegQueryValueExW(
            hkey,
            wname.as_ptr(),
            ptr::null_mut(),
            &mut kind,
            &mut val as *mut u32 as *mut u8,
            &mut size,
        )
    };
    if status == 0 && kind == REG_DWORD {
        Some(val)
    } else {
        None
    }
}

fn reg_query_string(hkey: HKEY, name: &str) -> Option<String> {
    let wname = to_wide_null(name);
    let mut size: u32 = 0;
    let mut kind: u32 = 0;
    let status = unsafe {
        RegQueryValueExW(
            hkey,
            wname.as_ptr(),
            ptr::null_mut(),
            &mut kind,
            ptr::null_mut(),
            &mut size,
        )
    };
    if status != 0 || size == 0 {
        return None;
    }
    let mut buf = vec![0u16; (size as usize + 1) / 2];
    let status = unsafe {
        RegQueryValueExW(
            hkey,
            wname.as_ptr(),
            ptr::null_mut(),
            &mut kind,
            buf.as_mut_ptr() as *mut u8,
            &mut size,
        )
    };
    if status != 0 {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

pub fn current_user_sid() -> Result<String> {
    let mut token: HANDLE = ptr::null_mut();
    let ok = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    if ok == 0 {
        return Err(PlatformError::WinApi {
            op: "OpenProcessToken",
            code: unsafe { GetLastError() },
        });
    }

    let mut needed: u32 = 0;
    unsafe {
        GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut needed);
    }
    if needed == 0 {
        unsafe { CloseHandle(token) };
        return Err(PlatformError::Other("empty TokenUser size".into()));
    }

    let mut buf = vec![0u8; needed as usize];
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            buf.as_mut_ptr() as *mut _,
            needed,
            &mut needed,
        )
    };
    unsafe { CloseHandle(token) };
    if ok == 0 {
        return Err(PlatformError::WinApi {
            op: "GetTokenInformation",
            code: unsafe { GetLastError() },
        });
    }

    let token_user = unsafe { &*(buf.as_ptr() as *const TOKEN_USER) };
    let mut sid_str_ptr: *mut u16 = ptr::null_mut();
    let ok = unsafe { ConvertSidToStringSidW(token_user.User.Sid, &mut sid_str_ptr) };
    if ok == 0 || sid_str_ptr.is_null() {
        return Err(PlatformError::WinApi {
            op: "ConvertSidToStringSidW",
            code: unsafe { GetLastError() },
        });
    }

    let sid = unsafe {
        let mut len = 0usize;
        while *sid_str_ptr.add(len) != 0 {
            len += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(sid_str_ptr, len));
        LocalFree(sid_str_ptr as *mut _);
        s
    };
    Ok(sid)
}

pub fn set_clipboard_text(text: &str) -> Result<()> {
    let wide = to_wide_null(text);
    let byte_len = wide.len() * std::mem::size_of::<u16>();

    unsafe {
        if OpenClipboard(ptr::null_mut()) == 0 {
            return Err(PlatformError::WinApi {
                op: "OpenClipboard",
                code: GetLastError(),
            });
        }
        EmptyClipboard();
        let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
        if hmem.is_null() {
            CloseClipboard();
            return Err(PlatformError::WinApi {
                op: "GlobalAlloc",
                code: GetLastError(),
            });
        }
        let dst = GlobalLock(hmem) as *mut u16;
        if dst.is_null() {
            CloseClipboard();
            return Err(PlatformError::WinApi {
                op: "GlobalLock",
                code: GetLastError(),
            });
        }
        ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
        GlobalUnlock(hmem);
        if SetClipboardData(CF_UNICODETEXT, hmem as HANDLE).is_null() {
            CloseClipboard();
            return Err(PlatformError::WinApi {
                op: "SetClipboardData",
                code: GetLastError(),
            });
        }
        CloseClipboard();
    }
    Ok(())
}

pub fn set_autostart(enabled: bool, daemon_exe: &Path) -> Result<()> {
    let subkey = to_wide_null(r"Software\Microsoft\Windows\CurrentVersion\Run");
    let value_name = to_wide_null("SeeYouMail");
    let mut hkey: HKEY = ptr::null_mut();
    let status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_WRITE, &mut hkey) };
    if status != 0 {
        return Err(PlatformError::WinApi {
            op: "RegOpenKeyExW(Run)",
            code: status as u32,
        });
    }

    let result = if enabled {
        let cmd = format!("\"{}\" --silent", daemon_exe.display());
        let wcmd = to_wide_null(&cmd);
        let status = unsafe {
            RegSetValueExW(
                hkey,
                value_name.as_ptr(),
                0,
                REG_SZ,
                wcmd.as_ptr() as *const u8,
                (wcmd.len() * 2) as u32,
            )
        };
        if status == 0 {
            Ok(())
        } else {
            Err(PlatformError::WinApi {
                op: "RegSetValueExW",
                code: status as u32,
            })
        }
    } else {
        let _ = unsafe { RegDeleteValueW(hkey, value_name.as_ptr()) };
        Ok(())
    };

    unsafe { RegCloseKey(hkey) };
    result
}

pub fn is_autostart_enabled() -> bool {
    let subkey = to_wide_null(r"Software\Microsoft\Windows\CurrentVersion\Run");
    let mut hkey: HKEY = ptr::null_mut();
    let status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
    if status != 0 {
        return false;
    }
    let val = reg_query_string(hkey, "SeeYouMail");
    unsafe { RegCloseKey(hkey) };
    val.map(|s| !s.trim().is_empty()).unwrap_or(false)
}

pub fn shell_open(target: &str) -> Result<()> {
    let op = to_wide_null("open");
    let file = to_wide_null(target);
    let res = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            op.as_ptr(),
            file.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if res <= 32 {
        return Err(PlatformError::Other(format!(
            "ShellExecuteW failed with code {res} for {target}"
        )));
    }
    Ok(())
}

pub struct WinMutexGuard {
    handle: HANDLE,
}

unsafe impl Send for WinMutexGuard {}
unsafe impl Sync for WinMutexGuard {}

impl WinMutexGuard {
    pub fn try_acquire(name: &str) -> Result<Option<Self>> {
        let wname = to_wide_null(name);
        let handle = unsafe { CreateMutexW(ptr::null(), 1, wname.as_ptr()) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return Err(PlatformError::WinApi {
                op: "CreateMutexW",
                code: unsafe { GetLastError() },
            });
        }
        let err = unsafe { GetLastError() };
        if err == ERROR_ALREADY_EXISTS {
            unsafe { CloseHandle(handle) };
            return Ok(None);
        }
        Ok(Some(Self { handle }))
    }
}

impl Drop for WinMutexGuard {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.handle);
            CloseHandle(self.handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_string_normalization_works() {
        assert_eq!(
            normalize_windows_proxy_string("127.0.0.1:7890").as_deref(),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(
            normalize_windows_proxy_string("http=127.0.0.1:7890;socks=127.0.0.1:7891").as_deref(),
            Some("socks5://127.0.0.1:7891")
        );
    }

    #[test]
    fn memory_stats_and_sid_work() {
        let stats = WindowsMemoryTrimmer.memory_stats().expect("stats");
        assert!(stats.working_set_bytes > 0);
        let sid = current_user_sid().expect("sid");
        assert!(sid.starts_with("S-1-"));
    }
}
