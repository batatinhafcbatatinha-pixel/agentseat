//! Input by window messages: delivered to one window's own queue, so the user's cursor, keyboard
//! and foreground window never change. Apps that read the real keyboard state (`GetKeyState`) may
//! ignore modifier shortcuts sent this way; UI Automation is the fallback for those.
use crate::winlist::{frame_rect, hwnd};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Input::KeyboardAndMouse::{MapVirtualKeyW, MAPVK_VK_TO_VSC, VK_CONTROL, VK_MENU, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyStroke {
    pub vk: u16,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

fn vk_of(name: &str) -> Option<u16> {
    let n = name.to_ascii_lowercase();
    let named = match n.as_str() {
        "enter" | "return" => 0x0D,
        "esc" | "escape" => 0x1B,
        "tab" => 0x09,
        "space" | "espaco" | "espaço" => 0x20,
        "backspace" => 0x08,
        "delete" | "del" => 0x2E,
        "insert" | "ins" => 0x2D,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "up" => 0x26,
        "down" => 0x28,
        "left" => 0x25,
        "right" => 0x27,
        _ => 0,
    };
    if named != 0 {
        return Some(named);
    }
    let b = n.as_bytes();
    if b.len() == 1 && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit()) {
        return Some(b[0].to_ascii_uppercase() as u16);
    }
    if let Some(num) = n.strip_prefix('f').and_then(|d| d.parse::<u16>().ok())
        && (1..=24).contains(&num)
    {
        return Some(0x70 + num - 1);
    }
    None
}

/// `"ctrl+s"`, `"shift+tab tab"`, `"alt+f4"`: chords separated by spaces, keys of a chord by `+`.
pub fn parse_keys(spec: &str) -> Result<Vec<KeyStroke>, String> {
    let mut out = Vec::new();
    for chord in spec.split_whitespace() {
        let mut k = KeyStroke { vk: 0, ctrl: false, shift: false, alt: false };
        for part in chord.split('+') {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => k.ctrl = true,
                "shift" => k.shift = true,
                "alt" => k.alt = true,
                _ => k.vk = vk_of(part).ok_or_else(|| format!("tecla desconhecida: {part}"))?,
            }
        }
        if k.vk == 0 {
            return Err(format!("acorde sem tecla: {chord}"));
        }
        out.push(k);
    }
    if out.is_empty() {
        return Err("nenhuma tecla".to_string());
    }
    Ok(out)
}

/// Deepest visible child of `top` containing the screen point (searched inside `top`'s own
/// hierarchy, so a window of the user's on top never takes the click). `top` itself when none.
pub fn child_at(top: isize, screen_x: i32, screen_y: i32) -> isize {
    let mut cur = hwnd(top);
    loop {
        let mut p = POINT { x: screen_x, y: screen_y };
        unsafe {
            let _ = ScreenToClient(cur, &mut p);
        }
        let next = unsafe { ChildWindowFromPointEx(cur, p, CWP_SKIPINVISIBLE | CWP_SKIPTRANSPARENT) };
        if next.is_invalid() || next == cur {
            return cur.0 as isize;
        }
        cur = next;
    }
}

fn lparam_xy(x: i32, y: i32) -> LPARAM {
    LPARAM(((y as u16 as u32) << 16 | (x as u16 as u32)) as isize)
}

fn post(target: HWND, msg: u32, wp: usize, lp: LPARAM) {
    unsafe {
        let _ = PostMessageW(Some(target), msg, WPARAM(wp), lp);
    }
}

/// Click at frame pixel (`fx`, `fy`) of `top`. Returns the window that got it.
pub fn post_click(top: isize, fx: i32, fy: i32, button: Button, double: bool) -> Result<isize, String> {
    let f = frame_rect(hwnd(top));
    if fx < 0 || fy < 0 || fx >= f.w || fy >= f.h {
        return Err(format!("ponto ({fx},{fy}) fora da janela ({}x{})", f.w, f.h));
    }
    let (sx, sy) = (f.x + fx, f.y + fy);
    let target = hwnd(child_at(top, sx, sy));
    let mut p = POINT { x: sx, y: sy };
    unsafe {
        let _ = ScreenToClient(target, &mut p);
    }
    let (down, up, dbl, mk) = match button {
        Button::Left => (WM_LBUTTONDOWN, WM_LBUTTONUP, WM_LBUTTONDBLCLK, 0x0001),
        Button::Right => (WM_RBUTTONDOWN, WM_RBUTTONUP, WM_RBUTTONDBLCLK, 0x0002),
        Button::Middle => (WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MBUTTONDBLCLK, 0x0010),
    };
    let lp = lparam_xy(p.x, p.y);
    post(target, WM_MOUSEMOVE, 0, lp);
    post(target, down, mk, lp);
    post(target, up, 0, lp);
    if double {
        post(target, dbl, mk, lp);
        post(target, up, 0, lp);
    }
    settle(target);
    Ok(target.0 as isize)
}

fn same_app(a: HWND, seat: HWND) -> bool {
    let root = |h: HWND| unsafe { GetAncestor(h, GA_ROOTOWNER) };
    let pid = |h: HWND| {
        let mut p = 0u32;
        unsafe { GetWindowThreadProcessId(h, Some(&mut p)) };
        p
    };
    a == seat || root(a) == root(seat) || pid(a) == pid(seat)
}

/// Gives the seat's window `WS_EX_NOACTIVATE` while it lives and puts its own style back after.
struct NoActivate {
    seat: HWND,
    added: bool,
}

impl NoActivate {
    fn new(seat: HWND) -> NoActivate {
        let ex = unsafe { GetWindowLongPtrW(seat, GWL_EXSTYLE) };
        let flag = WS_EX_NOACTIVATE.0 as isize;
        let added = ex & flag == 0;
        if added {
            unsafe { SetWindowLongPtrW(seat, GWL_EXSTYLE, ex | flag) };
        }
        NoActivate { seat, added }
    }
}

impl Drop for NoActivate {
    fn drop(&mut self) {
        if self.added && unsafe { IsWindow(Some(self.seat)) }.as_bool() {
            let ex = unsafe { GetWindowLongPtrW(self.seat, GWL_EXSTYLE) };
            unsafe { SetWindowLongPtrW(self.seat, GWL_EXSTYLE, ex & !(WS_EX_NOACTIVATE.0 as isize)) };
        }
    }
}

/// Run an action on the seat without taking the person's window away. A pressed control often
/// calls `SetFocus` (and some `Invoke` implementations activate their form), which activates the
/// seat's window: even a brief activation cancels what the person is doing (a drag, a menu).
/// So, while the action runs and its messages are handled (150 ms after it), the seat's window
/// is `WS_EX_NOACTIVATE` (its controls still get the focus inside it) and foreground changes are
/// locked. Only then, the person's own clicks on the seat activate it again, as a takeover needs.
/// If the seat's app still came to the front, the window the person was using gets the
/// foreground back: the only `SetForegroundWindow` call in agentseat, and it only gives it back.
pub fn guard_foreground<T>(seat: isize, action: impl FnOnce() -> T) -> T {
    let seat = hwnd(seat);
    let before = unsafe { GetForegroundWindow() };
    let watch = !before.is_invalid() && !same_app(before, seat);
    let no_activate = watch.then(|| NoActivate::new(seat));
    unsafe {
        let _ = LockSetForegroundWindow(LSFW_LOCK);
    }
    let out = action();
    if watch {
        let end = std::time::Instant::now() + std::time::Duration::from_millis(150);
        while std::time::Instant::now() < end {
            let now = unsafe { GetForegroundWindow() };
            if now != before && !now.is_invalid() && same_app(now, seat) {
                if unsafe { IsWindow(Some(before)) }.as_bool() {
                    unsafe {
                        let _ = LockSetForegroundWindow(LSFW_UNLOCK);
                        let _ = SetForegroundWindow(before);
                    }
                }
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    drop(no_activate);
    unsafe {
        let _ = LockSetForegroundWindow(LSFW_UNLOCK);
    }
    out
}

/// Wait until the target's thread has handled the click: a pressed control (an edit selecting
/// text, a button) captures the mouse and runs its own loop until the button-up, and keys or
/// characters posted meanwhile can be lost. Up to 500 ms.
fn settle(target: HWND) {
    let tid = unsafe { GetWindowThreadProcessId(target, None) };
    let start = std::time::Instant::now();
    std::thread::sleep(std::time::Duration::from_millis(30));
    // a hung app answers nothing: never wait on it longer than the cap
    let _ = unsafe { SendMessageTimeoutW(target, WM_NULL, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 500, None) };
    while start.elapsed() < std::time::Duration::from_millis(500) {
        let mut gi = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        if unsafe { GetGUIThreadInfo(tid, &mut gi) }.is_err() || gi.hwndCapture.is_invalid() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// Type `text` as characters into `target` (`\n` becomes Enter).
pub fn post_text(target: isize, text: &str) {
    let t = hwnd(target);
    for u in text.replace("\r\n", "\n").encode_utf16() {
        let u = if u == b'\n' as u16 { b'\r' as u16 } else { u };
        post(t, WM_CHAR, u as usize, LPARAM(1));
    }
}

fn key_lparam(vk: u16, up: bool, alt: bool) -> LPARAM {
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } & 0xFF;
    let extended = matches!(vk, 0x21..=0x28 | 0x2D | 0x2E) as u32; // nav keys, insert, delete
    let mut v = 1 | scan << 16 | extended << 24;
    if alt {
        v |= 1 << 29;
    }
    if up {
        v |= 1 << 30 | 1 << 31;
    }
    LPARAM(v as i32 as isize)
}

/// Press each chord in `keys` on `target`: modifiers down, key down/up, modifiers up.
pub fn post_keys(target: isize, keys: &[KeyStroke]) {
    let t = hwnd(target);
    for k in keys {
        let (down, up) = if k.alt { (WM_SYSKEYDOWN, WM_SYSKEYUP) } else { (WM_KEYDOWN, WM_KEYUP) };
        let mods: Vec<u16> = [(k.ctrl, VK_CONTROL.0), (k.shift, VK_SHIFT.0), (k.alt, VK_MENU.0)]
            .iter()
            .filter(|(on, _)| *on)
            .map(|(_, vk)| *vk)
            .collect();
        for &m in &mods {
            post(t, down, m as usize, key_lparam(m, false, k.alt));
        }
        post(t, down, k.vk as usize, key_lparam(k.vk, false, k.alt));
        post(t, up, k.vk as usize, key_lparam(k.vk, true, k.alt));
        for &m in mods.iter().rev() {
            post(t, up, m as usize, key_lparam(m, true, k.alt));
        }
    }
}

fn class_of(h: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// The largest visible descendant of `top` whose class is a text box (`Edit`, `RichEdit*`,
/// `RICHEDIT50W`, `RichEditD2DPT`...).
fn text_box(top: HWND) -> Option<HWND> {
    unsafe extern "system" fn cb(h: HWND, data: LPARAM) -> windows::core::BOOL {
        unsafe { (*(data.0 as *mut Vec<HWND>)).push(h) };
        true.into()
    }
    let mut all: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumChildWindows(Some(top), Some(cb), LPARAM(&mut all as *mut _ as isize));
    }
    all.into_iter()
        .filter(|&h| unsafe { IsWindowVisible(h) }.as_bool() && class_of(h).to_ascii_lowercase().contains("edit"))
        .max_by_key(|&h| {
            let mut r = RECT::default();
            unsafe {
                let _ = GetWindowRect(h, &mut r);
            }
            (r.right - r.left) as i64 * (r.bottom - r.top) as i64
        })
}

/// Where keys and text go: the window with the keyboard focus inside `top`'s thread when it is
/// `top` or one of its children (a background window keeps it); else, since a window that was
/// never activated has no focus at all, its largest text box; else `top`.
pub fn focus_target(top: isize) -> isize {
    unsafe {
        let t = hwnd(top);
        let tid = GetWindowThreadProcessId(t, None);
        let mut gi = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        if GetGUIThreadInfo(tid, &mut gi).is_ok() && !gi.hwndFocus.is_invalid() && (gi.hwndFocus == t || IsChild(t, gi.hwndFocus).as_bool()) {
            return gi.hwndFocus.0 as isize;
        }
        text_box(t).map(|h| h.0 as isize).unwrap_or(top)
    }
}
