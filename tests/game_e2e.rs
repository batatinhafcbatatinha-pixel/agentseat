mod support;
use serde_json::{json, Value};
use support::client::{pipe_for, text, Client};
use support::testgame::{has, TestGame};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

fn take_game(c: &mut Client, h: isize) -> u64 {
    let took = c.call("take", json!({"hwnd": h, "game": true}));
    assert_eq!(took["isError"], false, "{took}");
    serde_json::from_str::<Value>(&text(&took)).unwrap()["seat"].as_u64().unwrap()
}

#[test]
#[ignore = "desktop"]
fn play_through_tools() {
    let g = TestGame::start(200, 200);
    let mut c = Client::start(&pipe_for("game1"));
    let seat = take_game(&mut c, g.hwnd);
    g.until("focus spoofed", |s| s["fg"] == true);
    assert_eq!(c.call("press", json!({"seat": seat, "keys": "a"}))["isError"], false);
    g.until("press a", |s| s["raw"].to_string().contains("65:up") && s["msg"].to_string().contains("65:down"));
    assert_eq!(c.call("key_down", json!({"seat": seat, "key": "w"}))["isError"], false);
    g.until("w held", |s| has(s, "keys", 0x57));
    assert_eq!(c.call("pad", json!({"seat": seat, "buttons": ["a", "start"], "lx": 0.5}))["isError"], false);
    g.until("pad", |s| s["pad"]["buttons"] == 0x1010 && s["pad"]["lx"] == 16383);
    let r = c.call("mouse", json!({"seat": seat, "action": "click", "dx": 7, "dy": 3}));
    assert_eq!(r["isError"], false, "{r}");
    g.until("mouse", |s| s["rawmouse"][0] == 7 && s["rawmouse"][2].as_i64().unwrap() & 3 == 3);
    assert_eq!(c.call("release_all", json!({"seat": seat}))["isError"], false);
    g.until("all up", |s| !has(s, "keys", 0x57) && s["pad"]["buttons"] == 0);
    // releasing the seat hands the game back
    assert_eq!(c.call("release", json!({"seat": seat}))["isError"], false);
    g.until("real focus again", |s| s["fg"] == false);
}

#[test]
#[ignore = "desktop"]
fn launch_on_the_left() {
    let fg = unsafe { GetForegroundWindow() };
    let quiet = support::last_input_tick();
    let mut c = Client::start(&pipe_for("game2"));
    let r = c.call("launch", json!({"exe": env!("CARGO_BIN_EXE_agentseat-testgame"), "area": "left"}));
    assert_eq!(r["isError"], false, "{r}");
    let v: Value = serde_json::from_str(&text(&r)).unwrap();
    let seat = v["seat"].as_u64().unwrap();
    let pid = v["pid"].as_u64().unwrap();
    let rect: Value = serde_json::from_str(&text(&c.call("place", json!({"seat": seat, "area": "left"})))).unwrap();
    // room for the border (outside the window, 4 px at the default level) inside the left half
    let x = rect["rect"]["x"].as_i64().unwrap();
    let y = rect["rect"]["y"].as_i64().unwrap();
    assert!((3..=5).contains(&x) && (3..=5).contains(&y), "{rect}");
    assert_eq!(c.call("press", json!({"seat": seat, "keys": "space"}))["isError"], false);
    let not_game = c.call("press", json!({"seat": 999, "keys": "space"}));
    assert_eq!(not_game["isError"], true);
    if support::last_input_tick() == quiet {
        assert_eq!(unsafe { GetForegroundWindow() }, fg, "launch took the front");
    }
    std::process::Command::new("taskkill").args(["/F", "/PID", &pid.to_string()]).output().unwrap();
}
