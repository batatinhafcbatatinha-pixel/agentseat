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
    hold_foreground();
    post(target, WM_MOUSEMOVE, 0, lp);
    post(target, down, mk, lp);
    post(target, up, 0, lp);
    if double {
        post(target, dbl, mk, lp);
        post(target, up, 0, lp);
    }
    Ok(target.0 as isize)
}

/// A clicked control often calls `SetFocus`, which activates its window and, when the user has
/// been idle past the foreground lock timeout, brings it to the front. Lock foreground changes
/// for a moment while the click is handled (the system also lifts the lock on any user input).
fn hold_foreground() {
    use std::sync::atomic::{AtomicU64, Ordering};
    static UNTIL: AtomicU64 = AtomicU64::new(0);
    let until = crate::capture::now_ms() + 400;
    UNTIL.store(until, Ordering::SeqCst);
    unsafe {
        let _ = LockSetForegroundWindow(LSFW_LOCK);
    }
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(450));
        if UNTIL.load(Ordering::SeqCst) == until {
            unsafe {
                let _ = LockSetForegroundWindow(LSFW_UNLOCK);
            }
        }
    });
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

/// The window that has the keyboard focus inside `top`'s thread, when it is `top` or one of its
/// children (works while `top` is in the background); otherwise `top`.
pub fn focus_target(top: isize) -> isize {
    unsafe {
        let t = hwnd(top);
        let tid = GetWindowThreadProcessId(t, None);
        let mut gi = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        if GetGUIThreadInfo(tid, &mut gi).is_ok() && !gi.hwndFocus.is_invalid() && (gi.hwndFocus == t || IsChild(t, gi.hwndFocus).as_bool()) {
            return gi.hwndFocus.0 as isize;
        }
        top
    }
}
