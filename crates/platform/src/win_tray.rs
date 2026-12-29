use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconFromResourceEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    GetWindowLongPtrW, LoadIconW, PostMessageW, PostQuitMessage, RegisterClassExW,
    RegisterWindowMessageW, SetForegroundWindow, SetMenuDefaultItem, SetWindowLongPtrW,
    TrackPopupMenu, TranslateMessage, CW_USEDEFAULT, GWLP_USERDATA, HICON, IDI_APPLICATION,
    LR_DEFAULTCOLOR, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_RIGHTBUTTON, WM_APP, WM_COMMAND, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONDBLCLK,
    WM_LBUTTONUP, WM_POWERBROADCAST, WM_RBUTTONUP, WNDCLASSEXW, WS_OVERLAPPED,
};

use crate::{PlatformError, Result, TrayEvent};

const TRAY_ICON_PNG: &[u8] = include_bytes!("../../../assets/icons/tray-32.png");
const TRAY_ICON_UNREAD_PNG: &[u8] = include_bytes!("../../../assets/icons/tray-32-unread.png");

const WM_TRAY_CALLBACK: u32 = WM_APP + 1;
const WM_TRAY_UPDATE_TIP: u32 = WM_APP + 2;
const WM_TRAY_SHOW_BALLOON: u32 = WM_APP + 3;
const WM_TRAY_SHUTDOWN: u32 = WM_APP + 4;

const PBT_APMRESUMESUSPEND: usize = 0x0007;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;

const MENU_OPEN: usize = 1001;
const MENU_COMPOSE: usize = 1002;
const MENU_SYNC: usize = 1003;
const MENU_STATUS: usize = 1004;
const MENU_QUIT: usize = 1005;

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn copy_wide_into(dst: &mut [u16], s: &str) {
    dst.fill(0);
    for (i, ch) in s.encode_utf16().take(dst.len().saturating_sub(1)).enumerate() {
        dst[i] = ch;
    }
}

struct SharedTrayState {
    tooltip: Mutex<String>,
    balloon: Mutex<Option<(String, String)>>,
    unread_count: AtomicU32,
    taskbar_created_msg: AtomicU32,
    alive: AtomicBool,
    on_event: Arc<dyn Fn(TrayEvent) + Send + Sync>,
    hicon_normal: Mutex<isize>,
    hicon_unread: Mutex<isize>,
}

pub struct WinTrayHandle {
    hwnd: isize,
    shared: Arc<SharedTrayState>,
}

impl WinTrayHandle {
    pub fn spawn<F>(tooltip: &str, on_event: F) -> Result<Self>
    where
        F: Fn(TrayEvent) + Send + Sync + 'static,
    {
        let shared = Arc::new(SharedTrayState {
            tooltip: Mutex::new(tooltip.to_string()),
            balloon: Mutex::new(None),
            unread_count: AtomicU32::new(0),
            taskbar_created_msg: AtomicU32::new(0),
            alive: AtomicBool::new(true),
            on_event: Arc::new(on_event),
            hicon_normal: Mutex::new(0),
            hicon_unread: Mutex::new(0),
        });

        let (tx, rx) = std::sync::mpsc::sync_channel::<Result<isize>>(1);
        let shared_thread = Arc::clone(&shared);

        thread::Builder::new()
            .name("seeyoumail-tray".to_string())
            .stack_size(256 * 1024) // 256 KB stack to keep daemon memory tiny
            .spawn(move || unsafe {
                run_tray_loop(shared_thread, tx);
            })
            .map_err(PlatformError::Io)?;

        let hwnd = rx
            .recv()
            .map_err(|e| PlatformError::Other(format!("tray thread startup failed: {e}")))??;

        Ok(Self { hwnd, shared })
    }

    pub fn set_tooltip(&self, tooltip: &str) {
        if !self.shared.alive.load(Ordering::Relaxed) {
            return;
        }
        if let Ok(mut guard) = self.shared.tooltip.lock() {
            *guard = tooltip.to_string();
        }
        unsafe {
            PostMessageW(self.hwnd as HWND, WM_TRAY_UPDATE_TIP, 0, 0);
        }
    }

    pub fn set_unread_count(&self, unread: u32) {
        self.shared.unread_count.store(unread, Ordering::Relaxed);
        let tip = if unread > 0 {
            format!("SeeYouMail 思邮 · 未读 {unread} 封")
        } else {
            "SeeYouMail 思邮 · 暂无未读 · 后台守护中".to_string()
        };
        self.set_tooltip(&tip);
    }

    pub fn show_balloon(&self, title: &str, body: &str) {
        if !self.shared.alive.load(Ordering::Relaxed) {
            return;
        }
        if let Ok(mut guard) = self.shared.balloon.lock() {
            *guard = Some((title.to_string(), body.to_string()));
        }
        unsafe {
            PostMessageW(self.hwnd as HWND, WM_TRAY_SHOW_BALLOON, 0, 0);
        }
    }

    pub fn shutdown(&self) {
        if self.shared.alive.swap(false, Ordering::SeqCst) {
            unsafe {
                PostMessageW(self.hwnd as HWND, WM_TRAY_SHUTDOWN, 0, 0);
            }
        }
    }
}

impl Drop for WinTrayHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

unsafe fn create_embedded_icon(bytes: &[u8]) -> HICON {
    let icon = CreateIconFromResourceEx(
        bytes.as_ptr(),
        bytes.len() as u32,
        1,
        0x0003_0000,
        32,
        32,
        LR_DEFAULTCOLOR,
    );
    if !icon.is_null() {
        icon
    } else {
        LoadIconW(ptr::null_mut(), IDI_APPLICATION)
    }
}

fn active_hicon(shared: &SharedTrayState) -> HICON {
    let has_unread = shared.unread_count.load(Ordering::Relaxed) > 0;
    let guard = if has_unread {
        shared.hicon_unread.lock()
    } else {
        shared.hicon_normal.lock()
    };
    guard.map(|g| *g as HICON).unwrap_or(ptr::null_mut())
}

unsafe fn add_tray_icon(hwnd: HWND, hicon: HICON, tooltip: &str) -> bool {
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY_CALLBACK;
    nid.hIcon = hicon;
    copy_wide_into(&mut nid.szTip, tooltip);
    Shell_NotifyIconW(NIM_ADD, &nid) != 0
}

unsafe fn update_tray_icon_and_tooltip(hwnd: HWND, hicon: HICON, tooltip: &str) {
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid.uFlags = NIF_ICON | NIF_TIP;
    nid.hIcon = hicon;
    copy_wide_into(&mut nid.szTip, tooltip);
    Shell_NotifyIconW(NIM_MODIFY, &nid);
}

unsafe fn show_tray_balloon(hwnd: HWND, title: &str, body: &str) {
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_INFO;
    copy_wide_into(&mut nid.szInfoTitle, title);
    copy_wide_into(&mut nid.szInfo, body);
    Shell_NotifyIconW(NIM_MODIFY, &nid);
}

unsafe fn remove_tray_icon(hwnd: HWND) {
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    Shell_NotifyIconW(NIM_DELETE, &nid);
}

unsafe fn show_context_menu(hwnd: HWND, unread: u32) {
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }

    let open_label = to_wide_null("打开思邮 (SeeYouMail)");
    let compose_label = to_wide_null("写新邮件");
    let sync_label = to_wide_null("立即同步全部账号");
    let status_text = if unread > 0 {
        format!("后台极简守护中 · {unread} 封未读")
    } else {
        "后台极简守护中 · 暂无未读".to_string()
    };
    let status_label = to_wide_null(&status_text);
    let quit_label = to_wide_null("退出后台服务");

    AppendMenuW(menu, MF_STRING, MENU_OPEN, open_label.as_ptr());
    AppendMenuW(menu, MF_STRING, MENU_COMPOSE, compose_label.as_ptr());
    AppendMenuW(menu, MF_STRING, MENU_SYNC, sync_label.as_ptr());
    AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
    AppendMenuW(menu, MF_STRING | MF_GRAYED, MENU_STATUS, status_label.as_ptr());
    AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
    AppendMenuW(menu, MF_STRING, MENU_QUIT, quit_label.as_ptr());
    SetMenuDefaultItem(menu, MENU_OPEN as u32, 0);

    let mut pt: POINT = std::mem::zeroed();
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    TrackPopupMenu(
        menu,
        TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
        pt.x,
        pt.y,
        0,
        hwnd,
        ptr::null(),
    );
    DestroyMenu(menu);
}

unsafe fn run_tray_loop(
    shared: Arc<SharedTrayState>,
    tx: std::sync::mpsc::SyncSender<Result<isize>>,
) {
    let hinstance = GetModuleHandleW(ptr::null());
    let class_name = to_wide_null("SeeYouMailDaemonHiddenWindow");
    let taskbar_msg_name = to_wide_null("TaskbarCreated");
    let taskbar_msg = RegisterWindowMessageW(taskbar_msg_name.as_ptr());
    shared.taskbar_created_msg.store(taskbar_msg, Ordering::Relaxed);

    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: Some(tray_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: ptr::null_mut(),
        hCursor: ptr::null_mut(),
        hbrBackground: ptr::null_mut(),
        lpszMenuName: ptr::null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: ptr::null_mut(),
    };
    RegisterClassExW(&wc);

    let title = to_wide_null("SeeYouMail Daemon");
    // Hidden top-level window (NOT HWND_MESSAGE) so it receives WM_POWERBROADCAST and TaskbarCreated.
    let hwnd = CreateWindowExW(
        0,
        class_name.as_ptr(),
        title.as_ptr(),
        WS_OVERLAPPED,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        0,
        0,
        ptr::null_mut(),
        ptr::null_mut(),
        hinstance,
        ptr::null(),
    );

    if hwnd.is_null() {
        let code = GetLastError();
        let _ = tx.send(Err(PlatformError::WinApi {
            op: "CreateWindowExW",
            code,
        }));
        return;
    }

    let hicon_normal = create_embedded_icon(TRAY_ICON_PNG);
    let hicon_unread = create_embedded_icon(TRAY_ICON_UNREAD_PNG);
    if let Ok(mut guard) = shared.hicon_normal.lock() {
        *guard = hicon_normal as isize;
    }
    if let Ok(mut guard) = shared.hicon_unread.lock() {
        *guard = hicon_unread as isize;
    }

    let raw_shared = Arc::into_raw(Arc::clone(&shared));
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw_shared as isize);

    let tip = shared
        .tooltip
        .lock()
        .map(|s| s.clone())
        .unwrap_or_else(|_| "SeeYouMail 思邮".to_string());
    let _ = add_tray_icon(hwnd, active_hicon(&shared), &tip);

    let _ = tx.send(Ok(hwnd as isize));

    let mut msg: MSG = std::mem::zeroed();
    while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }

    remove_tray_icon(hwnd);
    if !hicon_normal.is_null() {
        DestroyIcon(hicon_normal);
    }
    if !hicon_unread.is_null() {
        DestroyIcon(hicon_unread);
    }
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const SharedTrayState;
    if !ptr.is_null() {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        drop(Arc::from_raw(ptr));
    }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const SharedTrayState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let shared = &*ptr;

    let taskbar_msg = shared.taskbar_created_msg.load(Ordering::Relaxed);
    if taskbar_msg != 0 && msg == taskbar_msg {
        let hicon = active_hicon(shared);
        let tip = shared
            .tooltip
            .lock()
            .map(|s| s.clone())
            .unwrap_or_else(|_| "SeeYouMail 思邮".to_string());
        let _ = add_tray_icon(hwnd, hicon, &tip);
        return 0;
    }

    match msg {
        WM_TRAY_CALLBACK => {
            let ev = (lparam & 0xFFFF) as u32;
            match ev {
                WM_LBUTTONDBLCLK | WM_LBUTTONUP => {
                    (shared.on_event)(TrayEvent::OpenUi);
                }
                WM_RBUTTONUP | WM_CONTEXTMENU => {
                    let unread = shared.unread_count.load(Ordering::Relaxed);
                    show_context_menu(hwnd, unread);
                }
                _ => {}
            }
            0
        }
        WM_COMMAND => {
            let cmd = wparam & 0xFFFF;
            match cmd {
                MENU_OPEN => (shared.on_event)(TrayEvent::OpenUi),
                MENU_COMPOSE => (shared.on_event)(TrayEvent::ComposeNew),
                MENU_SYNC => (shared.on_event)(TrayEvent::SyncAllNow),
                MENU_QUIT => (shared.on_event)(TrayEvent::QuitDaemon),
                _ => {}
            }
            0
        }
        WM_POWERBROADCAST => {
            if wparam == PBT_APMRESUMEAUTOMATIC || wparam == PBT_APMRESUMESUSPEND {
                (shared.on_event)(TrayEvent::SystemResume);
            }
            1
        }
        WM_TRAY_UPDATE_TIP => {
            if let Ok(tip) = shared.tooltip.lock() {
                let hicon = active_hicon(shared);
                update_tray_icon_and_tooltip(hwnd, hicon, &tip);
            }
            0
        }
        WM_TRAY_SHOW_BALLOON => {
            let payload = shared.balloon.lock().ok().and_then(|mut b| b.take());
            if let Some((title, body)) = payload {
                show_tray_balloon(hwnd, &title, &body);
            }
            0
        }
        WM_TRAY_SHUTDOWN => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
