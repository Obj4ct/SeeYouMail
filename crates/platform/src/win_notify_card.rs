use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;

use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND,
};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
    CreateRoundRectRgn, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect,
    GetDeviceCaps, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, RoundRect, SelectObject,
    SetBkMode, SetTextColor, SetWindowRgn, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX,
    DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FW_BOLD, FW_NORMAL, FW_SEMIBOLD, HDC, LOGPIXELSY,
    MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD,
};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow, DispatchMessageW, DrawIconEx,
    GetCursorPos, GetMessageW, LoadCursorW, LoadImageW, PostThreadMessageW, RegisterClassW,
    SetLayeredWindowAttributes, SetTimer, SetWindowPos, ShowWindow, SystemParametersInfoW,
    TranslateMessage, DI_NORMAL, IDC_ARROW, IDC_HAND, IMAGE_ICON, LWA_ALPHA, MSG, SPI_GETWORKAREA,
    SWP_NOACTIVATE, SWP_NOZORDER, SW_SHOWNOACTIVATE, WM_APP, WM_DESTROY, WM_ERASEBKGND,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_SETCURSOR, WM_TIMER, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const WM_MOUSELEAVE: u32 = 0x02A3;

use crate::{MailNotification, NotificationTheme, NotifyAction, PlatformError, Result};

const MAX_VISIBLE_CARDS: usize = 3;
const WM_APP_WAKE: u32 = WM_APP + 101;
const TIMER_ID: usize = 1;
const TIMER_INTERVAL_MS: u32 = 100;
const CARD_WIDTH_DIP: i32 = 360;
const CARD_GAP_DIP: i32 = 10;
const SCREEN_MARGIN_DIP: i32 = 16;
const DEFAULT_DURATION_MS: u32 = 8_000;
const OTP_DURATION_MS: u32 = 15_000;
const TRASH_TOAST_DURATION_MS: u32 = 4_000;
const COPIED_TOAST_DURATION_MS: u32 = 2_200;

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

fn is_system_dark_mode() -> bool {
    let subkey = to_wide_null(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let value_name = to_wide_null("AppsUseLightTheme");
    let mut hkey: HKEY = ptr::null_mut();
    let status =
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
    if status != 0 || hkey.is_null() {
        return false;
    }
    let mut data: u32 = 1;
    let mut data_len: u32 = std::mem::size_of::<u32>() as u32;
    let mut data_type: u32 = 0;
    let q = unsafe {
        RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            ptr::null(),
            &mut data_type,
            &mut data as *mut u32 as *mut u8,
            &mut data_len,
        )
    };
    unsafe { RegCloseKey(hkey) };
    q == 0 && data_type == REG_DWORD && data == 0
}

fn resolve_is_dark(theme: &NotificationTheme) -> bool {
    match theme.theme.as_str() {
        "dark" => true,
        "light" => false,
        _ => is_system_dark_mode(),
    }
}

#[derive(Clone, Copy)]
struct Palette {
    is_dark: bool,
    window_alpha: u8,
    bg: COLORREF,
    border: COLORREF,
    top_accent: Option<COLORREF>,
    title_fg: COLORREF,
    subject_fg: COLORREF,
    body_fg: COLORREF,
    muted_fg: COLORREF,
    divider: COLORREF,
    accent: COLORREF,
    accent_hover: COLORREF,
    accent_fg: COLORREF,
    otp_bg: COLORREF,
    otp_border: COLORREF,
    otp_fg: COLORREF,
    btn_bg: COLORREF,
    btn_hover: COLORREF,
    btn_border: COLORREF,
    btn_fg: COLORREF,
    danger_fg: COLORREF,
    danger_hover_bg: COLORREF,
    close_hover_bg: COLORREF,
    progress_bg: COLORREF,
    progress_fg: COLORREF,
    is_minimal: bool,
}

fn build_palette(theme: &NotificationTheme) -> Palette {
    let is_dark = resolve_is_dark(theme);
    let intensity = theme.glass_intensity.min(100) as u32;
    let style = theme.glass_style.as_str();

    // Keep text very readable while honoring intensity on glass styles.
    let alpha_from_intensity = |min_a: u32, max_a: u32| -> u8 {
        let a = max_a - ((max_a - min_a) * (100 - intensity) / 100);
        a.clamp(min_a, 255) as u8
    };

    match (style, is_dark) {
        ("minimal", false) => Palette {
            is_dark: false,
            window_alpha: 255,
            bg: rgb(255, 255, 255),
            border: rgb(224, 227, 232),
            top_accent: None,
            title_fg: rgb(17, 19, 24),
            subject_fg: rgb(17, 19, 24),
            body_fg: rgb(82, 88, 102),
            muted_fg: rgb(120, 126, 138),
            divider: rgb(235, 237, 242),
            accent: rgb(17, 19, 24),
            accent_hover: rgb(38, 42, 52),
            accent_fg: rgb(255, 255, 255),
            otp_bg: rgb(244, 245, 247),
            otp_border: rgb(214, 218, 224),
            otp_fg: rgb(17, 19, 24),
            btn_bg: rgb(244, 245, 247),
            btn_hover: rgb(232, 235, 240),
            btn_border: rgb(220, 224, 230),
            btn_fg: rgb(30, 34, 42),
            danger_fg: rgb(200, 48, 56),
            danger_hover_bg: rgb(254, 238, 239),
            close_hover_bg: rgb(238, 240, 244),
            progress_bg: rgb(235, 237, 242),
            progress_fg: rgb(17, 19, 24),
            is_minimal: true,
        },
        ("minimal", true) => Palette {
            is_dark: true,
            window_alpha: 255,
            bg: rgb(20, 20, 22),
            border: rgb(46, 46, 52),
            top_accent: None,
            title_fg: rgb(244, 244, 246),
            subject_fg: rgb(244, 244, 246),
            body_fg: rgb(168, 172, 182),
            muted_fg: rgb(126, 130, 140),
            divider: rgb(42, 42, 48),
            accent: rgb(244, 244, 246),
            accent_hover: rgb(220, 222, 228),
            accent_fg: rgb(17, 19, 24),
            otp_bg: rgb(32, 32, 36),
            otp_border: rgb(62, 62, 70),
            otp_fg: rgb(244, 244, 246),
            btn_bg: rgb(34, 34, 38),
            btn_hover: rgb(48, 48, 54),
            btn_border: rgb(58, 58, 66),
            btn_fg: rgb(230, 232, 238),
            danger_fg: rgb(248, 113, 113),
            danger_hover_bg: rgb(58, 28, 32),
            close_hover_bg: rgb(46, 46, 52),
            progress_bg: rgb(42, 42, 48),
            progress_fg: rgb(228, 230, 236),
            is_minimal: true,
        },
        ("aurora", false) => Palette {
            is_dark: false,
            window_alpha: alpha_from_intensity(226, 248),
            bg: rgb(241, 244, 255),
            border: rgb(196, 206, 246),
            top_accent: Some(rgb(99, 102, 241)),
            title_fg: rgb(24, 30, 64),
            subject_fg: rgb(30, 41, 82),
            body_fg: rgb(74, 86, 122),
            muted_fg: rgb(110, 120, 156),
            divider: rgb(214, 222, 248),
            accent: rgb(79, 70, 229),
            accent_hover: rgb(67, 56, 202),
            accent_fg: rgb(255, 255, 255),
            otp_bg: rgb(228, 234, 255),
            otp_border: rgb(176, 188, 248),
            otp_fg: rgb(55, 48, 163),
            btn_bg: rgb(255, 255, 255),
            btn_hover: rgb(232, 238, 255),
            btn_border: rgb(198, 208, 242),
            btn_fg: rgb(42, 52, 92),
            danger_fg: rgb(208, 48, 72),
            danger_hover_bg: rgb(254, 226, 234),
            close_hover_bg: rgb(222, 230, 252),
            progress_bg: rgb(216, 224, 248),
            progress_fg: rgb(99, 102, 241),
            is_minimal: false,
        },
        ("aurora", true) => Palette {
            is_dark: true,
            window_alpha: alpha_from_intensity(226, 248),
            bg: rgb(22, 24, 42),
            border: rgb(72, 82, 138),
            top_accent: Some(rgb(129, 140, 248)),
            title_fg: rgb(238, 242, 255),
            subject_fg: rgb(228, 234, 255),
            body_fg: rgb(168, 178, 214),
            muted_fg: rgb(130, 140, 178),
            divider: rgb(48, 54, 88),
            accent: rgb(99, 102, 241),
            accent_hover: rgb(129, 140, 248),
            accent_fg: rgb(255, 255, 255),
            otp_bg: rgb(36, 40, 74),
            otp_border: rgb(98, 110, 186),
            otp_fg: rgb(199, 210, 254),
            btn_bg: rgb(36, 40, 68),
            btn_hover: rgb(52, 58, 96),
            btn_border: rgb(68, 76, 122),
            btn_fg: rgb(224, 230, 252),
            danger_fg: rgb(251, 113, 133),
            danger_hover_bg: rgb(66, 28, 44),
            close_hover_bg: rgb(50, 56, 92),
            progress_bg: rgb(44, 50, 82),
            progress_fg: rgb(129, 140, 248),
            is_minimal: false,
        },
        // Default: "white-flow"
        (_, false) => Palette {
            is_dark: false,
            window_alpha: alpha_from_intensity(230, 250),
            bg: rgb(252, 253, 255),
            border: rgb(214, 222, 234),
            top_accent: Some(rgb(37, 99, 235)),
            title_fg: rgb(15, 23, 42),
            subject_fg: rgb(15, 23, 42),
            body_fg: rgb(71, 85, 105),
            muted_fg: rgb(100, 116, 139),
            divider: rgb(226, 232, 240),
            accent: rgb(37, 99, 235),
            accent_hover: rgb(29, 78, 216),
            accent_fg: rgb(255, 255, 255),
            otp_bg: rgb(239, 246, 255),
            otp_border: rgb(191, 219, 254),
            otp_fg: rgb(29, 78, 216),
            btn_bg: rgb(241, 245, 249),
            btn_hover: rgb(226, 232, 240),
            btn_border: rgb(203, 213, 225),
            btn_fg: rgb(30, 41, 59),
            danger_fg: rgb(220, 38, 38),
            danger_hover_bg: rgb(254, 226, 226),
            close_hover_bg: rgb(226, 232, 240),
            progress_bg: rgb(226, 232, 240),
            progress_fg: rgb(37, 99, 235),
            is_minimal: false,
        },
        (_, true) => Palette {
            is_dark: true,
            window_alpha: alpha_from_intensity(230, 250),
            bg: rgb(24, 24, 29),
            border: rgb(62, 64, 76),
            top_accent: Some(rgb(96, 165, 250)),
            title_fg: rgb(248, 250, 252),
            subject_fg: rgb(241, 245, 249),
            body_fg: rgb(168, 178, 194),
            muted_fg: rgb(128, 138, 154),
            divider: rgb(46, 48, 58),
            accent: rgb(59, 130, 246),
            accent_hover: rgb(96, 165, 250),
            accent_fg: rgb(255, 255, 255),
            otp_bg: rgb(30, 42, 68),
            otp_border: rgb(64, 108, 192),
            otp_fg: rgb(147, 197, 253),
            btn_bg: rgb(38, 40, 48),
            btn_hover: rgb(54, 56, 68),
            btn_border: rgb(72, 75, 90),
            btn_fg: rgb(226, 232, 240),
            danger_fg: rgb(248, 113, 113),
            danger_hover_bg: rgb(66, 28, 32),
            close_hover_bg: rgb(54, 56, 66),
            progress_bg: rgb(44, 46, 56),
            progress_fg: rgb(96, 165, 250),
            is_minimal: false,
        },
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HitTarget {
    None,
    Body,
    Close,
    CopyOtp,
    View,
    Delete,
    Undo,
}

#[derive(Clone)]
enum CardMode {
    Normal,
    Notice {
        text: String,
        allow_undo: bool,
    },
}

struct CardLayout {
    width: i32,
    height: i32,
    close_rc: RECT,
    copy_rc: Option<RECT>,
    view_rc: Option<RECT>,
    delete_rc: Option<RECT>,
    undo_rc: Option<RECT>,
    otp_rc: Option<RECT>,
    sender_rc: RECT,
    subject_rc: RECT,
    body_rc: RECT,
    notice_rc: RECT,
}

struct CardState {
    notif: MailNotification,
    palette: Palette,
    mode: CardMode,
    elapsed_ms: u32,
    duration_ms: u32,
    hovered: bool,
    hover_target: HitTarget,
    tracking_leave: bool,
    dpi: i32,
    icon_handle: isize,
    on_action: Arc<dyn Fn(NotifyAction) + Send + Sync>,
    layout: CardLayout,
}

struct ManagerState {
    cards: Vec<isize>,
    pending: VecDeque<MailNotification>,
    target_work_area: Option<RECT>,
    icon_path: Option<PathBuf>,
    on_action: Arc<dyn Fn(NotifyAction) + Send + Sync>,
}

static MANAGER: OnceLock<Mutex<ManagerState>> = OnceLock::new();
static CARD_STATES: OnceLock<Mutex<HashMap<isize, Box<CardState>>>> = OnceLock::new();
static CLASS_REGISTERED: OnceLock<bool> = OnceLock::new();

fn card_states() -> &'static Mutex<HashMap<isize, Box<CardState>>> {
    CARD_STATES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn scale(v: i32, dpi: i32) -> i32 {
    (v * dpi + 48) / 96
}

fn make_rect(l: i32, t: i32, r: i32, b: i32) -> RECT {
    RECT {
        left: l,
        top: t,
        right: r,
        bottom: b,
    }
}

fn pt_in_rect(rc: &RECT, x: i32, y: i32) -> bool {
    x >= rc.left && x < rc.right && y >= rc.top && y < rc.bottom
}

fn compute_layout(notif: &MailNotification, mode: &CardMode, dpi: i32) -> CardLayout {
    let s = |v: i32| scale(v, dpi);
    let w = s(CARD_WIDTH_DIP);
    let pad = s(14);
    let empty = make_rect(0, 0, 0, 0);

    match mode {
        CardMode::Notice { allow_undo, .. } => {
            let h = s(52);
            let close_sz = s(24);
            let close_rc = make_rect(w - pad - close_sz, (h - close_sz) / 2, w - pad, (h + close_sz) / 2);
            let undo_rc = if *allow_undo {
                Some(make_rect(
                    close_rc.left - s(8) - s(56),
                    (h - s(26)) / 2,
                    close_rc.left - s(8),
                    (h + s(26)) / 2,
                ))
            } else {
                None
            };
            let text_right = undo_rc
                .map(|r| r.left - s(8))
                .unwrap_or(close_rc.left - s(8));
            CardLayout {
                width: w,
                height: h,
                close_rc,
                copy_rc: None,
                view_rc: None,
                delete_rc: None,
                undo_rc,
                otp_rc: None,
                sender_rc: empty,
                subject_rc: empty,
                body_rc: empty,
                notice_rc: make_rect(pad, s(8), text_right, h - s(8)),
            }
        }
        CardMode::Normal => {
            let top = s(12);
            let close_sz = s(22);
            let close_rc = make_rect(w - pad - close_sz, top, w - pad, top + close_sz);
            let icon_space = s(24);
            let sender_rc = make_rect(pad + icon_space, top, close_rc.left - s(6), top + s(20));

            let subject_top = top + s(26);
            let subject_rc = make_rect(pad, subject_top, w - pad, subject_top + s(20));

            let has_body = !notif.body_preview.trim().is_empty();
            let body_top = subject_rc.bottom + s(4);
            let body_h = if has_body { s(34) } else { 0 };
            let body_rc = make_rect(pad, body_top, w - pad, body_top + body_h);

            let has_otp = notif.otp_code.as_deref().is_some_and(|c| !c.is_empty());
            let mut cursor_y = if has_body {
                body_rc.bottom + s(8)
            } else {
                subject_rc.bottom + s(8)
            };

            let otp_rc = if has_otp {
                let rc = make_rect(pad, cursor_y, w - pad, cursor_y + s(32));
                cursor_y = rc.bottom + s(10);
                Some(rc)
            } else {
                None
            };

            let btn_h = s(28);
            let btn_gap = s(8);
            let btn_top = cursor_y;
            let (copy_rc, view_rc, delete_rc) = if has_otp {
                let copy_w = s(98);
                let view_w = s(64);
                let del_w = s(64);
                let copy = make_rect(pad, btn_top, pad + copy_w, btn_top + btn_h);
                let view = make_rect(copy.right + btn_gap, btn_top, copy.right + btn_gap + view_w, btn_top + btn_h);
                let del = make_rect(w - pad - del_w, btn_top, w - pad, btn_top + btn_h);
                (Some(copy), Some(view), Some(del))
            } else {
                let view_w = s(76);
                let del_w = s(68);
                let view = make_rect(pad, btn_top, pad + view_w, btn_top + btn_h);
                let del = make_rect(view.right + btn_gap, btn_top, view.right + btn_gap + del_w, btn_top + btn_h);
                (None, Some(view), Some(del))
            };

            let total_h = btn_top + btn_h + s(12);
            CardLayout {
                width: w,
                height: total_h,
                close_rc,
                copy_rc,
                view_rc,
                delete_rc,
                undo_rc: None,
                otp_rc,
                sender_rc,
                subject_rc,
                body_rc,
                notice_rc: empty,
            }
        }
    }
}

fn hit_test(layout: &CardLayout, mode: &CardMode, x: i32, y: i32) -> HitTarget {
    if pt_in_rect(&layout.close_rc, x, y) {
        return HitTarget::Close;
    }
    match mode {
        CardMode::Notice { .. } => {
            if let Some(rc) = &layout.undo_rc {
                if pt_in_rect(rc, x, y) {
                    return HitTarget::Undo;
                }
            }
            HitTarget::None
        }
        CardMode::Normal => {
            if let Some(rc) = &layout.copy_rc {
                if pt_in_rect(rc, x, y) {
                    return HitTarget::CopyOtp;
                }
            }
            if let Some(rc) = &layout.view_rc {
                if pt_in_rect(rc, x, y) {
                    return HitTarget::View;
                }
            }
            if let Some(rc) = &layout.delete_rc {
                if pt_in_rect(rc, x, y) {
                    return HitTarget::Delete;
                }
            }
            HitTarget::Body
        }
    }
}

fn get_cursor_monitor_work_area() -> RECT {
    unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        if GetCursorPos(&mut pt) != 0 {
            let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            if !hmon.is_null() {
                let mut mi: MONITORINFO = std::mem::zeroed();
                mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
                if GetMonitorInfoW(hmon, &mut mi) != 0 {
                    return mi.rcWork;
                }
            }
        }
    }
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1040,
    };
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut rc as *mut _ as *mut c_void, 0);
    }
    rc
}

fn reposition_cards() {
    let (cards, wa) = {
        let Some(mgr) = MANAGER.get() else {
            return;
        };
        let mut guard = mgr.lock().unwrap();
        let wa = match guard.target_work_area {
            Some(rect) => rect,
            None => {
                let rect = get_cursor_monitor_work_area();
                guard.target_work_area = Some(rect);
                rect
            }
        };
        (guard.cards.clone(), wa)
    };
    let states = card_states().lock().unwrap();
    let mut bottom_y = wa.bottom;
    for key in cards {
        let hwnd = key as HWND;
        let Some(st) = states.get(&key) else {
            continue;
        };
        let dpi = st.dpi;
        let margin = scale(SCREEN_MARGIN_DIP, dpi);
        let gap = scale(CARD_GAP_DIP, dpi);
        let w = st.layout.width;
        let h = st.layout.height;
        let x = wa.right - margin - w;
        let y = bottom_y - margin - h;
        bottom_y = y + margin - gap;
        unsafe {
            let _ = SetWindowPos(hwnd, ptr::null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
            let rgn = CreateRoundRectRgn(0, 0, w + 1, h + 1, scale(14, dpi), scale(14, dpi));
            if !rgn.is_null() {
                SetWindowRgn(hwnd, rgn, 1);
            }
        }
    }
}

fn create_font(height: i32, weight: i32, face: &str) -> *mut c_void {
    let face_w = to_wide_null(face);
    unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            1, // DEFAULT_CHARSET
            0,
            0,
            5, // CLEARTYPE_QUALITY
            0,
            face_w.as_ptr(),
        )
    }
}

fn draw_round_box(hdc: HDC, rc: &RECT, radius: i32, fill: COLORREF, border: Option<COLORREF>) {
    unsafe {
        let brush = CreateSolidBrush(fill);
        let old_brush = SelectObject(hdc, brush);
        let pen = if let Some(bc) = border {
            CreatePen(PS_SOLID, 1, bc)
        } else {
            CreatePen(PS_SOLID, 1, fill)
        };
        let old_pen = SelectObject(hdc, pen);
        RoundRect(hdc, rc.left, rc.top, rc.right, rc.bottom, radius, radius);
        SelectObject(hdc, old_pen);
        SelectObject(hdc, old_brush);
        DeleteObject(pen);
        DeleteObject(brush);
    }
}

fn draw_text(hdc: HDC, text: &str, rc: &RECT, color: COLORREF, flags: u32) {
    if text.is_empty() {
        return;
    }
    let mut wide = to_wide(text);
    let mut rect = *rc;
    unsafe {
        SetTextColor(hdc, color);
        DrawTextW(hdc, wide.as_mut_ptr(), wide.len() as i32, &mut rect, flags);
    }
}

fn paint_card(hwnd: HWND, st: &CardState) {
    let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    if hdc.is_null() {
        return;
    }
    let w = st.layout.width;
    let h = st.layout.height;
    let s = |v: i32| scale(v, st.dpi);
    let p = st.palette;

    unsafe {
        let mem_dc = CreateCompatibleDC(hdc);
        let mem_bmp = CreateCompatibleBitmap(hdc, w, h);
        let old_bmp = SelectObject(mem_dc, mem_bmp);
        SetBkMode(mem_dc, TRANSPARENT as i32);

        // Background + rounded border
        let full = make_rect(0, 0, w, h);
        let bg_brush = CreateSolidBrush(p.bg);
        FillRect(mem_dc, &full, bg_brush);
        DeleteObject(bg_brush);

        let border_rc = make_rect(0, 0, w, h);
        draw_round_box(mem_dc, &border_rc, s(14), p.bg, Some(p.border));

        // Optional thin top accent bar for white-flow / aurora styles
        if let Some(accent_color) = p.top_accent {
            if !p.is_minimal {
                let top_bar = make_rect(s(14), 0, w - s(14), s(2));
                let ab = CreateSolidBrush(accent_color);
                FillRect(mem_dc, &top_bar, ab);
                DeleteObject(ab);
            }
        }

        let f_sender = create_font(s(13), FW_SEMIBOLD as i32, "Microsoft YaHei UI");
        let f_subject = create_font(s(13), FW_BOLD as i32, "Microsoft YaHei UI");
        let f_body = create_font(s(12), FW_NORMAL as i32, "Microsoft YaHei UI");
        let f_btn = create_font(s(12), FW_SEMIBOLD as i32, "Microsoft YaHei UI");
        let f_otp = create_font(s(15), FW_BOLD as i32, "Consolas");
        let f_close = create_font(s(14), FW_NORMAL as i32, "Segoe UI");
        let old_font = SelectObject(mem_dc, f_sender);

        // Close button
        if st.hover_target == HitTarget::Close {
            draw_round_box(mem_dc, &st.layout.close_rc, s(6), p.close_hover_bg, None);
        }
        SelectObject(mem_dc, f_close);
        draw_text(
            mem_dc,
            "×",
            &st.layout.close_rc,
            p.muted_fg,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );

        match &st.mode {
            CardMode::Notice { text, allow_undo } => {
                SelectObject(mem_dc, f_sender);
                draw_text(
                    mem_dc,
                    text,
                    &st.layout.notice_rc,
                    p.title_fg,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
                if *allow_undo {
                    if let Some(rc) = &st.layout.undo_rc {
                        let hovered = st.hover_target == HitTarget::Undo;
                        let fill = if hovered { p.accent_hover } else { p.accent };
                        draw_round_box(mem_dc, rc, s(7), fill, None);
                        SelectObject(mem_dc, f_btn);
                        draw_text(
                            mem_dc,
                            "撤回",
                            rc,
                            p.accent_fg,
                            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                        );
                    }
                }
            }
            CardMode::Normal => {
                // App icon or sleek dot badge
                let icon_x = s(14);
                let icon_y = s(13);
                let icon_sz = s(16);
                if st.icon_handle != 0 {
                    let _ = DrawIconEx(
                        mem_dc,
                        icon_x,
                        icon_y,
                        st.icon_handle as *mut c_void,
                        icon_sz,
                        icon_sz,
                        0,
                        ptr::null_mut(),
                        DI_NORMAL,
                    );
                } else {
                    let dot_rc = make_rect(icon_x, icon_y + s(2), icon_x + s(12), icon_y + s(14));
                    draw_round_box(mem_dc, &dot_rc, s(6), p.accent, None);
                }

                // Sender
                SelectObject(mem_dc, f_sender);
                draw_text(
                    mem_dc,
                    &st.notif.sender,
                    &st.layout.sender_rc,
                    p.title_fg,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                );

                // Subject
                SelectObject(mem_dc, f_subject);
                let subj = if st.notif.subject.trim().is_empty() {
                    "(无主题)"
                } else {
                    st.notif.subject.as_str()
                };
                draw_text(
                    mem_dc,
                    subj,
                    &st.layout.subject_rc,
                    p.subject_fg,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                );

                // Body preview (up to 2 lines)
                if st.layout.body_rc.bottom > st.layout.body_rc.top {
                    SelectObject(mem_dc, f_body);
                    draw_text(
                        mem_dc,
                        &st.notif.body_preview,
                        &st.layout.body_rc,
                        p.body_fg,
                        DT_LEFT | DT_WORDBREAK | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                }

                // OTP capsule
                if let (Some(rc), Some(code)) = (&st.layout.otp_rc, &st.notif.otp_code) {
                    draw_round_box(mem_dc, rc, s(8), p.otp_bg, Some(p.otp_border));
                    let label_rc = make_rect(rc.left + s(10), rc.top, rc.left + s(66), rc.bottom);
                    SelectObject(mem_dc, f_body);
                    draw_text(
                        mem_dc,
                        "验证码",
                        &label_rc,
                        p.muted_fg,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
                    let code_rc = make_rect(label_rc.right + s(4), rc.top, rc.right - s(10), rc.bottom);
                    SelectObject(mem_dc, f_otp);
                    draw_text(
                        mem_dc,
                        code,
                        &code_rc,
                        p.otp_fg,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
                }

                // Action buttons
                SelectObject(mem_dc, f_btn);
                let has_otp = st.layout.copy_rc.is_some();

                if let Some(rc) = &st.layout.copy_rc {
                    let hovered = st.hover_target == HitTarget::CopyOtp;
                    let fill = if hovered { p.accent_hover } else { p.accent };
                    draw_round_box(mem_dc, rc, s(7), fill, None);
                    draw_text(
                        mem_dc,
                        "复制验证码",
                        rc,
                        p.accent_fg,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
                }

                if let Some(rc) = &st.layout.view_rc {
                    let hovered = st.hover_target == HitTarget::View;
                    if !has_otp {
                        let fill = if hovered { p.accent_hover } else { p.accent };
                        draw_round_box(mem_dc, rc, s(7), fill, None);
                        draw_text(
                            mem_dc,
                            "查看",
                            rc,
                            p.accent_fg,
                            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                        );
                    } else {
                        let fill = if hovered { p.btn_hover } else { p.btn_bg };
                        draw_round_box(mem_dc, rc, s(7), fill, Some(p.btn_border));
                        draw_text(
                            mem_dc,
                            "查看",
                            rc,
                            p.btn_fg,
                            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                        );
                    }
                }

                if let Some(rc) = &st.layout.delete_rc {
                    let hovered = st.hover_target == HitTarget::Delete;
                    let fill = if hovered { p.danger_hover_bg } else { p.btn_bg };
                    let bc = if hovered { p.danger_fg } else { p.btn_border };
                    draw_round_box(mem_dc, rc, s(7), fill, Some(bc));
                    draw_text(
                        mem_dc,
                        "删除",
                        rc,
                        p.danger_fg,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
                }
            }
        }

        // Bottom thin countdown progress bar
        if st.duration_ms > 0 {
            let ratio = 1.0 - (st.elapsed_ms as f32 / st.duration_ms as f32).clamp(0.0, 1.0);
            let bar_h = s(2).max(2);
            let track_rc = make_rect(s(10), h - bar_h - 1, w - s(10), h - 1);
            let track_brush = CreateSolidBrush(p.progress_bg);
            FillRect(mem_dc, &track_rc, track_brush);
            DeleteObject(track_brush);
            let fill_w = ((track_rc.right - track_rc.left) as f32 * ratio).round() as i32;
            if fill_w > 0 {
                let fill_rc = make_rect(track_rc.left, track_rc.top, track_rc.left + fill_w, track_rc.bottom);
                let fill_brush = CreateSolidBrush(p.progress_fg);
                FillRect(mem_dc, &fill_rc, fill_brush);
                DeleteObject(fill_brush);
            }
        }

        SelectObject(mem_dc, old_font);
        DeleteObject(f_sender);
        DeleteObject(f_subject);
        DeleteObject(f_body);
        DeleteObject(f_btn);
        DeleteObject(f_otp);
        DeleteObject(f_close);

        BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
        SelectObject(mem_dc, old_bmp);
        DeleteObject(mem_bmp);
        DeleteDC(mem_dc);
    }

    unsafe { EndPaint(hwnd, &ps) };
}

fn switch_to_notice(hwnd: HWND, text: &str, allow_undo: bool, duration_ms: u32) {
    let key = hwnd as isize;
    {
        let mut states = card_states().lock().unwrap();
        let Some(st) = states.get_mut(&key) else {
            return;
        };
        st.mode = CardMode::Notice {
            text: text.to_string(),
            allow_undo,
        };
        st.elapsed_ms = 0;
        st.duration_ms = duration_ms;
        st.hover_target = HitTarget::None;
        st.layout = compute_layout(&st.notif, &st.mode, st.dpi);
    }
    reposition_cards();
    unsafe {
        let _ = InvalidateRect(hwnd, ptr::null(), 0);
    }
}

fn close_card(hwnd: HWND) {
    let key = hwnd as isize;
    let removed = if let Some(mgr) = MANAGER.get() {
        let mut g = mgr.lock().unwrap();
        let before = g.cards.len();
        g.cards.retain(|&h| h != key);
        if g.cards.is_empty() && g.pending.is_empty() {
            g.target_work_area = None;
        }
        g.cards.len() != before
    } else {
        false
    };
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    if removed {
        reposition_cards();
        spawn_pending_if_room();
    }
}

fn handle_click(hwnd: HWND, x: i32, y: i32) {
    let key = hwnd as isize;
    let action_info = {
        let states = card_states().lock().unwrap();
        let Some(st) = states.get(&key) else {
            return;
        };
        let target = hit_test(&st.layout, &st.mode, x, y);
        (
            target,
            st.notif.clone(),
            Arc::clone(&st.on_action),
        )
    };

    let (target, notif, on_action) = action_info;
    match target {
        HitTarget::Close => close_card(hwnd),
        HitTarget::CopyOtp => {
            if let Some(code) = notif.otp_code.clone() {
                on_action(NotifyAction::CopyOtp {
                    code,
                    message_id: notif.message_id,
                });
                switch_to_notice(hwnd, "已复制验证码", false, COPIED_TOAST_DURATION_MS);
            }
        }
        HitTarget::View | HitTarget::Body => {
            if !notif.is_test {
                on_action(NotifyAction::OpenMessage {
                    message_id: notif.message_id,
                });
            }
            close_card(hwnd);
        }
        HitTarget::Delete => {
            let can_undo = notif.original_folder_id.is_some() || notif.is_test;
            if !notif.is_test {
                on_action(NotifyAction::TrashMessage {
                    message_id: notif.message_id,
                    original_folder_id: notif.original_folder_id.clone(),
                });
            }
            switch_to_notice(hwnd, "已移入已删除", can_undo, TRASH_TOAST_DURATION_MS);
        }
        HitTarget::Undo => {
            if !notif.is_test {
                if let Some(orig) = notif.original_folder_id {
                    on_action(NotifyAction::UndoTrash {
                        message_id: notif.message_id,
                        original_folder_id: orig,
                    });
                }
            }
            close_card(hwnd);
        }
        HitTarget::None => {}
    }
}

unsafe extern "system" fn card_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let key = hwnd as isize;
            if let Some(st) = card_states().lock().unwrap().get(&key) {
                paint_card(hwnd, st);
                return 0;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_SETCURSOR => {
            let key = hwnd as isize;
            let mut cursor_id = IDC_ARROW;
            if let Some(st) = card_states().lock().unwrap().get(&key) {
                if matches!(
                    st.hover_target,
                    HitTarget::Close
                        | HitTarget::CopyOtp
                        | HitTarget::View
                        | HitTarget::Delete
                        | HitTarget::Undo
                        | HitTarget::Body
                ) {
                    cursor_id = IDC_HAND;
                }
            }
            let hcur = LoadCursorW(ptr::null_mut(), cursor_id);
            if !hcur.is_null() {
                windows_sys::Win32::UI::WindowsAndMessaging::SetCursor(hcur);
                return 1;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let key = hwnd as isize;
            let mut need_track = false;
            let mut changed = false;
            if let Some(st) = card_states().lock().unwrap().get_mut(&key) {
                st.hovered = true;
                if !st.tracking_leave {
                    st.tracking_leave = true;
                    need_track = true;
                }
                let next_target = hit_test(&st.layout, &st.mode, x, y);
                if next_target != st.hover_target {
                    st.hover_target = next_target;
                    changed = true;
                }
            }
            if need_track {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
            }
            if changed {
                let _ = InvalidateRect(hwnd, ptr::null(), 0);
            }
            0
        }
        WM_MOUSELEAVE => {
            let key = hwnd as isize;
            if let Some(st) = card_states().lock().unwrap().get_mut(&key) {
                st.hovered = false;
                st.tracking_leave = false;
                st.hover_target = HitTarget::None;
            }
            let _ = InvalidateRect(hwnd, ptr::null(), 0);
            0
        }
        WM_LBUTTONUP => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            handle_click(hwnd, x, y);
            0
        }
        WM_TIMER => {
            if wparam == TIMER_ID {
                let key = hwnd as isize;
                let mut should_close = false;
                let mut should_redraw = false;
                if let Some(st) = card_states().lock().unwrap().get_mut(&key) {
                    if !st.hovered {
                        st.elapsed_ms = st.elapsed_ms.saturating_add(TIMER_INTERVAL_MS);
                        should_redraw = true;
                        if st.elapsed_ms >= st.duration_ms {
                            should_close = true;
                        }
                    }
                }
                if should_close {
                    close_card(hwnd);
                } else if should_redraw {
                    let _ = InvalidateRect(hwnd, ptr::null(), 0);
                }
            }
            0
        }
        WM_DESTROY => {
            let key = hwnd as isize;
            if let Some(st) = card_states().lock().unwrap().remove(&key) {
                if st.icon_handle != 0 {
                    let _ = DestroyIcon(st.icon_handle as *mut c_void);
                }
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn ensure_window_class() -> Result<Vec<u16>> {
    let class_name = to_wide_null("SeeYouMailNotifyCard");
    let ok = *CLASS_REGISTERED.get_or_init(|| unsafe {
        let hinst = GetModuleHandleW(ptr::null());
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(card_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: ptr::null_mut(),
            hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW),
            hbrBackground: ptr::null_mut(),
            lpszMenuName: ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        RegisterClassW(&wc) != 0
    });
    if !ok {
        return Err(PlatformError::Other("RegisterClassW failed".into()));
    }
    Ok(class_name)
}

fn load_small_icon(icon_path: Option<&PathBuf>, dpi: i32) -> isize {
    let Some(path) = icon_path else {
        return 0;
    };
    if !path.exists() {
        return 0;
    }
    let wpath = to_wide_null(&path.to_string_lossy());
    let sz = scale(16, dpi);
    let h = unsafe { LoadImageW(ptr::null_mut(), wpath.as_ptr(), IMAGE_ICON, sz, sz, 0x0010) };
    h as isize
}

fn get_screen_dpi() -> i32 {
    unsafe {
        let hdc = windows_sys::Win32::Graphics::Gdi::GetDC(ptr::null_mut());
        if hdc.is_null() {
            return 96;
        }
        let dpi = GetDeviceCaps(hdc, LOGPIXELSY as i32);
        windows_sys::Win32::Graphics::Gdi::ReleaseDC(ptr::null_mut(), hdc);
        if dpi >= 96 { dpi } else { 96 }
    }
}

fn spawn_card(notif: MailNotification) {
    let Some(mgr) = MANAGER.get() else {
        return;
    };
    let (icon_path, on_action) = {
        let g = mgr.lock().unwrap();
        (g.icon_path.clone(), Arc::clone(&g.on_action))
    };

    let Ok(class_name) = ensure_window_class() else {
        return;
    };
    let dpi = get_screen_dpi();
    let palette = build_palette(&notif.theme);
    let mode = CardMode::Normal;
    let layout = compute_layout(&notif, &mode, dpi);
    let duration_ms = if notif.otp_code.as_deref().is_some_and(|c| !c.is_empty()) {
        OTP_DURATION_MS
    } else {
        DEFAULT_DURATION_MS
    };

    let title = to_wide_null("SeeYouMail Notification");
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            -10000,
            -10000,
            layout.width,
            layout.height,
            ptr::null_mut(),
            ptr::null_mut(),
            GetModuleHandleW(ptr::null()),
            ptr::null(),
        )
    };
    if hwnd.is_null() {
        return;
    }

    unsafe {
        let _ = SetLayeredWindowAttributes(hwnd, 0, palette.window_alpha, LWA_ALPHA);
        // Win11 rounded corners + dark mode DWM hints (ignored gracefully on Win10)
        let corner = DWMWCP_ROUND as i32;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &corner as *const _ as *const c_void,
            std::mem::size_of::<i32>() as u32,
        );
        let dark_val: i32 = if palette.is_dark { 1 } else { 0 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            &dark_val as *const _ as *const c_void,
            std::mem::size_of::<i32>() as u32,
        );
    }

    let icon_handle = load_small_icon(icon_path.as_ref(), dpi);
    let state = Box::new(CardState {
        notif,
        palette,
        mode,
        elapsed_ms: 0,
        duration_ms,
        hovered: false,
        hover_target: HitTarget::None,
        tracking_leave: false,
        dpi,
        icon_handle,
        on_action,
        layout,
    });
    card_states().lock().unwrap().insert(hwnd as isize, state);

    {
        let mut g = mgr.lock().unwrap();
        if g.cards.is_empty() {
            g.target_work_area = Some(get_cursor_monitor_work_area());
        }
        g.cards.push(hwnd as isize);
    }
    reposition_cards();
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = SetTimer(hwnd, TIMER_ID, TIMER_INTERVAL_MS, None);
    }
}

fn spawn_pending_if_room() {
    loop {
        let next = {
            let Some(mgr) = MANAGER.get() else {
                return;
            };
            let mut g = mgr.lock().unwrap();
            if g.cards.len() >= MAX_VISIBLE_CARDS {
                None
            } else {
                g.pending.pop_front()
            }
        };
        match next {
            Some(n) => spawn_card(n),
            None => break,
        }
    }
}

pub struct WinCardNotifier {
    tx: Sender<MailNotification>,
    thread_id: u32,
}

impl WinCardNotifier {
    pub fn new<F>(icon_path: Option<PathBuf>, on_action: F) -> Option<Self>
    where
        F: Fn(NotifyAction) + Send + Sync + 'static,
    {
        let _ = MANAGER.get_or_init(|| {
            Mutex::new(ManagerState {
                cards: Vec::new(),
                pending: VecDeque::new(),
                target_work_area: None,
                icon_path,
                on_action: Arc::new(on_action),
            })
        });

        let (tx, rx): (Sender<MailNotification>, Receiver<MailNotification>) = mpsc::channel();
        let (tid_tx, tid_rx) = mpsc::channel();

        thread::Builder::new()
            .name("seeyoumail-notify-card".into())
            .spawn(move || {
                let tid = unsafe { GetCurrentThreadId() };
                let _ = tid_tx.send(tid);
                let mut msg: MSG = unsafe { std::mem::zeroed() };
                loop {
                    let ret = unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) };
                    if ret <= 0 {
                        break;
                    }
                    if msg.message == WM_APP_WAKE {
                        while let Ok(notif) = rx.try_recv() {
                            let Some(mgr) = MANAGER.get() else {
                                continue;
                            };
                            let should_spawn = {
                                let mut g = mgr.lock().unwrap();
                                if g.cards.len() < MAX_VISIBLE_CARDS {
                                    true
                                } else {
                                    g.pending.push_back(notif.clone());
                                    false
                                }
                            };
                            if should_spawn {
                                spawn_card(notif);
                            }
                        }
                        continue;
                    }
                    unsafe {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            })
            .ok()?;

        let thread_id = tid_rx.recv().ok()?;
        Some(Self { tx, thread_id })
    }

    pub fn show(&self, notif: &MailNotification) -> Result<()> {
        self.tx
            .send(notif.clone())
            .map_err(|_| PlatformError::Other("notify card thread closed".into()))?;
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_APP_WAKE, 0, 0);
        }
        Ok(())
    }
}
