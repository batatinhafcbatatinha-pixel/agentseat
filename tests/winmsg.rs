mod support;
use agentseat::geom::Rect;
use agentseat::winlist::{frame_rect, hwnd};
use agentseat::winmsg::{parse_keys, post_click, post_keys, post_text, Button, KeyStroke};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetForegroundWindow, GetWindowRect};

fn dpi() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

fn eventually(ms: u64, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    f()
}

/// Center of a child window, in frame pixels of `top`.
fn center_in_frame(top: isize, child: isize) -> (i32, i32) {
    let f = frame_rect(hwnd(top));
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(hwnd(child), &mut r);
    }
    ((r.left + r.right) / 2 - f.x, (r.top + r.bottom) / 2 - f.y)
}

#[test]
fn parse_chords() {
    let k = parse_keys("ctrl+s").unwrap();
    assert_eq!(k, vec![KeyStroke { vk: 0x53, ctrl: true, shift: false, alt: false }]);
    let k = parse_keys("shift+tab  tab enter").unwrap();
    assert_eq!(k.len(), 3);
    assert!(k[0].shift && k[0].vk == 0x09 && !k[1].shift);
    assert_eq!(k[2].vk, 0x0D);
    assert_eq!(parse_keys("Alt+F4").unwrap()[0], KeyStroke { vk: 0x73, ctrl: false, shift: false, alt: true });
    assert_eq!(parse_keys("backspace").unwrap()[0].vk, 0x08);
    assert_eq!(parse_keys("7").unwrap()[0].vk, 0x37);
    assert_eq!(parse_keys("pagedown").unwrap()[0].vk, 0x22);
}

#[test]
fn parse_errors() {
    assert_eq!(parse_keys("ctrl+banana"), Err("tecla desconhecida: banana".to_string()));
    assert_eq!(parse_keys("   "), Err("nenhuma tecla".to_string()));
}

#[test]
#[ignore = "desktop"]
fn click_reaches_button() {
    dpi();
    let f = support::form::spawn_form("agentseat-form-W1", Rect { x: 100, y: 100, w: 420, h: 260 }, 0);
    let (x, y) = center_in_frame(f.hwnd(), f.button_hwnd());
    let target = post_click(f.hwnd(), x, y, Button::Left, false).unwrap();
    assert_eq!(target, f.button_hwnd());
    assert!(eventually(1000, || f.clicks() == 1), "clicks {}", f.clicks());
}

#[test]
#[ignore = "desktop"]
fn click_through_user_window() {
    dpi();
    let f = support::form::spawn_form("agentseat-form-W2", Rect { x: 120, y: 120, w: 420, h: 260 }, 0);
    let (x, y) = center_in_frame(f.hwnd(), f.button_hwnd());
    let fr = frame_rect(hwnd(f.hwnd()));
    // a "user" window right on top of the button
    let _cover = support::spawn("agentseat-cover-W2", (0, 255, 0), Rect { x: fr.x + x - 60, y: fr.y + y - 40, w: 120, h: 80 });
    post_click(f.hwnd(), x, y, Button::Left, false).unwrap();
    assert!(eventually(1000, || f.clicks() == 1), "clicks {}", f.clicks());
}

#[test]
#[ignore = "desktop"]
fn type_into_edit() {
    let f = support::form::spawn_form("agentseat-form-W3", Rect { x: 140, y: 140, w: 420, h: 260 }, 0);
    post_text(f.edit_hwnd(), "olá mundo");
    assert!(eventually(1000, || f.edit_text() == "olá mundo"), "{:?}", f.edit_text());
}

#[test]
#[ignore = "desktop"]
fn backspace_key() {
    let f = support::form::spawn_form("agentseat-form-W4", Rect { x: 160, y: 160, w: 420, h: 260 }, 0);
    post_text(f.edit_hwnd(), "abc");
    assert!(eventually(1000, || f.edit_text() == "abc"));
    post_keys(f.edit_hwnd(), &parse_keys("backspace").unwrap());
    assert!(eventually(1000, || f.edit_text() == "ab"), "{:?}", f.edit_text());
}

#[test]
#[ignore = "desktop"]
fn no_focus_or_cursor_change() {
    dpi();
    let fg = unsafe { GetForegroundWindow() };
    let quiet = support::last_input_tick();
    let mut before = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut before);
    }
    let f = support::form::spawn_form("agentseat-form-W5", Rect { x: 180, y: 180, w: 420, h: 260 }, 0);
    let (x, y) = center_in_frame(f.hwnd(), f.button_hwnd());
    post_click(f.hwnd(), x, y, Button::Left, true).unwrap();
    post_text(f.edit_hwnd(), "xyz");
    post_keys(f.edit_hwnd(), &parse_keys("ctrl+a backspace").unwrap());
    std::thread::sleep(Duration::from_millis(200));
    let mut after = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut after);
    }
    if support::last_input_tick() == quiet {
        assert_eq!(unsafe { GetForegroundWindow() }, fg, "foreground changed");
        assert_eq!((before.x, before.y), (after.x, after.y), "cursor moved");
    }
}

#[test]
#[ignore = "desktop"]
fn click_edit_keeps_foreground() {
    dpi();
    let f = support::form::spawn_form("agentseat-form-W6", Rect { x: 200, y: 200, w: 420, h: 260 }, 0);
    let fg = unsafe { GetForegroundWindow() };
    let quiet = support::last_input_tick();
    let (x, y) = center_in_frame(f.hwnd(), f.edit_hwnd());
    agentseat::winmsg::guard_foreground(f.hwnd(), || post_click(f.hwnd(), x, y, Button::Left, false)).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    if support::last_input_tick() == quiet {
        assert_eq!(unsafe { GetForegroundWindow() }, fg, "foreground changed");
    }
}

#[test]
#[ignore = "desktop"]
fn focus_falls_back_to_text_box() {
    // a window shown without activation has no focused control: keys go to its text box
    let f = support::form::spawn_form("agentseat-form-W7", Rect { x: 220, y: 220, w: 420, h: 260 }, 0);
    assert_eq!(agentseat::winmsg::focus_target(f.hwnd()), f.edit_hwnd());
}

#[test]
#[ignore = "desktop"]
fn guard_restores_window_style() {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE};
    let f = support::form::spawn_form("agentseat-form-W8", Rect { x: 240, y: 240, w: 420, h: 260 }, 0);
    let before = unsafe { GetWindowLongPtrW(hwnd(f.hwnd()), GWL_EXSTYLE) };
    // the guard only acts when the front window belongs to another app: here other tests' forms
    // (this same process) may be in front
    let fg = unsafe { GetForegroundWindow() };
    let fg_pid = agentseat::winlist::window_info(fg.0 as isize).map(|w| w.pid);
    let during = agentseat::winmsg::guard_foreground(f.hwnd(), || unsafe { GetWindowLongPtrW(hwnd(f.hwnd()), GWL_EXSTYLE) });
    let after = unsafe { GetWindowLongPtrW(hwnd(f.hwnd()), GWL_EXSTYLE) };
    if fg_pid.is_some_and(|p| p != std::process::id()) {
        assert_ne!(during & WS_EX_NOACTIVATE.0 as isize, 0, "not marked during the action");
    }
    assert_eq!(after, before, "style not restored");
}
