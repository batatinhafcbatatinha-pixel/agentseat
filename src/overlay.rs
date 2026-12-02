//! A simple colored border around each seat. Click-through, never activated, kept just above its window.
use crate::config::BorderLevel;
use crate::geom::Rect;
use crate::winlist::{frame_rect, hwnd, BORDER_CLASS};
use anyhow::{anyhow, Result};
use std::collections::HashMap;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

/// How often the borders are re-synced with their windows.
const TICK_MS: u32 = 30;
const PULSE_MS: u64 = 300;

enum Cmd {
    Targets(Vec<isize>),
    Style((u8, u8, u8), BorderLevel),
    Pulse(isize),
}

pub struct Overlay {
    tx: Sender<Cmd>,
    thread_id: u32,
    drawn: Arc<Mutex<Vec<(isize, Rect)>>>,
}

struct Border {
    wnd: HWND,
    rect: Option<Rect>,
    above: isize,
    color: u32,
}

struct Ui {
    targets: Vec<isize>,
    color: (u8, u8, u8),
    level: BorderLevel,
    borders: HashMap<isize, Border>,
    pulse_until: HashMap<isize, Instant>,
    drawn: Arc<Mutex<Vec<(isize, Rect)>>>,
}

fn colorref((r, g, b): (u8, u8, u8)) -> u32 {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

fn brighter((r, g, b): (u8, u8, u8)) -> (u8, u8, u8) {
    let up = |c: u8| c + (255 - c) / 2;
    (up(r), up(g), up(b))
}

unsafe extern "system" fn border_proc(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_ERASEBKGND => {
                let c = GetWindowLongPtrW(w, GWLP_USERDATA) as u32;
                let brush = CreateSolidBrush(COLORREF(c));
                let mut rc = RECT::default();
                let _ = GetClientRect(w, &mut rc);
                FillRect(HDC(wp.0 as _), &rc, brush);
                let _ = DeleteObject(brush.into());
                LRESULT(1)
            }
            _ => DefWindowProcW(w, msg, wp, lp),
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn visible_target(t: HWND) -> bool {
    unsafe {
        let mut cloaked = 0u32;
        let is_cloaked = DwmGetWindowAttribute(t, DWMWA_CLOAKED, &mut cloaked as *mut _ as _, 4).is_ok() && cloaked != 0;
        IsWindow(Some(t)).as_bool() && IsWindowVisible(t).as_bool() && !IsIconic(t).as_bool() && !is_cloaked
    }
}

impl Ui {
    fn create(&self, color: u32) -> Option<HWND> {
        unsafe {
            let class = wide(BORDER_CLASS);
            let inst = GetModuleHandleW(None).ok()?;
            let w = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                PCWSTR(class.as_ptr()),
                PCWSTR(wide("agentseat").as_ptr()),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(inst.into()),
                None,
            )
            .ok()?;
            let _ = SetLayeredWindowAttributes(w, COLORREF(0), 255, LWA_ALPHA);
            SetWindowLongPtrW(w, GWLP_USERDATA, color as isize);
            Some(w)
        }
    }

    fn sync(&mut self) {
        let now = Instant::now();
        self.pulse_until.retain(|_, until| *until > now);
        let thickness = self.level.thickness();
        // drop borders of windows that are no longer targets (or all, when off)
        let keep: Vec<isize> = if thickness == 0 { vec![] } else { self.targets.clone() };
        self.borders.retain(|t, b| {
            let stay = keep.contains(t);
            if !stay {
                unsafe {
                    let _ = DestroyWindow(b.wnd);
                }
            }
            stay
        });
        let mut drawn = Vec::new();
        for &t in &keep {
            let target = hwnd(t);
            let color = colorref(if self.pulse_until.contains_key(&t) { brighter(self.color) } else { self.color });
            if !self.borders.contains_key(&t) {
                let Some(w) = self.create(color) else { continue };
                self.borders.insert(t, Border { wnd: w, rect: None, above: 0, color });
            }
            let b = self.borders.get_mut(&t).unwrap();
            if !visible_target(target) {
                if b.rect.take().is_some() {
                    unsafe {
                        let _ = ShowWindow(b.wnd, SW_HIDE);
                    }
                }
                continue;
            }
            let f = frame_rect(target);
            let mut outer = Rect { x: f.x - thickness, y: f.y - thickness, w: f.w + 2 * thickness, h: f.h + 2 * thickness };
            // a window snapped to a screen edge or half has no room around it: the border would be off
            // screen, under the taskbar or under the window beside it. Then it is drawn inside the frame.
            let work = work_area(target);
            if outer.x < work.left || outer.y < work.top || outer.x + outer.w > work.right || outer.y + outer.h > work.bottom {
                outer = f;
            }
            // the window just above the target (skipping our own border), so the border sits right on top of it
            let mut prev = unsafe { GetWindow(target, GW_HWNDPREV) }.unwrap_or_default();
            if prev == b.wnd {
                prev = unsafe { GetWindow(b.wnd, GW_HWNDPREV) }.unwrap_or_default();
            }
            let moved = b.rect != Some(outer);
            let reordered = b.above != prev.0 as isize;
            if b.color != color {
                b.color = color;
                unsafe {
                    SetWindowLongPtrW(b.wnd, GWLP_USERDATA, color as isize);
                    let _ = InvalidateRect(Some(b.wnd), None, true);
                }
            }
            if moved || reordered {
                unsafe {
                    if moved {
                        // the region is relative to the window: everything minus the inner hole
                        let o = CreateRectRgn(0, 0, outer.w, outer.h);
                        let i = CreateRectRgn(thickness, thickness, outer.w - thickness, outer.h - thickness);
                        CombineRgn(Some(o), Some(o), Some(i), RGN_DIFF);
                        let _ = DeleteObject(i.into());
                        SetWindowRgn(b.wnd, Some(o), true); // the system owns `o` now
                    }
                    let after = if prev.is_invalid() { HWND_TOP } else { prev };
                    let _ = SetWindowPos(
                        b.wnd,
                        Some(after),
                        outer.x,
                        outer.y,
                        outer.w,
                        outer.h,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOOWNERZORDER,
                    );
                }
                b.rect = Some(outer);
                b.above = prev.0 as isize;
            }
            drawn.push((t, outer));
        }
        *self.drawn.lock().unwrap() = drawn;
    }
}

/// The work area (screen minus taskbar) of the monitor showing `h`.
fn work_area(h: HWND) -> RECT {
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        let _ = GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi);
    }
    mi.rcWork
}

impl Overlay {
    /// Start the overlay's UI thread (no borders until `set_targets`).
    pub fn start() -> Result<Overlay> {
        let (tx, rx) = channel::<Cmd>();
        let (ready_tx, ready_rx) = channel::<std::result::Result<u32, String>>();
        let drawn = Arc::new(Mutex::new(Vec::new()));
        let drawn_ui = drawn.clone();
        std::thread::spawn(move || unsafe {
            let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let class = wide(BORDER_CLASS);
            let Ok(inst) = GetModuleHandleW(None) else {
                let _ = ready_tx.send(Err("GetModuleHandleW".into()));
                return;
            };
            let wc = WNDCLASSW {
                lpfnWndProc: Some(border_proc),
                hInstance: inst.into(),
                lpszClassName: PCWSTR(class.as_ptr()),
                ..Default::default()
            };
            RegisterClassW(&wc); // already registered by an earlier Overlay in this process: fine
            let timer = SetTimer(None, 0, TICK_MS, None);
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE); // make sure the thread has a queue
            let _ = ready_tx.send(Ok(GetCurrentThreadId()));
            let mut ui = Ui {
                targets: vec![],
                color: (255, 140, 0),
                level: BorderLevel::Normal,
                borders: HashMap::new(),
                pulse_until: HashMap::new(),
                drawn: drawn_ui,
            };
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                if msg.message == WM_TIMER && msg.hwnd.is_invalid() || msg.message == WM_APP {
                    while let Ok(cmd) = rx.try_recv() {
                        match cmd {
                            Cmd::Targets(t) => ui.targets = t,
                            Cmd::Style(c, l) => {
                                ui.color = c;
                                ui.level = l;
                            }
                            Cmd::Pulse(t) => {
                                if ui.level == BorderLevel::Forte {
                                    ui.pulse_until.insert(t, Instant::now() + Duration::from_millis(PULSE_MS));
                                }
                            }
                        }
                    }
                    ui.sync();
                    continue;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = KillTimer(None, timer);
            ui.targets.clear();
            ui.sync();
        });
        let thread_id = ready_rx.recv().map_err(|e| anyhow!("{e}"))?.map_err(|e| anyhow!(e))?;
        Ok(Overlay { tx, thread_id, drawn })
    }

    fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd);
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_APP, WPARAM(0), LPARAM(0));
        }
    }

    pub fn set_targets(&self, hwnds: Vec<isize>) {
        self.send(Cmd::Targets(hwnds));
    }

    pub fn set_style(&self, color: (u8, u8, u8), level: BorderLevel) {
        self.send(Cmd::Style(color, level));
    }

    /// Level `forte` only: the border is brighter for 300 ms.
    pub fn pulse(&self, hwnd: isize) {
        self.send(Cmd::Pulse(hwnd));
    }

    /// Outer rect currently drawn per target.
    pub fn borders(&self) -> Vec<(isize, Rect)> {
        self.drawn.lock().unwrap().clone()
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}
