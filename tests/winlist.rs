mod support;
use agentseat::geom::Rect;
use agentseat::winlist::{filter, list_windows, window_info, WinInfo};

fn info(title: &str, process: &str, fg: bool) -> WinInfo {
    WinInfo {
        hwnd: 1,
        title: title.into(),
        process: process.into(),
        pid: 1,
        rect: Rect::default(),
        monitor: 1,
        minimized: false,
        foreground: fg,
    }
}

#[test]
fn filter_words_and_accents() {
    let list = vec![
        info("Grand Theft Auto VI", "GTA6.exe", false),
        info("Café com leite", "notepad.exe", false),
        info("YouTube - Chrome", "chrome.exe", true),
    ];
    assert_eq!(filter(&list, "gta").len(), 1);
    assert_eq!(filter(&list, "grand auto")[0].title, "Grand Theft Auto VI");
    assert!(filter(&list, "theft xyz").is_empty());
    assert_eq!(filter(&list, "cafe")[0].title, "Café com leite");
    assert_eq!(filter(&list, "CAFÉ").len(), 1);
    let all = filter(&list, "  ");
    assert_eq!(all.len(), 3);
    assert!(all[0].foreground, "foreground window comes first");
    assert_eq!(all[1].title, "Café com leite", "then by title");
}

#[test]
#[ignore = "desktop"]
fn fixture_is_listed() {
    let fx = support::spawn("agentseat-fixture-A", (255, 0, 0), Rect { x: 100, y: 100, w: 400, h: 300 });
    let found = filter(&list_windows(), "agentseat-fixture-A");
    assert_eq!(found.len(), 1, "{found:?}");
    let w = &found[0];
    assert_eq!(w.hwnd, fx.hwnd());
    assert!((w.rect.w - 400).abs() <= 16, "{:?}", w.rect);
    assert!(w.monitor >= 1);
    assert_eq!(w.pid, std::process::id());
    assert!(w.process.to_lowercase().ends_with(".exe"));
    assert_eq!(window_info(fx.hwnd()).unwrap().title, "agentseat-fixture-A");
}
