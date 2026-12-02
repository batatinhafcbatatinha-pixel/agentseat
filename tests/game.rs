//! Game lane against the test game (src/bin/agentseat-testgame.rs), in-process: inject the DLL,
//! drive the virtual input, read what the game saw.
mod support;
use agentseat::game::{anticheat_reason, inject, inject_with, MouseButton};
use support::testgame::{has, TestGame};
use std::time::Duration;
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetForegroundWindow};

fn cursor() -> (i32, i32) {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

#[test]
fn anticheat_detects() {
    let none = anticheat_reason(&["game.exe".into(), "d3d11.dll".into(), "interface-ui.dll".into()], &["data.pak".into()]);
    assert_eq!(none, None);
    let r = anticheat_reason(&["game.exe".into()], &["EasyAntiCheat_EOS_Setup.exe".into()]).unwrap();
    assert!(r.contains("EasyAntiCheat"), "{r}");
    assert!(anticheat_reason(&["BEClient_x64.dll".into()], &[]).unwrap().contains("BattlEye"));
    assert!(anticheat_reason(&[], &["vgk.sys".into()]).unwrap().contains("Vanguard"));
    assert!(anticheat_reason(&[], &["ACE-Base64.dll".into()]).unwrap().contains("ACE"));
}

#[test]
#[ignore = "desktop"]
fn focus_keys_and_raw_input() {
    let g = TestGame::start(60, 60);
    let link = inject(g.hwnd).unwrap();
    assert!(link.patched.load(std::sync::atomic::Ordering::SeqCst) > 0);
    assert_eq!(link.raw_registered.load(std::sync::atomic::Ordering::SeqCst), 3, "raw kb+mouse seen");
    link.set_active(true);
    g.until("focus spoofed", |s| s["fg"] == true && s["focus"] == true && s["active"] == true);
    link.key(0x41, true); // A
    g.until("A down everywhere", |s| has(s, "keys", 0x41) && has(s, "kbstate", 0x41) && s["raw"].to_string().contains("65:down") && s["msg"].to_string().contains("65:down"));
    link.key(0x41, false);
    g.until("A up", |s| !has(s, "keys", 0x41) && s["raw"].to_string().contains("65:up"));
    link.mouse_move(10, -4, true);
    link.mouse_button(MouseButton::Left, true);
    g.until("raw mouse", |s| s["rawmouse"][0] == 10 && s["rawmouse"][1] == -4 && s["rawmouse"][2].as_i64().unwrap() & 1 == 1 && has(s, "keys", 1));
    link.release_all();
    g.until("released", |s| !has(s, "keys", 1));
}

#[test]
#[ignore = "desktop"]
fn xinput_static_and_dynamic() {
    let mut g = TestGame::start(90, 90);
    let link = inject(g.hwnd).unwrap();
    link.set_active(true);
    g.cmd("dyn"); // resolved by name after the DLL is in
    link.pad(0x1000, 0, 0, 12000, 0, 0, 0); // A
    // "early": XInputGetStateEx by ordinal, resolved before the DLL arrived (SDL does this)
    g.until("pad", |s| s["pad"]["buttons"] == 0x1000 && s["pad"]["lx"] == 12000 && s["dyn"] == 0x1000 && s["early"] == 0x1000);
    link.set_active(false);
    g.until("pad back to real", |s| s["pad"]["buttons"] != 0x1000 && s["dyn"] != 0x1000 && s["early"] != 0x1000);
}

#[test]
#[ignore = "desktop"]
fn cursor_virtual_real_untouched() {
    let mut g = TestGame::start(120, 120);
    let link = inject(g.hwnd).unwrap();
    link.set_active(true);
    let before = cursor();
    let fg = unsafe { GetForegroundWindow() };
    link.mouse_move(200, 150, false);
    g.until("virtual cursor", |s| s["cursor"][0] == 200 && s["cursor"][1] == 150);
    g.cmd("setcursor 5 5"); // mouse-look style re-centering, in screen pixels
    g.cmd("clip");
    g.cmd("steal");
    std::thread::sleep(Duration::from_millis(300));
    g.until("game moved its own cursor", |s| s["cursor"][0] != 200);
    let after = cursor();
    // the person's cursor: never moved to (5,5) nor clipped into the game; front window unchanged
    assert_ne!(after, (5, 5));
    if after == before {
        assert_eq!(unsafe { GetForegroundWindow() }, fg, "game took the front");
    }
}

#[test]
#[ignore = "desktop"]
fn passthrough_when_inactive() {
    let g = TestGame::start(150, 150);
    let link = inject(g.hwnd).unwrap();
    link.set_active(true);
    link.key(0x42, true);
    g.until("B down", |s| has(s, "keys", 0x42));
    link.set_active(false); // the person took the game: virtual keys released, real input passes
    g.until("B released, real focus", |s| !has(s, "keys", 0x42) && s["fg"] == false);
    // a second take reuses the DLL already inside
    let again = inject(g.hwnd).unwrap();
    again.set_active(true);
    g.until("focus again", |s| s["fg"] == true);
}

#[test]
#[ignore = "desktop"]
fn anticheat_refused_unless_allowed() {
    // the test game copied next to an anti-cheat installer, as a real game folder would have it
    let dir = std::env::temp_dir().join(format!("agentseat-ac-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("game.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_agentseat-testgame"), &exe).unwrap();
    std::fs::write(dir.join("EasyAntiCheat_EOS_Setup.exe"), b"").unwrap();
    let g = TestGame::start_exe(exe.to_str().unwrap(), 180, 180);
    let refused = inject(g.hwnd).err().expect("refused by default");
    assert!(refused.contains("EasyAntiCheat") && refused.contains("allow_anticheat"), "{refused}");
    let (link, warning) = inject_with(g.hwnd, true).unwrap();
    assert!(warning.unwrap().contains("EasyAntiCheat"));
    link.set_active(true);
    g.until("entered anyway", |s| s["fg"] == true);
    drop(link);
    drop(g);
    std::thread::sleep(Duration::from_millis(300));
    let _ = std::fs::remove_dir_all(&dir);
}
