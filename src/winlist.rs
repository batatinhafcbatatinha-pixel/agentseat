//! Top-level windows the AI can pick from, and a name/context query over them.
use crate::geom::Rect;
use serde::Serialize;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PWSTR};

/// Window class of our own border windows; never listed.
pub const BORDER_CLASS: &str = "agentseat_border";

#[derive(Clone, Debug, Serialize)]
pub struct WinInfo {
    pub hwnd: isize,
    pub title: String,
    /// Executable file name, e.g. `notepad.exe`.
    pub process: String,
    pub pid: u32,
    pub rect: Rect,
    /// 1-based index in `EnumDisplayMonitors` order.
    pub monitor: u32,
    pub minimized: bool,
    pub foreground: bool,
}

pub fn hwnd(h: isize) -> HWND {
    HWND(h as *mut core::ffi::c_void)
}

fn class_name(h: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Chromium and Electron windows (Chrome, Edge, Brave, VS Code, Discord, Slack...): they ignore keys sent
/// while not in front, and a click can bring them to the front.
pub fn is_chromium(h: isize) -> bool {
    class_name(hwnd(h)).starts_with("Chrome_WidgetWin")
}

fn title(h: HWND) -> String {
    let mut buf = vec![0u16; 512];
    let n = unsafe { GetWindowTextW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn process_name(pid: u32) -> String {
    unsafe {
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(p);
        if !ok {
            return String::new();
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        full.rsplit(['\\', '/']).next().unwrap_or("").to_string()
    }
}

/// Extended frame bounds (what the user sees, without the invisible resize border), physical pixels.
pub fn frame_rect(h: HWND) -> Rect {
    unsafe {
        let mut rc = RECT::default();
        if DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut rc as *mut _ as _, size_of::<RECT>() as u32)
            .is_err()
        {
            let _ = GetWindowRect(h, &mut rc);
        }
        Rect { x: rc.left, y: rc.top, w: rc.right - rc.left, h: rc.bottom - rc.top }
    }
}

fn monitors() -> Vec<isize> {
    unsafe extern "system" fn cb(m: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        unsafe { (*(data.0 as *mut Vec<isize>)).push(m.0 as isize) };
        true.into()
    }
    let mut v: Vec<isize> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    v
}

fn is_cloaked(h: HWND) -> bool {
    let mut cloaked: u32 = 0;
    unsafe {
        DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as _, 4).is_ok() && cloaked != 0
    }
}

fn build(h: HWND, mons: &[isize], fg: HWND) -> WinInfo {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let m = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST).0 as isize;
        WinInfo {
            hwnd: h.0 as isize,
            title: title(h),
            process: process_name(pid),
            pid,
            rect: frame_rect(h),
            monitor: mons.iter().position(|&x| x == m).map(|i| i as u32 + 1).unwrap_or(1),
            minimized: IsIconic(h).as_bool(),
            foreground: h == fg,
        }
    }
}

fn listable(h: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(h).as_bool() || is_cloaked(h) {
            return false;
        }
        let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        if ex & WS_EX_TOOLWINDOW.0 != 0 {
            return false;
        }
        if GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid()) {
            return false;
        }
        GetWindowTextLengthW(h) > 0 && class_name(h) != BORDER_CLASS
    }
}

/// Visible, titled, non-tool, non-cloaked top-level windows, in z-order (top first).
pub fn list_windows() -> Vec<WinInfo> {
    unsafe extern "system" fn cb(h: HWND, data: LPARAM) -> BOOL {
        unsafe { (*(data.0 as *mut Vec<HWND>)).push(h) };
        true.into()
    }
    let mut hs: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut hs as *mut _ as isize));
    }
    let mons = monitors();
    let fg = unsafe { GetForegroundWindow() };
    hs.into_iter().filter(|&h| listable(h)).map(|h| build(h, &mons, fg)).collect()
}

/// Info for one window, if it still exists.
pub fn window_info(h: isize) -> Option<WinInfo> {
    let w = hwnd(h);
    if !unsafe { IsWindow(Some(w)) }.as_bool() {
        return None;
    }
    Some(build(w, &monitors(), unsafe { GetForegroundWindow() }))
}

pub fn is_listable(h: isize) -> bool {
    let w = hwnd(h);
    unsafe { IsWindow(Some(w)) }.as_bool() && listable(w)
}

fn fold(s: &str) -> String {
    s.chars()
        .flat_map(|c| c.to_lowercase())
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            c => c,
        })
        .collect()
}

/// Every whitespace-separated word of `query` must appear in the title or the process name
/// (case- and accent-insensitive). Foreground first, then by title.
pub fn filter(list: &[WinInfo], query: &str) -> Vec<WinInfo> {
    let words: Vec<String> = query.split_whitespace().map(fold).collect();
    let mut out: Vec<WinInfo> = list
        .iter()
        .filter(|w| {
            let hay = format!("{} {}", fold(&w.title), fold(&w.process));
            words.iter().all(|q| hay.contains(q.as_str()))
        })
        .cloned()
        .collect();
    out.sort_by(|a, b| b.foreground.cmp(&a.foreground).then_with(|| fold(&a.title).cmp(&fold(&b.title))));
    out
}

/// True while `h` is a window.
pub fn is_window(h: isize) -> bool {
    unsafe { IsWindow(Some(hwnd(h))) }.as_bool()
}
