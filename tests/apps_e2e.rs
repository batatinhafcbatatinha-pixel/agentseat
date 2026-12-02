mod support;
use agentseat::config::Config;
use agentseat::geom::Rect;
use agentseat::mcp::{Session, Tool};
use agentseat::tools::State;
use agentseat::winlist::{frame_rect, hwnd};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};
use support::client::{pipe_for, text, Client};
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetForegroundWindow, GetWindowRect};

/// These tests watch the foreground window: run them one at a time.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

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

fn take(c: &mut Client, h: isize) -> u64 {
    let took = c.call("take", json!({"hwnd": h}));
    assert_eq!(took["isError"], false, "{took}");
    serde_json::from_str::<Value>(&text(&took)).unwrap()["seat"].as_u64().unwrap()
}

/// `[N]` of the first tree line containing `needle`.
fn id_of(tree: &str, needle: &str) -> u64 {
    let line = tree.lines().find(|l| l.contains(needle)).unwrap_or_else(|| panic!("{needle} not in\n{tree}"));
    let s = line.trim_start();
    s[1..s.find(']').unwrap()].parse().unwrap()
}

#[test]
#[ignore = "desktop"]
fn tree_then_invoke() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let f = support::form::spawn_form("agentseat-form-A1", Rect { x: 100, y: 100, w: 420, h: 260 }, 0);
    let mut c = Client::start(&pipe_for("apps1"));
    let seat = take(&mut c, f.hwnd());
    let tree = text(&c.call("ui_tree", json!({"seat": seat})));
    let id = id_of(&tree, "Button \"Aperte\"");
    let r = c.call("ui_act", json!({"seat": seat, "element": id, "action": "invoke"}));
    assert_eq!(r["isError"], false, "{r}");
    assert!(eventually(1000, || f.clicks() == 1), "clicks {}", f.clicks());
    let edit = id_of(&tree, "Edit");
    let r = c.call("type", json!({"seat": seat, "text": "via elemento", "element": edit}));
    assert_eq!(r["isError"], false, "{r}");
    assert!(eventually(1000, || f.edit_text() == "via elemento"), "{:?}", f.edit_text());
}

#[test]
#[ignore = "desktop"]
fn click_and_type() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let f = support::form::spawn_form("agentseat-form-A2", Rect { x: 140, y: 140, w: 420, h: 260 }, 0);
    let fg = unsafe { GetForegroundWindow() };
    let quiet = support::last_input_tick();
    let mut before = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut before);
    }
    let mut c = Client::start(&pipe_for("apps2"));
    let seat = take(&mut c, f.hwnd());
    let fr = frame_rect(hwnd(f.hwnd()));
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(hwnd(f.edit_hwnd()), &mut r);
    }
    let (x, y) = ((r.left + r.right) / 2 - fr.x, (r.top + r.bottom) / 2 - fr.y);
    assert_eq!(c.call("click", json!({"seat": seat, "x": x, "y": y}))["isError"], false);
    // the click gave the edit the focus inside its (background) window
    assert!(eventually(1000, || agentseat::winmsg::focus_target(f.hwnd()) == f.edit_hwnd()));
    assert_eq!(c.call("type", json!({"seat": seat, "text": "testez"}))["isError"], false);
    assert_eq!(c.call("key", json!({"seat": seat, "keys": "backspace"}))["isError"], false);
    assert!(eventually(1000, || f.edit_text() == "teste"), "{:?}", f.edit_text());
    let bad = c.call("key", json!({"seat": seat, "keys": "ctrl+banana"}));
    assert_eq!(bad["isError"], true);
    let out = c.call("click", json!({"seat": seat, "x": 99999, "y": 5}));
    assert!(text(&out).contains("fora da janela"), "{out}");
    let mut after = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut after);
    }
    // the person using the PC may move the mouse or switch windows meanwhile: check only if not
    if support::last_input_tick() == quiet {
        let now = unsafe { GetForegroundWindow() };
        assert_eq!(now, fg, "foreground changed to {:?}", agentseat::winlist::window_info(now.0 as isize).map(|w| (w.title, w.process)));
        assert_eq!((before.x, before.y), (after.x, after.y), "cursor moved");
    }
}

#[test]
#[ignore = "desktop"]
fn refused_while_user_holds() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let f = support::form::spawn_form("agentseat-form-A3", Rect { x: 180, y: 180, w: 420, h: 260 }, 0);
    let st = Arc::new(State::new(Config::default(), None));
    let mut ses = Session { id: 7, ext: Box::new(()) };
    let take = agentseat::tools::Take(st.clone()).call(&mut ses, json!({"hwnd": f.hwnd()}));
    assert!(!take.is_error);
    let seat = st.seats.lock().unwrap().list(7)[0].id;
    let tree = agentseat::tools_app::UiTree(st.clone()).call(&mut ses, json!({"seat": seat}));
    assert!(!tree.is_error);
    st.seats.lock().unwrap().user_input(f.hwnd(), agentseat::capture::now_ms());
    for (tool, args) in [
        (Box::new(agentseat::tools_app::UiAct(st.clone())) as Box<dyn Tool>, json!({"seat": seat, "element": 1, "action": "invoke"})),
        (Box::new(agentseat::tools_app::Click(st.clone())), json!({"seat": seat, "x": 50, "y": 50})),
        (Box::new(agentseat::tools_app::TypeText(st.clone())), json!({"seat": seat, "text": "x"})),
        (Box::new(agentseat::tools_app::Key(st.clone())), json!({"seat": seat, "keys": "enter"})),
    ] {
        let r = tool.call(&mut ses, args);
        assert!(r.is_error, "{} not refused", tool.name());
    }
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(f.clicks(), 0);
    assert_eq!(f.edit_text(), "");
}

#[test]
#[ignore = "desktop"]
fn chromium_windows_point_to_the_game_lane() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let fx = support::spawn_class("agentseat-chromium-A9", (0, 0, 255), Rect { x: 300, y: 300, w: 400, h: 300 }, "Chrome_WidgetWin_1");
    let mut c = Client::start(&pipe_for("apps9"));
    let took = c.call("take", json!({"hwnd": fx.hwnd()}));
    assert!(text(&took).contains("game: true"), "{took}");
    let seat = serde_json::from_str::<serde_json::Value>(&text(&took)).unwrap()["seat"].as_u64().unwrap();
    let click = c.call("click", json!({"seat": seat, "x": 50, "y": 50}));
    assert_eq!(click["isError"], true, "{click}");
    let typed = c.call("type", json!({"seat": seat, "text": "x"}));
    assert!(text(&typed).contains("ATENÇÃO"), "{typed}");
}
