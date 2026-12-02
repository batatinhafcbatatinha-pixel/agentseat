use agentseat::userinput::{classify_mouse, counts_mouse, start_watcher, InputSignal};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::CreateSolidBrush;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

#[test]
fn classify_mouse_messages() {
    for msg in [
        WM_LBUTTONDOWN,
        WM_LBUTTONUP,
        WM_RBUTTONDOWN,
        WM_RBUTTONUP,
        WM_MBUTTONDOWN,
        WM_MBUTTONUP,
        WM_MOUSEWHEEL,
        WM_MOUSEHWHEEL,
    ] {
        assert!(classify_mouse(msg), "msg {msg:#x} should count");
    }
    for msg in [WM_KEYDOWN, WM_PAINT, WM_NCMOUSEMOVE, WM_MOUSEMOVE, 0] {
        assert!(!classify_mouse(msg), "msg {msg:#x} should not count");
    }
    // the cursor merely passing over the AI's window is not taking it over; dragging in it is
    assert!(!counts_mouse(WM_MOUSEMOVE, false));
    assert!(counts_mouse(WM_MOUSEMOVE, true));
    assert!(counts_mouse(WM_LBUTTONDOWN, false));
}

extern "system" fn red_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if m == WM_DESTROY {
        unsafe { PostQuitMessage(0) };
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(h, m, w, l) }
}

/// Opens a red 400x300 window on its own thread; returns its hwnd.
fn red_window() -> isize {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || unsafe {
        let inst = GetModuleHandleW(None).unwrap();
        let class = WNDCLASSW {
            lpfnWndProc: Some(red_proc),
            hInstance: inst.into(),
            lpszClassName: w!("agentseat_userinput_test"),
            hbrBackground: CreateSolidBrush(COLORREF(0x0000FF)),
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("agentseat_userinput_test"),
            w!("agentseat-fixture-userinput"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            200,
            200,
            400,
            300,
            None,
            None,
            Some(inst.into()),
            None,
        )
        .unwrap();
        tx.send(hwnd.0 as isize).unwrap();
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).into() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
    rx.recv().unwrap()
}

#[test]
#[ignore = "desktop-manual"]
fn manual_click_on_fixture() {
    let target = red_window();
    let (tx, rx) = mpsc::channel();
    start_watcher(tx).unwrap();
    println!("clique na janela vermelha em 10 s");
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut seen = false;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(InputSignal::UserInput { hwnd, .. }) if hwnd == target => {
                seen = true;
                break;
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    unsafe {
        let _ = PostMessageW(Some(HWND(target as _)), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    assert!(seen, "nenhum input do usuário na janela vermelha");
}
