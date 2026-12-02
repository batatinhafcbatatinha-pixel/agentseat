//! Watches the user's real mouse and keyboard so the AI can step aside, and listens for the
//! global stop hotkey (Ctrl+Alt+Pause).
//!
//! Observe only: the low-level hooks always pass every event on with `CallNextHookEx`, never
//! swallow or alter it, and nothing here sends input.
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::mpsc::{self, Sender};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, VK_PAUSE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetAncestor, GetForegroundWindow, GetMessageW, PostQuitMessage,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, WindowFromPoint, GA_ROOT, HC_ACTION,
    KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, WH_KEYBOARD_LL, WH_MOUSE_LL,
    WM_HOTKEY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN,
};

/// What the watcher reports.
#[derive(Clone, Debug, PartialEq)]
pub enum InputSignal {
    /// Real (non-injected) user input aimed at `hwnd` (a root window).
    UserInput { hwnd: isize, t_ms: u64 },
    /// Ctrl+Alt+Pause was pressed.
    StopHotkey,
}

/// Mouse moves are reported at most once per this many ms per window.
const MOVE_THROTTLE_MS: u64 = 100;
const HOTKEY_ID: i32 = 0x5EA7;

/// Which low-level mouse messages count as user activity. A bare move does not: the cursor passing
/// over (or resting on) the AI's window on its way somewhere is not taking it over. A move with a
/// button held (a drag) does, see `counts_mouse`.
pub fn classify_mouse(msg: u32) -> bool {
    matches!(
        msg,
        WM_LBUTTONDOWN
            | WM_LBUTTONUP
            | WM_RBUTTONDOWN
            | WM_RBUTTONUP
            | WM_MBUTTONDOWN
            | WM_MBUTTONUP
            | WM_MOUSEWHEEL
            | WM_MOUSEHWHEEL
    )
}

use crate::capture::now_ms;

struct Watch {
    tx: Sender<InputSignal>,
    last_move: HashMap<isize, u64>,
}

thread_local! {
    // Hook procedures run on the thread that installed them, so per-thread state is enough.
    static WATCH: RefCell<Option<Watch>> = const { RefCell::new(None) };
}

fn root(hwnd: HWND) -> isize {
    if hwnd.is_invalid() {
        return 0;
    }
    let r = unsafe { GetAncestor(hwnd, GA_ROOT) };
    if r.is_invalid() { hwnd.0 as isize } else { r.0 as isize }
}

fn send(sig: InputSignal) {
    let gone = WATCH.with(|w| w.borrow().as_ref().is_some_and(|w| w.tx.send(sig).is_err()));
    if gone {
        // Receiver dropped: stop the watcher thread.
        unsafe { PostQuitMessage(0) };
    }
}

fn on_mouse(msg: u32, pt: POINT) {
    let hwnd = root(unsafe { WindowFromPoint(pt) });
    if hwnd == 0 {
        return;
    }
    let t_ms = now_ms();
    if msg == WM_MOUSEMOVE {
        let throttled = WATCH.with(|w| {
            let mut w = w.borrow_mut();
            let Some(w) = w.as_mut() else { return true };
            let last = w.last_move.get(&hwnd).copied();
            if last.is_some_and(|l| t_ms < l + MOVE_THROTTLE_MS) {
                return true;
            }
            w.last_move.insert(hwnd, t_ms);
            false
        });
        if throttled {
            return;
        }
    }
    send(InputSignal::UserInput { hwnd, t_ms });
}

/// `classify_mouse`, plus moves while a mouse button is held (the person dragging in the window).
pub fn counts_mouse(msg: u32, button_held: bool) -> bool {
    classify_mouse(msg) || (msg == WM_MOUSEMOVE && button_held)
}

fn button_held() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON};
    [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].iter().any(|vk| unsafe { GetAsyncKeyState(vk.0 as i32) } as u16 & 0x8000 != 0)
}

extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        let msg = wparam.0 as u32;
        if info.flags & LLMHF_INJECTED == 0 && counts_mouse(msg, msg == WM_MOUSEMOVE && button_held()) {
            on_mouse(msg, info.pt);
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let msg = wparam.0 as u32;
        if (msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN) && (info.flags & LLKHF_INJECTED).0 == 0 {
            let hwnd = root(unsafe { GetForegroundWindow() });
            if hwnd != 0 {
                send(InputSignal::UserInput { hwnd, t_ms: now_ms() });
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Starts the watcher thread: low-level mouse and keyboard hooks plus the Ctrl+Alt+Pause
/// hotkey. Returns once they are installed (or failed). The thread ends when `tx`'s receiver
/// is dropped (noticed on the next event).
pub fn start_watcher(tx: Sender<InputSignal>) -> anyhow::Result<()> {
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
    std::thread::Builder::new().name("agentseat-userinput".into()).spawn(move || unsafe {
        let mouse = match SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), None, 0) {
            Ok(h) => h,
            Err(e) => {
                let _ = ready_tx.send(Err(format!("WH_MOUSE_LL: {e}")));
                return;
            }
        };
        let keyboard = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), None, 0) {
            Ok(h) => h,
            Err(e) => {
                let _ = UnhookWindowsHookEx(mouse);
                let _ = ready_tx.send(Err(format!("WH_KEYBOARD_LL: {e}")));
                return;
            }
        };
        if let Err(e) = RegisterHotKey(None, HOTKEY_ID, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, VK_PAUSE.0 as u32) {
            let _ = UnhookWindowsHookEx(keyboard);
            let _ = UnhookWindowsHookEx(mouse);
            let _ = ready_tx.send(Err(format!("atalho Ctrl+Alt+Pause: {e}")));
            return;
        }
        WATCH.with(|w| *w.borrow_mut() = Some(Watch { tx, last_move: HashMap::new() }));
        let _ = ready_tx.send(Ok(()));
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_HOTKEY && msg.wParam.0 as i32 == HOTKEY_ID {
                send(InputSignal::StopHotkey);
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = UnregisterHotKey(None, HOTKEY_ID);
        let _ = UnhookWindowsHookEx(keyboard);
        let _ = UnhookWindowsHookEx(mouse);
        WATCH.with(|w| *w.borrow_mut() = None);
    })?;
    match ready_rx.recv() {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(anyhow::anyhow!("não consegui observar o input do usuário: {e}")),
        Err(_) => Err(anyhow::anyhow!("thread de input terminou sem iniciar")),
    }
}
