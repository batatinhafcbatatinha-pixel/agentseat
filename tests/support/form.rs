//! Test helper: a window with real controls (button, edit, checkbox) on its own thread.
use agentseat::geom::Rect;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{UpdateWindow, COLOR_BTNFACE};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{w, PCWSTR};

const ID_BUTTON: usize = 101;

pub struct Form {
    hwnd: isize,
    button: isize,
    edit: isize,
    check: isize,
    clicks: Arc<AtomicU32>,
    thread: Option<JoinHandle<()>>,
}

unsafe extern "system" fn form_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_COMMAND => {
                let id = wp.0 & 0xFFFF;
                let code = (wp.0 >> 16) & 0xFFFF;
                if id == ID_BUTTON && code == BN_CLICKED as usize {
                    let p = GetWindowLongPtrW(h, GWLP_USERDATA) as *const AtomicU32;
                    if !p.is_null() {
                        (*p).fetch_add(1, Ordering::SeqCst);
                    }
                }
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

fn child(parent: HWND, class: PCWSTR, text: &str, style: WINDOW_STYLE, r: (i32, i32, i32, i32), id: usize) -> HWND {
    let t: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            PCWSTR(t.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | style,
            r.0,
            r.1,
            r.2,
            r.3,
            Some(parent),
            Some(HMENU(id as _)),
            None,
            None,
        )
        .unwrap()
    }
}

/// A form: button "Aperte" (20,20 120x30), edit (20,70 300x24), checkbox "Marcar" (20,110 150x24),
/// plus `extra` buttons "Extra N" below them.
pub fn spawn_form(title: &str, rect: Rect, extra: usize) -> Form {
    let (tx, rx) = mpsc::channel();
    let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
    let clicks = Arc::new(AtomicU32::new(0));
    let clicks_ptr = Arc::as_ptr(&clicks) as isize;
    let thread = std::thread::spawn(move || unsafe {
        let inst = GetModuleHandleW(None).unwrap();
        let class = w!("agentseat_form");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(form_proc),
            hInstance: inst.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap(),
            hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH((COLOR_BTNFACE.0 + 1) as _),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let h = CreateWindowExW(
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
        SetWindowLongPtrW(h, GWLP_USERDATA, clicks_ptr);
        let button = child(h, w!("BUTTON"), "Aperte", WINDOW_STYLE(BS_PUSHBUTTON as u32), (20, 20, 120, 30), ID_BUTTON);
        let edit = child(h, w!("EDIT"), "", WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32), (20, 70, 300, 24), 102);
        let check = child(h, w!("BUTTON"), "Marcar", WINDOW_STYLE(BS_AUTOCHECKBOX as u32), (20, 110, 150, 24), 103);
        for i in 0..extra {
            let (col, row) = ((i % 10) as i32, (i / 10) as i32);
            child(h, w!("BUTTON"), &format!("Extra {i}"), WINDOW_STYLE(BS_PUSHBUTTON as u32), (20 + col * 60, 150 + row * 12, 58, 11), 1000 + i);
        }
        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        let _ = UpdateWindow(h);
        tx.send((h.0 as isize, button.0 as isize, edit.0 as isize, check.0 as isize)).unwrap();
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
    let (hwnd, button, edit, check) = rx.recv().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(150));
    Form { hwnd, button, edit, check, clicks, thread: Some(thread) }
}

fn h(v: isize) -> HWND {
    HWND(v as _)
}

impl Form {
    pub fn hwnd(&self) -> isize {
        self.hwnd
    }
    pub fn button_hwnd(&self) -> isize {
        self.button
    }
    pub fn edit_hwnd(&self) -> isize {
        self.edit
    }
    pub fn check_hwnd(&self) -> isize {
        self.check
    }
    pub fn clicks(&self) -> u32 {
        self.clicks.load(Ordering::SeqCst)
    }
    pub fn edit_text(&self) -> String {
        let mut buf = [0u16; 512];
        let n = unsafe { GetWindowTextW(h(self.edit), &mut buf) };
        String::from_utf16_lossy(&buf[..n as usize])
    }
    pub fn checked(&self) -> bool {
        unsafe { SendMessageW(h(self.check), BM_GETCHECK, None, None).0 == 1 }
    }
    /// Destroy the button (from its own thread) to make UIA handles stale.
    pub fn destroy_button(&self) {
        unsafe {
            let _ = PostMessageW(Some(h(self.button)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

impl Drop for Form {
    fn drop(&mut self) {
        unsafe {
            let _ = PostMessageW(Some(h(self.hwnd)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
