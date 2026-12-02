//! Test helper: a solid-color top-level window on its own thread.
#![allow(dead_code)]
pub mod client;
pub mod form;
pub mod testgame;
use agentseat::geom::Rect;
use std::sync::mpsc;

use std::thread::JoinHandle;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

const WM_APP_FILL: u32 = WM_APP + 1;

pub struct Fixture {
    hwnd: isize,
    thread: Option<JoinHandle<()>>,
}

fn colorref(rgb: (u8, u8, u8)) -> u32 {
    rgb.0 as u32 | (rgb.1 as u32) << 8 | (rgb.2 as u32) << 16
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let c = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as u32;
                let brush = CreateSolidBrush(COLORREF(c));
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                FillRect(hdc, &rc, brush);
                let _ = DeleteObject(brush.into());
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_APP_FILL => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, wp.0 as isize);
                let _ = InvalidateRect(Some(hwnd), None, true);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

pub fn spawn(title: &str, rgb: (u8, u8, u8), rect: Rect) -> Fixture {
    spawn_class(title, rgb, rect, "agentseat_fixture")
}

/// A fixture window of window class `class` (e.g. one that looks like Chromium's).
pub fn spawn_class(title: &str, rgb: (u8, u8, u8), rect: Rect, class: &str) -> Fixture {
    let (tx, rx) = mpsc::channel();
    let class_w: Vec<u16> = class.encode_utf16().chain([0]).collect();
    let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
    let color = colorref(rgb);
    let thread = std::thread::spawn(move || unsafe {
        let inst = GetModuleHandleW(None).unwrap();
        let class = PCWSTR(class_w.as_ptr());
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: inst.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap(),
            ..Default::default()
        };
        RegisterClassW(&wc); // fails harmlessly if already registered
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW,
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            None,
            None,
            Some(inst.into()),
            None,
        )
        .unwrap();
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, color as isize);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = UpdateWindow(hwnd);
        tx.send(hwnd.0 as isize).unwrap();
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
    let hwnd = rx.recv().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(150));
    Fixture { hwnd, thread: Some(thread) }
}

impl Fixture {
    pub fn hwnd(&self) -> isize {
        self.hwnd
    }
    pub fn fill(&self, rgb: (u8, u8, u8)) {
        unsafe {
            let _ = PostMessageW(Some(HWND(self.hwnd as _)), WM_APP_FILL, WPARAM(colorref(rgb) as usize), LPARAM(0));
        }
    }
    pub fn move_to(&self, x: i32, y: i32) {
        unsafe {
            let _ = SetWindowPos(HWND(self.hwnd as _), None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        unsafe {
            let _ = PostMessageW(Some(HWND(self.hwnd as _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Tick of the last real user input (mouse/keyboard). Posted messages do not change it, so if it
/// is unchanged across a test the person did not touch anything and cursor checks are meaningful.
pub fn last_input_tick() -> u32 {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut li = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    unsafe {
        let _ = GetLastInputInfo(&mut li);
    }
    li.dwTime
}
