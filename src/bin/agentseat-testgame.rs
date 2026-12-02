//! Test game for agentseat's game lane: a window that reads input the way games do (key polling,
//! raw input, XInput static, dynamic and by ordinal before injection, cursor, focus) and prints what it sees as JSON lines on
//! stdout whenever it changes. Commands on stdin: `setcursor X Y`, `clip`, `steal`, `dyn` (resolve
//! XInput by name now), `quit`. Usage: `agentseat-testgame [x y w h]`.
use std::collections::VecDeque;
use std::io::{BufRead, Write};
use std::sync::mpsc;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{ScreenToClient, UpdateWindow};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetFocus, GetKeyboardState, SetActiveWindow};
use windows::Win32::UI::Input::XboxController::{XInputGetState, XINPUT_STATE};
use windows::Win32::UI::Input::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{s, w};

static mut LOG: Option<Log> = None;

#[derive(Default)]
struct Log {
    raw_keys: VecDeque<String>,
    raw_dx: i32,
    raw_dy: i32,
    raw_buttons: u32,
    msg_keys: VecDeque<String>,
    active: Option<bool>,
}

fn log() -> &'static mut Log {
    #[allow(static_mut_refs)]
    unsafe {
        LOG.get_or_insert_with(Log::default)
    }
}

fn push(q: &mut VecDeque<String>, s: String) {
    q.push_back(s);
    while q.len() > 8 {
        q.pop_front();
    }
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_INPUT => {
                let mut size = 0u32;
                GetRawInputData(HRAWINPUT(lp.0 as _), RID_INPUT, None, &mut size, size_of::<RAWINPUTHEADER>() as u32);
                if size > 0 && size <= 256 {
                    let mut buf = [0u8; 256];
                    let got = GetRawInputData(HRAWINPUT(lp.0 as _), RID_INPUT, Some(buf.as_mut_ptr() as _), &mut size, size_of::<RAWINPUTHEADER>() as u32);
                    if got != u32::MAX && got >= 24 {
                        let ri = &*(buf.as_ptr() as *const RAWINPUT);
                        let l = log();
                        if ri.header.dwType == RIM_TYPEKEYBOARD.0 {
                            let k = ri.data.keyboard;
                            push(&mut l.raw_keys, format!("{}:{}", k.VKey, if k.Flags & 1 != 0 { "up" } else { "down" }));
                        } else if ri.header.dwType == RIM_TYPEMOUSE.0 {
                            let m = ri.data.mouse;
                            l.raw_dx += m.lLastX;
                            l.raw_dy += m.lLastY;
                            l.raw_buttons |= m.Anonymous.Anonymous.usButtonFlags as u32;
                        }
                    }
                }
                DefWindowProcW(h, msg, wp, lp)
            }
            WM_KEYDOWN | WM_KEYUP => {
                push(&mut log().msg_keys, format!("{}:{}", wp.0, if msg == WM_KEYDOWN { "down" } else { "up" }));
                LRESULT(0)
            }
            WM_ACTIVATEAPP => {
                log().active = Some(wp.0 != 0);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(h, msg, wp, lp),
        }
    }
}

type XGet = unsafe extern "system" fn(u32, *mut XINPUT_STATE) -> u32;

fn main() {
    let a: Vec<i32> = std::env::args().skip(1).filter_map(|s| s.parse().ok()).collect();
    let (x, y, wd, ht) = if a.len() == 4 { (a[0], a[1], a[2], a[3]) } else { (100, 100, 640, 480) };
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
        let _ = tx.send("quit".into());
    });
    unsafe {
        let inst = GetModuleHandleW(None).unwrap();
        let class = w!("agentseat_testgame");
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst.into(), lpszClassName: class, ..Default::default() });
        let h = CreateWindowExW(WINDOW_EX_STYLE(0), class, w!("agentseat-testgame"), WS_OVERLAPPEDWINDOW, x, y, wd, ht, None, None, Some(inst.into()), None).unwrap();
        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        let _ = UpdateWindow(h);
        let devs = [
            RAWINPUTDEVICE { usUsagePage: 1, usUsage: 6, dwFlags: RAWINPUTDEVICE_FLAGS(0), hwndTarget: h },
            RAWINPUTDEVICE { usUsagePage: 1, usUsage: 2, dwFlags: RAWINPUTDEVICE_FLAGS(0), hwndTarget: h },
        ];
        RegisterRawInputDevices(&devs, size_of::<RAWINPUTDEVICE>() as u32).unwrap();
        println!("{}", serde_json::json!({"pid": std::process::id(), "hwnd": h.0 as isize}));
        let _ = std::io::stdout().flush();
        let mut dynamic: Option<XGet> = None;
        // like SDL: XInputGetStateEx by ordinal, resolved at start, before any injection
        let xi = LoadLibraryW(w!("xinput1_4.dll")).unwrap();
        let early: Option<XGet> = GetProcAddress(xi, windows::core::PCSTR(100 as _)).map(|f| std::mem::transmute::<_, XGet>(f));
        let mut last = String::new();
        loop {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    return;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            while let Ok(cmd) = rx.try_recv() {
                let p: Vec<&str> = cmd.split_whitespace().collect();
                match p.as_slice() {
                    ["setcursor", x, y] => {
                        let _ = SetCursorPos(x.parse().unwrap_or(0), y.parse().unwrap_or(0));
                    }
                    ["clip"] => {
                        let mut r = RECT::default();
                        let _ = GetWindowRect(h, &mut r);
                        let _ = ClipCursor(Some(&r));
                    }
                    ["steal"] => {
                        let _ = SetForegroundWindow(h);
                        let _ = SetActiveWindow(h);
                        let _ = BringWindowToTop(h);
                    }
                    ["dyn"] => {
                        let m = LoadLibraryW(w!("xinput1_4.dll")).unwrap();
                        dynamic = GetProcAddress(m, s!("XInputGetState")).map(|f| std::mem::transmute::<_, XGet>(f));
                    }
                    ["quit"] => {
                        let _ = DestroyWindow(h);
                    }
                    _ => {}
                }
            }
            let keys: Vec<i32> = (1..256).filter(|&vk| GetAsyncKeyState(vk) as u16 & 0x8000 != 0).collect();
            let mut kb = [0u8; 256];
            let _ = GetKeyboardState(&mut kb);
            let kbs: Vec<usize> = (1..256).filter(|&vk| kb[vk] & 0x80 != 0).collect();
            let mut st = XINPUT_STATE::default();
            let pad_ok = XInputGetState(0, &mut st) == 0;
            let mut dst = XINPUT_STATE::default();
            let dyn_ok = dynamic.map(|f| f(0, &mut dst) == 0);
            let mut est = [0u8; 20];
            let early_ok = early.map(|f| f(0, est.as_mut_ptr() as *mut XINPUT_STATE) == 0);
            let mut c = POINT::default();
            let _ = GetCursorPos(&mut c);
            let _ = ScreenToClient(h, &mut c);
            let l = log();
            let state = serde_json::json!({
                "fg": GetForegroundWindow() == h,
                "focus": GetFocus() == h,
                "active": l.active,
                "keys": keys,
                "kbstate": kbs,
                "raw": l.raw_keys,
                "rawmouse": [l.raw_dx, l.raw_dy, l.raw_buttons],
                "msg": l.msg_keys,
                "pad": if pad_ok { serde_json::json!({"buttons": st.Gamepad.wButtons.0, "lx": st.Gamepad.sThumbLX, "lt": st.Gamepad.bLeftTrigger}) } else { serde_json::Value::Null },
                "dyn": dyn_ok.map(|ok| if ok { dst.Gamepad.wButtons.0 as i64 } else { -1 }),
                "early": early_ok.map(|ok| if ok { u16::from_le_bytes([est[4], est[5]]) as i64 } else { -1 }),
                "cursor": [c.x, c.y],
            })
            .to_string();
            if state != last {
                println!("{state}");
                let _ = std::io::stdout().flush();
                last = state;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}
