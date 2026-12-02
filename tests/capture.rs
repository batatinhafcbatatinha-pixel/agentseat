mod support;
use agentseat::capture::Capture;
use agentseat::geom::Rect;
use agentseat::image::Frame;
use std::time::Duration;

fn center(f: &Frame) -> (u8, u8, u8) {
    let (x, y) = (f.w / 2, f.h / 2);
    let i = ((y * f.w + x) * 4) as usize;
    (f.bgra[i + 2], f.bgra[i + 1], f.bgra[i]) // r, g, b
}

fn near(a: (u8, u8, u8), b: (u8, u8, u8)) -> bool {
    a.0.abs_diff(b.0) <= 8 && a.1.abs_diff(b.1) <= 8 && a.2.abs_diff(b.2) <= 8
}

#[test]
#[ignore = "desktop"]
fn captures_fixture_color() {
    let fx = support::spawn("agentseat-fixture-C1", (255, 0, 0), Rect { x: 120, y: 120, w: 400, h: 300 });
    let cap = Capture::start(fx.hwnd(), 15, 4, 10).unwrap();
    let f = cap.wait_newer(0, 2000).expect("a frame");
    assert!(near(center(&f), (255, 0, 0)), "{:?}", center(&f));
}

#[test]
#[ignore = "desktop"]
fn captures_when_covered() {
    let fx = support::spawn("agentseat-fixture-C2", (255, 0, 0), Rect { x: 140, y: 140, w: 400, h: 300 });
    let cap = Capture::start(fx.hwnd(), 15, 4, 10).unwrap();
    let _cover = support::spawn("agentseat-fixture-C2-cover", (0, 255, 0), Rect { x: 100, y: 100, w: 500, h: 400 });
    std::thread::sleep(Duration::from_millis(300));
    fx.fill((255, 0, 0)); // force a repaint while covered
    let f = cap.wait_newer(0, 2000).expect("a frame");
    assert!(near(center(&f), (255, 0, 0)), "{:?}", center(&f));
}

#[test]
#[ignore = "desktop"]
fn sees_change() {
    let fx = support::spawn("agentseat-fixture-C3", (255, 0, 0), Rect { x: 160, y: 160, w: 400, h: 300 });
    let cap = Capture::start(fx.hwnd(), 15, 4, 10).unwrap();
    let first = cap.wait_newer(0, 2000).expect("a frame");
    fx.fill((0, 0, 255));
    let mut t = first.t_ms;
    let deadline = std::time::Instant::now() + Duration::from_millis(1000);
    loop {
        let f = cap.wait_newer(t, 1000).expect("a newer frame");
        if near(center(&f), (0, 0, 255)) {
            break;
        }
        t = f.t_ms;
        assert!(std::time::Instant::now() < deadline, "never turned blue");
    }
}

#[test]
#[ignore = "desktop"]
fn clip_returns_ordered_frames() {
    let fx = support::spawn("agentseat-fixture-C4", (255, 0, 0), Rect { x: 180, y: 180, w: 400, h: 300 });
    let cap = Capture::start(fx.hwnd(), 15, 4, 10).unwrap();
    // a window that does not repaint produces few frames: keep it changing
    for i in 0..20u8 {
        fx.fill((255, i * 10, 0));
        std::thread::sleep(Duration::from_millis(100));
    }
    let clip = cap.clip(2, 4);
    assert_eq!(clip.len(), 4);
    assert!(clip.windows(2).all(|p| p[0].t_ms < p[1].t_ms));
    assert!(clip.iter().all(|f| f.w.max(f.h) <= 960));
}

#[test]
#[ignore = "desktop"]
fn closed_after_window_destroyed() {
    let fx = support::spawn("agentseat-fixture-C5", (255, 0, 0), Rect { x: 200, y: 200, w: 400, h: 300 });
    let cap = Capture::start(fx.hwnd(), 15, 4, 10).unwrap();
    drop(fx);
    let deadline = std::time::Instant::now() + Duration::from_millis(1000);
    while !cap.closed() {
        assert!(std::time::Instant::now() < deadline, "not closed");
        std::thread::sleep(Duration::from_millis(20));
    }
}
