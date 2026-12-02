mod support;
use agentseat::config::BorderLevel;
use agentseat::geom::Rect;
use agentseat::overlay::Overlay;
use agentseat::winlist::{frame_rect, hwnd};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, GetClassNameW, GetForegroundWindow, WindowFromPoint, GA_ROOT};

fn dpi() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

fn grown(r: Rect, t: i32) -> Rect {
    Rect { x: r.x - t, y: r.y - t, w: r.w + 2 * t, h: r.h + 2 * t }
}

/// Wait until `f` holds (up to `ms`).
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

#[test]
#[ignore = "desktop"]
fn border_surrounds_target() {
    dpi();
    let fx = support::spawn("agentseat-fixture-O1", (255, 0, 0), Rect { x: 200, y: 200, w: 400, h: 300 });
    let ov = Overlay::start().unwrap();
    ov.set_style((255, 140, 0), BorderLevel::Normal);
    ov.set_targets(vec![fx.hwnd()]);
    // compare with the window's current frame each time: the open animation changes it for a moment
    let want = || vec![(fx.hwnd(), grown(frame_rect(hwnd(fx.hwnd())), 4))];
    assert!(eventually(500, || ov.borders() == want()), "{:?} vs {:?}", ov.borders(), want());
}

#[test]
#[ignore = "desktop"]
fn border_follows_move() {
    dpi();
    let fx = support::spawn("agentseat-fixture-O2", (255, 0, 0), Rect { x: 220, y: 220, w: 400, h: 300 });
    let ov = Overlay::start().unwrap();
    ov.set_style((255, 140, 0), BorderLevel::Normal);
    ov.set_targets(vec![fx.hwnd()]);
    assert!(eventually(500, || ov.borders().len() == 1));
    fx.move_to(600, 300);
    let t0 = Instant::now();
    assert!(
        eventually(1000, || ov.borders() == vec![(fx.hwnd(), grown(frame_rect(hwnd(fx.hwnd())), 4))]),
        "{:?}",
        ov.borders()
    );
    assert!(t0.elapsed() <= Duration::from_millis(100), "took {:?}", t0.elapsed());
}

#[test]
#[ignore = "desktop"]
fn border_inside_when_snapped_to_the_edge() {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        let _ = GetMonitorInfoW(MonitorFromPoint(windows::Win32::Foundation::POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY), &mut mi);
    }
    let w = mi.rcWork;
    // a window filling the top-left corner of the work area: no room outside on the left and top
    let fx = support::spawn("agentseat-fixture-O6", (255, 0, 0), Rect { x: w.left, y: w.top, w: 400, h: 300 });
    let ov = Overlay::start().unwrap();
    ov.set_targets(vec![fx.hwnd()]);
    let want = || vec![(fx.hwnd(), frame_rect(hwnd(fx.hwnd())))];
    assert!(eventually(500, || ov.borders() == want()), "{:?} vs {:?}", ov.borders(), want());
}

#[test]
#[ignore = "desktop"]
fn off_has_no_border() {
    dpi();
    let fx = support::spawn("agentseat-fixture-O3", (255, 0, 0), Rect { x: 240, y: 240, w: 400, h: 300 });
    let ov = Overlay::start().unwrap();
    ov.set_style((255, 140, 0), BorderLevel::Normal);
    ov.set_targets(vec![fx.hwnd()]);
    assert!(eventually(500, || ov.borders().len() == 1), "a border first");
    ov.set_style((255, 140, 0), BorderLevel::Off);
    assert!(eventually(500, || ov.borders().is_empty()), "then gone with level off");
}

#[test]
#[ignore = "desktop"]
fn border_never_takes_focus() {
    dpi();
    let fx = support::spawn("agentseat-fixture-O4", (255, 0, 0), Rect { x: 260, y: 260, w: 400, h: 300 });
    let before = unsafe { GetForegroundWindow() };
    let ov = Overlay::start().unwrap();
    ov.set_style((255, 140, 0), BorderLevel::Forte);
    ov.set_targets(vec![fx.hwnd()]);
    ov.pulse(fx.hwnd());
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(unsafe { GetForegroundWindow() }, before);
}

#[test]
#[ignore = "desktop"]
fn clicks_pass_through() {
    dpi();
    let fx = support::spawn("agentseat-fixture-O5", (255, 0, 0), Rect { x: 280, y: 280, w: 400, h: 300 });
    let ov = Overlay::start().unwrap();
    ov.set_style((255, 140, 0), BorderLevel::Forte);
    ov.set_targets(vec![fx.hwnd()]);
    assert!(eventually(500, || ov.borders().len() == 1));
    let (_, r) = ov.borders()[0];
    let p = POINT { x: r.x + 2, y: r.y + r.h / 2 }; // inside the left border strip
    let under = unsafe { GetAncestor(WindowFromPoint(p), GA_ROOT) };
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(under, &mut buf) };
    // a real window gets the click: our fixture (its invisible resize margin lies under the strip),
    // another test's fixture, or a window of the person using the PC; never the border
    let class = String::from_utf16_lossy(&buf[..n as usize]);
    assert_ne!(class, agentseat::winlist::BORDER_CLASS);
    assert!(!under.is_invalid() && under != unsafe { windows::Win32::UI::WindowsAndMessaging::GetDesktopWindow() }, "{class}");
}
