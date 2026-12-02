//! agentseat_hook.dll: loaded into a game by agentseat. It makes the game believe it has focus and
//! reads a keyboard, mouse and gamepad of its own from shared memory (`shm.rs`), while the person's
//! real cursor and keyboard stay theirs. Import tables of the game's modules are patched by hand
//! (no hooking library); with `ai_active == 0` every hook calls the real function unchanged.
#![allow(non_snake_case, clippy::missing_safety_doc)]
mod shm;

use shm::*;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicPtr, AtomicU32, AtomicUsize, Ordering::SeqCst};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
use windows::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleA, GetProcAddress, LoadLibraryW};
use windows::Win32::System::Memory::{OpenFileMappingW, MapViewOfFile, VirtualProtect, FILE_MAP_ALL_ACCESS, PAGE_EXECUTE_READWRITE, PAGE_PROTECTION_FLAGS, PAGE_READWRITE};
use windows::Win32::System::ProcessStatus::EnumProcessModules;
use windows::Win32::System::SystemInformation::GetWindowsDirectoryW;
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId};
use windows::Win32::UI::Input::{GetRegisteredRawInputDevices, RAWINPUTDEVICE};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCSTR};

static SHARED: AtomicPtr<Shared> = AtomicPtr::new(std::ptr::null_mut());
static SELF_MODULE: AtomicIsize = AtomicIsize::new(0);
static OLD_PROC: AtomicIsize = AtomicIsize::new(0);

fn shm() -> Option<&'static Shared> {
    let p = SHARED.load(SeqCst);
    if p.is_null() { None } else { Some(unsafe { &*p }) }
}

/// The shared block, when the AI is driving the game right now.
fn ai() -> Option<&'static Shared> {
    shm().filter(|s| s.active())
}

// ---- hook table --------------------------------------------------------------------------------

struct Hook {
    dll: &'static str,
    name: &'static str,
    ours: usize,
}

macro_rules! hooks {
    ($($id:ident = $dll:literal $name:literal $f:ident;)*) => {
        #[allow(non_camel_case_types, clippy::upper_case_acronyms)]
        #[derive(Clone, Copy)]
        #[repr(usize)]
        enum H { $($id,)* COUNT }
        fn table() -> Vec<Hook> { vec![$(Hook { dll: $dll, name: $name, ours: $f as *const () as usize },)*] }
    };
}

hooks! {
    GetForegroundWindow = "user32.dll" "GetForegroundWindow" h_get_foreground_window;
    GetActiveWindow = "user32.dll" "GetActiveWindow" h_get_active_window;
    GetFocus = "user32.dll" "GetFocus" h_get_focus;
    GetAsyncKeyState = "user32.dll" "GetAsyncKeyState" h_get_async_key_state;
    GetKeyState = "user32.dll" "GetKeyState" h_get_key_state;
    GetKeyboardState = "user32.dll" "GetKeyboardState" h_get_keyboard_state;
    GetCursorPos = "user32.dll" "GetCursorPos" h_get_cursor_pos;
    SetCursorPos = "user32.dll" "SetCursorPos" h_set_cursor_pos;
    ClipCursor = "user32.dll" "ClipCursor" h_clip_cursor;
    SetForegroundWindow = "user32.dll" "SetForegroundWindow" h_set_foreground_window;
    SetActiveWindow = "user32.dll" "SetActiveWindow" h_set_active_window;
    BringWindowToTop = "user32.dll" "BringWindowToTop" h_bring_window_to_top;
    GetRawInputData = "user32.dll" "GetRawInputData" h_get_raw_input_data;
    RegisterRawInputDevices = "user32.dll" "RegisterRawInputDevices" h_register_raw_input_devices;
    GetProcAddress = "kernel32.dll" "GetProcAddress" h_get_proc_address;
    DefWindowProcW = "user32.dll" "DefWindowProcW" h_def_window_proc_w;
    DefWindowProcA = "user32.dll" "DefWindowProcA" h_def_window_proc_a;
}

const N: usize = H::COUNT as usize;
/// Address of the real function for each hook (0 until its DLL is loaded).
static REAL: [AtomicUsize; N] = [const { AtomicUsize::new(0) }; N];

macro_rules! real {
    ($id:ident, $t:ty) => {
        std::mem::transmute::<usize, $t>(REAL[H::$id as usize].load(SeqCst))
    };
}

fn resolve(hooks: &[Hook]) {
    for (i, h) in hooks.iter().enumerate() {
        if REAL[i].load(SeqCst) != 0 {
            continue;
        }
        let dll = std::ffi::CString::new(h.dll).unwrap();
        let name = std::ffi::CString::new(h.name).unwrap();
        unsafe {
            if let Ok(m) = GetModuleHandleA(PCSTR(dll.as_ptr() as _))
                && let Some(f) = GetProcAddress(m, PCSTR(name.as_ptr() as _))
            {
                REAL[i].store(f as usize, SeqCst);
            }
        }
    }
}

// ---- import table patching ---------------------------------------------------------------------

unsafe fn rd32(p: *const u8) -> u32 {
    unsafe { (p as *const u32).read_unaligned() }
}

/// Replace every IAT slot (normal and delay-load) of `base` that holds a real hooked address.
unsafe fn patch_module(base: *const u8, hooks: &[Hook]) -> u32 {
    unsafe {
        if base.is_null() || *(base as *const u16) != 0x5A4D {
            return 0;
        }
        let nt = base.add(rd32(base.add(0x3C)) as usize);
        if rd32(nt) != 0x4550 {
            return 0;
        }
        let opt = nt.add(24);
        if *(opt as *const u16) != 0x20B {
            return 0; // not PE32+
        }
        let dirs = opt.add(112);
        let mut count = 0;
        let mut patch_iat = |iat: *mut usize| {
            let mut slot = iat;
            while *slot != 0 {
                let v = *slot;
                for (i, r) in REAL.iter().enumerate() {
                    let real = r.load(SeqCst);
                    if real != 0 && v == real {
                        let mut old = PAGE_PROTECTION_FLAGS(0);
                        if VirtualProtect(slot as *const c_void, 8, PAGE_READWRITE, &mut old).is_ok() {
                            *slot = hooks[i].ours;
                            let _ = VirtualProtect(slot as *const c_void, 8, old, &mut old);
                            count += 1;
                        }
                    }
                }
                slot = slot.add(1);
            }
        };
        // imports: IMAGE_IMPORT_DESCRIPTOR (20 bytes), FirstThunk at +16
        let (rva, size) = (rd32(dirs.add(8)), rd32(dirs.add(12)));
        if rva != 0 && size != 0 {
            let mut d = base.add(rva as usize);
            while rd32(d.add(12)) != 0 {
                patch_iat(base.add(rd32(d.add(16)) as usize) as *mut usize);
                d = d.add(20);
            }
        }
        // delay imports: ImgDelayDescr (32 bytes), rvaIAT at +12
        let (rva, size) = (rd32(dirs.add(13 * 8)), rd32(dirs.add(13 * 8 + 4)));
        if rva != 0 && size != 0 {
            let mut d = base.add(rva as usize);
            while rd32(d.add(4)) != 0 {
                patch_iat(base.add(rd32(d.add(12)) as usize) as *mut usize);
                d = d.add(32);
            }
        }
        count
    }
}

fn windows_dir() -> String {
    let mut buf = [0u16; 260];
    let n = unsafe { GetWindowsDirectoryW(Some(&mut buf)) } as usize;
    String::from_utf16_lossy(&buf[..n]).to_lowercase()
}

/// Patch every module of the process that is not ours and not part of Windows. Returns the
/// modules seen, so later scans only patch new ones.
fn patch_all(hooks: &[Hook], seen: &mut Vec<isize>, windir: &str) {
    resolve(hooks);
    let mut mods = vec![HMODULE::default(); 1024];
    let mut needed = 0u32;
    unsafe {
        if EnumProcessModules(GetCurrentProcess(), mods.as_mut_ptr(), (mods.len() * 8) as u32, &mut needed).is_err() {
            return;
        }
    }
    let me = SELF_MODULE.load(SeqCst);
    for m in mods.iter().take((needed as usize / 8).min(mods.len())) {
        let key = m.0 as isize;
        if key == me || seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let mut buf = [0u16; 520];
        let n = unsafe { GetModuleFileNameW(Some(*m), &mut buf) } as usize;
        let path = String::from_utf16_lossy(&buf[..n]).to_lowercase();
        if path.starts_with(windir) || path.ends_with("agentseat_xinput_real.dll") {
            continue;
        }
        let c = unsafe { patch_module(m.0 as *const u8, hooks) };
        if let Some(s) = shm() {
            s.patched.fetch_add(c, SeqCst);
        }
    }
}

// ---- hooks -------------------------------------------------------------------------------------

type FnHwnd = unsafe extern "system" fn() -> isize;

unsafe extern "system" fn h_get_foreground_window() -> isize {
    if let Some(s) = ai() { return s.hwnd() }
    unsafe { real!(GetForegroundWindow, FnHwnd)() }
}
unsafe extern "system" fn h_get_active_window() -> isize {
    if let Some(s) = ai() { return s.hwnd() }
    unsafe { real!(GetActiveWindow, FnHwnd)() }
}
unsafe extern "system" fn h_get_focus() -> isize {
    if let Some(s) = ai() { return s.hwnd() }
    unsafe { real!(GetFocus, FnHwnd)() }
}

unsafe extern "system" fn h_get_async_key_state(vk: i32) -> i16 {
    // the person's keys belong to the window they are typing in, never to the AI's game
    if let Some(s) = ai() { return if s.key_down(vk as usize) { i16::MIN } else { 0 } }
    unsafe { real!(GetAsyncKeyState, unsafe extern "system" fn(i32) -> i16)(vk) }
}
unsafe extern "system" fn h_get_key_state(vk: i32) -> i16 {
    if let Some(s) = ai() { return if s.key_down(vk as usize) { i16::MIN } else { 0 } }
    unsafe { real!(GetKeyState, unsafe extern "system" fn(i32) -> i16)(vk) }
}
unsafe extern "system" fn h_get_keyboard_state(buf: *mut u8) -> i32 {
    let r = unsafe { real!(GetKeyboardState, unsafe extern "system" fn(*mut u8) -> i32)(buf) };
    if let Some(s) = ai() && !buf.is_null() {
        for i in 0..256 {
            unsafe { *buf.add(i) = (*buf.add(i) & 1) | if s.key_down(i) { 0x80 } else { 0 } };
        }
        return 1;
    }
    r
}

unsafe extern "system" fn h_get_cursor_pos(p: *mut POINT) -> i32 {
    if let Some(s) = ai() && !p.is_null() {
        let mut pt = POINT { x: s.mouse_x.load(SeqCst), y: s.mouse_y.load(SeqCst) };
        unsafe {
            let _ = ClientToScreen(HWND(s.hwnd() as _), &mut pt);
            *p = pt;
        }
        return 1;
    }
    unsafe { real!(GetCursorPos, unsafe extern "system" fn(*mut POINT) -> i32)(p) }
}
unsafe extern "system" fn h_set_cursor_pos(x: i32, y: i32) -> i32 {
    // mouse-look games re-center the cursor every frame: move the virtual one, never the person's
    if let Some(s) = ai() {
        let mut pt = POINT { x, y };
        unsafe {
            let _ = ScreenToClient(HWND(s.hwnd() as _), &mut pt);
        }
        s.mouse_x.store(pt.x, SeqCst);
        s.mouse_y.store(pt.y, SeqCst);
        return 1;
    }
    unsafe { real!(SetCursorPos, unsafe extern "system" fn(i32, i32) -> i32)(x, y) }
}
unsafe extern "system" fn h_clip_cursor(r: *const RECT) -> i32 {
    if ai().is_some() { return 1 }
    unsafe { real!(ClipCursor, unsafe extern "system" fn(*const RECT) -> i32)(r) }
}
unsafe extern "system" fn h_set_foreground_window(h: isize) -> i32 {
    if ai().is_some() { return 1 }
    unsafe { real!(SetForegroundWindow, unsafe extern "system" fn(isize) -> i32)(h) }
}
unsafe extern "system" fn h_set_active_window(h: isize) -> isize {
    if let Some(s) = ai() { return s.hwnd() }
    unsafe { real!(SetActiveWindow, unsafe extern "system" fn(isize) -> isize)(h) }
}
unsafe extern "system" fn h_bring_window_to_top(h: isize) -> i32 {
    if ai().is_some() { return 1 }
    unsafe { real!(BringWindowToTop, unsafe extern "system" fn(isize) -> i32)(h) }
}

const RID_INPUT: u32 = 0x1000_0003;
const RID_HEADER: u32 = 0x1000_0005;

/// Bytes of the RAWINPUT for one ring event (x64 layout: 24-byte header + RAWKEYBOARD/RAWMOUSE).
fn raw_bytes(e: &RawEvent) -> Vec<u8> {
    let mut b = vec![0u8; 48];
    let kind = e.kind.load(SeqCst);
    let keyboard = kind == KIND_KEY;
    let size: u32 = if keyboard { 40 } else { 48 };
    b.truncate(size as usize);
    b[0..4].copy_from_slice(&(if keyboard { 1u32 } else { 0u32 }).to_le_bytes()); // RIM_TYPEKEYBOARD / MOUSE
    b[4..8].copy_from_slice(&size.to_le_bytes());
    // hDevice 0, wParam RIM_INPUT 0
    let d = &mut b[24..];
    if keyboard {
        let flags = e.flags.load(SeqCst);
        d[0..2].copy_from_slice(&(e.make.load(SeqCst) as u16).to_le_bytes());
        d[2..4].copy_from_slice(&(flags as u16).to_le_bytes());
        d[6..8].copy_from_slice(&(e.vk.load(SeqCst) as u16).to_le_bytes());
        let msg = if flags & 1 != 0 { WM_KEYUP } else { WM_KEYDOWN };
        d[8..12].copy_from_slice(&msg.to_le_bytes());
    } else {
        d[4..6].copy_from_slice(&(e.flags.load(SeqCst) as u16).to_le_bytes()); // usButtonFlags
        d[6..8].copy_from_slice(&(e.vk.load(SeqCst) as u16).to_le_bytes()); // usButtonData (wheel)
        d[12..16].copy_from_slice(&e.dx.load(SeqCst).to_le_bytes());
        d[16..20].copy_from_slice(&e.dy.load(SeqCst).to_le_bytes());
    }
    b
}

unsafe extern "system" fn h_get_raw_input_data(h: isize, cmd: u32, data: *mut u8, size: *mut u32, hdr: u32) -> u32 {
    let hu = h as usize;
    if hu & RAW_MASK == RAW_TAG
        && let Some(s) = shm()
    {
        if size.is_null() {
            return u32::MAX;
        }
        let e = &s.ring[(hu & 0xFFFF) % RING];
        let mut bytes = raw_bytes(e);
        if cmd == RID_HEADER {
            bytes.truncate(24);
        } else if cmd != RID_INPUT {
            return u32::MAX;
        }
        let _ = hdr;
        unsafe {
            if data.is_null() {
                *size = bytes.len() as u32;
                return 0;
            }
            if (*size as usize) < bytes.len() {
                *size = bytes.len() as u32;
                return u32::MAX;
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
        }
        return bytes.len() as u32;
    }
    unsafe { real!(GetRawInputData, unsafe extern "system" fn(isize, u32, *mut u8, *mut u32, u32) -> u32)(h, cmd, data, size, hdr) }
}

fn note_raw(devs: &[RAWINPUTDEVICE]) {
    if let Some(s) = shm() {
        for d in devs {
            let bit = match (d.usUsagePage, d.usUsage) {
                (1, 6) => RAW_KEYBOARD,
                (1, 2) => RAW_MOUSE,
                _ => 0,
            };
            if d.dwFlags.0 & 1 != 0 {
                s.raw_registered.fetch_and(!bit, SeqCst); // RIDEV_REMOVE
            } else {
                s.raw_registered.fetch_or(bit, SeqCst);
            }
        }
    }
}

unsafe extern "system" fn h_register_raw_input_devices(devs: *const RAWINPUTDEVICE, n: u32, cb: u32) -> i32 {
    if !devs.is_null() && n > 0 && n < 256 {
        note_raw(unsafe { std::slice::from_raw_parts(devs, n as usize) });
    }
    unsafe { real!(RegisterRawInputDevices, unsafe extern "system" fn(*const RAWINPUTDEVICE, u32, u32) -> i32)(devs, n, cb) }
}

unsafe extern "system" fn h_get_proc_address(m: isize, name: *const u8) -> usize {
    let r = unsafe { real!(GetProcAddress, unsafe extern "system" fn(isize, *const u8) -> usize)(m, name) };
    if r == 0 {
        return r;
    }
    if (name as usize) <= 0xFFFF {
        return r;
    }
    // games often resolve XInput (and sometimes the rest) by name at run time
    let asked = unsafe { std::ffi::CStr::from_ptr(name as *const i8) }.to_bytes();
    for (i, h) in table().iter().enumerate() {
        if h.name.as_bytes() == asked {
            let real = REAL[i].load(SeqCst);
            if real == 0 && module_is(m, h.dll) {
                REAL[i].store(r, SeqCst);
                return h.ours;
            }
            if real == r {
                return h.ours;
            }
        }
    }
    r
}

fn module_is(m: isize, dll: &str) -> bool {
    let c = std::ffi::CString::new(dll).unwrap();
    unsafe { GetModuleHandleA(PCSTR(c.as_ptr() as _)) }.map(|h| h.0 as isize == m).unwrap_or(false)
}

/// XINPUT_STATE: dwPacketNumber u32, then XINPUT_GAMEPAD (wButtons u16, triggers u8 u8, 4 x i16).
unsafe fn fill_pad(s: &Shared, state: *mut u8) {
    unsafe {
        (state as *mut u32).write_unaligned(s.pad_packet.load(SeqCst));
        let g = state.add(4);
        (g as *mut u16).write_unaligned(s.pad_buttons.load(SeqCst) as u16);
        *g.add(2) = s.pad_lt.load(SeqCst) as u8;
        *g.add(3) = s.pad_rt.load(SeqCst) as u8;
        for (k, f) in [&s.pad_lx, &s.pad_ly, &s.pad_rx, &s.pad_ry].iter().enumerate() {
            (g.add(4 + 2 * k) as *mut i16).write_unaligned(f.load(SeqCst).clamp(-32768, 32767) as i16);
        }
    }
}

const ERROR_DEVICE_NOT_CONNECTED: u32 = 1167;

// XInput is detoured in the DLLs themselves (a jump at the start of each export), not through import
// tables: libraries like SDL keep pointers they resolved, by name or by ordinal, before we arrived.
// The real functions come from a private copy of xinput1_4.dll, so no original byte runs again.
const XINPUT_DLLS: [&str; 3] = ["xinput1_4.dll", "xinput1_3.dll", "xinput9_1_0.dll"];
static REAL_X: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4]; // state, caps, state ex, caps ex
static DETOURED: [AtomicBool; 3] = [const { AtomicBool::new(false) }; 3];

unsafe fn real_x(i: usize) -> usize {
    REAL_X[i].load(SeqCst)
}

unsafe extern "system" fn h_xget_state(idx: u32, state: *mut u8) -> u32 {
    if let Some(s) = ai() {
        // pad 0 is the AI's; the person's own pads do not drive the AI's game
        if idx != 0 || state.is_null() {
            return ERROR_DEVICE_NOT_CONNECTED;
        }
        unsafe { fill_pad(s, state) };
        return 0;
    }
    match unsafe { real_x(0) } {
        0 => ERROR_DEVICE_NOT_CONNECTED,
        f => unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(u32, *mut u8) -> u32>(f)(idx, state) },
    }
}

unsafe extern "system" fn h_xget_state_ex(idx: u32, state: *mut u8) -> u32 {
    if ai().is_some() {
        return unsafe { h_xget_state(idx, state) };
    }
    match unsafe { real_x(2) } {
        0 => unsafe { h_xget_state(idx, state) },
        f => unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(u32, *mut u8) -> u32>(f)(idx, state) },
    }
}

/// XINPUT_CAPABILITIES: Type, SubType, Flags u16, then an XINPUT_GAMEPAD of supported buttons.
unsafe fn fill_caps(caps: *mut u8, ex: bool) {
    unsafe {
        std::ptr::write_bytes(caps, 0, if ex { 30 } else { 20 });
        *caps = 1; // XINPUT_DEVTYPE_GAMEPAD
        *caps.add(1) = 1; // XINPUT_DEVSUBTYPE_GAMEPAD
        (caps.add(4) as *mut u16).write_unaligned(0xF3FF); // every button
        if ex {
            // XINPUT_CAPABILITIES_EX adds vendor, product, revision: an Xbox 360 pad
            (caps.add(20) as *mut u16).write_unaligned(0x045E);
            (caps.add(22) as *mut u16).write_unaligned(0x028E);
        }
    }
}

unsafe extern "system" fn h_xget_caps(idx: u32, flags: u32, caps: *mut u8) -> u32 {
    if ai().is_some() {
        if idx != 0 || caps.is_null() {
            return ERROR_DEVICE_NOT_CONNECTED;
        }
        unsafe { fill_caps(caps, false) };
        return 0;
    }
    match unsafe { real_x(1) } {
        0 => ERROR_DEVICE_NOT_CONNECTED,
        f => unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(u32, u32, *mut u8) -> u32>(f)(idx, flags, caps) },
    }
}

unsafe extern "system" fn h_xget_caps_ex(reserved: u32, idx: u32, flags: u32, caps: *mut u8) -> u32 {
    if ai().is_some() {
        if idx != 0 || caps.is_null() {
            return ERROR_DEVICE_NOT_CONNECTED;
        }
        unsafe { fill_caps(caps, true) };
        return 0;
    }
    match unsafe { real_x(3) } {
        0 => ERROR_DEVICE_NOT_CONNECTED,
        f => unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(u32, u32, u32, *mut u8) -> u32>(f)(reserved, idx, flags, caps) },
    }
}

/// Load the private copy of xinput1_4.dll that serves the person's pads while the AI is off.
fn load_real_xinput() {
    if REAL_X[0].load(SeqCst) != 0 {
        return;
    }
    let sys = format!("{}\\System32\\xinput1_4.dll", windows_dir());
    let Some(base) = std::env::var_os("LOCALAPPDATA") else { return };
    let dir = std::path::Path::new(&base).join("agentseat");
    let copy = dir.join("agentseat_xinput_real.dll");
    if !copy.exists() {
        let _ = std::fs::create_dir_all(&dir);
        if std::fs::copy(&sys, &copy).is_err() {
            return;
        }
    }
    let Ok(m) = (unsafe { LoadLibraryW(&HSTRING::from(copy.as_os_str())) }) else { return };
    let get = |n: PCSTR| unsafe { GetProcAddress(m, n) }.map(|f| f as usize).unwrap_or(0);
    REAL_X[0].store(get(PCSTR(c"XInputGetState".as_ptr() as _)), SeqCst);
    REAL_X[1].store(get(PCSTR(c"XInputGetCapabilities".as_ptr() as _)), SeqCst);
    REAL_X[2].store(get(PCSTR(100 as _)), SeqCst);
    REAL_X[3].store(get(PCSTR(108 as _)), SeqCst);
}

/// Overwrite the first 14 bytes of `target` with `jmp [rip+0]; dq to`.
unsafe fn jump(target: usize, to: usize) {
    let mut old = PAGE_PROTECTION_FLAGS(0);
    unsafe {
        if VirtualProtect(target as *const c_void, 14, PAGE_EXECUTE_READWRITE, &mut old).is_err() {
            return;
        }
        let p = target as *mut u8;
        std::ptr::copy_nonoverlapping([0x00u8, 0, 0, 0].as_ptr(), p.add(2), 4);
        (p.add(6) as *mut u64).write_unaligned(to as u64);
        (p as *mut u16).write_volatile(0x25FF); // FF 25 last, so a caller never sees half a jump
        let _ = VirtualProtect(target as *const c_void, 14, old, &mut old);
        let _ = FlushInstructionCache(GetCurrentProcess(), Some(target as *const c_void), 14);
    }
}

/// Detour every XInput DLL loaded in the game that is not detoured yet.
fn detour_xinput() {
    for (i, dll) in XINPUT_DLLS.iter().enumerate() {
        if DETOURED[i].load(SeqCst) {
            continue;
        }
        let c = std::ffi::CString::new(*dll).unwrap();
        let Ok(m) = (unsafe { GetModuleHandleA(PCSTR(c.as_ptr() as _)) }) else { continue };
        load_real_xinput();
        if REAL_X[0].load(SeqCst) == 0 {
            return;
        }
        DETOURED[i].store(true, SeqCst);
        let ours: [(PCSTR, usize); 4] = [
            (PCSTR(c"XInputGetState".as_ptr() as _), h_xget_state as *const () as usize),
            (PCSTR(c"XInputGetCapabilities".as_ptr() as _), h_xget_caps as *const () as usize),
            (PCSTR(100 as _), h_xget_state_ex as *const () as usize),
            (PCSTR(108 as _), h_xget_caps_ex as *const () as usize),
        ];
        for (name, to) in ours {
            if let Some(f) = unsafe { GetProcAddress(m, name) } {
                unsafe { jump(f as usize, to) };
            }
        }
    }
}

// ---- window subclass: the game never hears it lost focus while the AI plays ---------------------

unsafe extern "system" fn game_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if ai().is_some() {
        let lose = match msg {
            WM_ACTIVATEAPP => wp.0 == 0,
            WM_ACTIVATE => wp.0 & 0xFFFF == 0,
            WM_KILLFOCUS => true,
            _ => false,
        };
        if lose {
            return LRESULT(0);
        }
    }
    let old: WNDPROC = unsafe { std::mem::transmute(OLD_PROC.load(SeqCst)) };
    unsafe { CallWindowProcW(old, h, msg, wp, lp) }
}

fn subclass(hwnd: isize) {
    if hwnd == 0 || OLD_PROC.load(SeqCst) != 0 {
        return;
    }
    let old = unsafe { SetWindowLongPtrW(HWND(hwnd as _), GWLP_WNDPROC, game_proc as *const () as isize) };
    OLD_PROC.store(old, SeqCst);
}

/// `lParam` of the activation messages the DLL posts itself: the default handling of a real
/// `WM_ACTIVATE` calls `SetFocus`, which would activate the window for real and take the front.
const OURS: isize = 0x5EA7;

fn tell_focused(hwnd: isize) {
    let h = Some(HWND(hwnd as _));
    unsafe {
        let _ = PostMessageW(h, WM_ACTIVATEAPP, WPARAM(1), LPARAM(OURS));
        let _ = PostMessageW(h, WM_ACTIVATE, WPARAM(1), LPARAM(OURS));
    }
}

type FnDef = unsafe extern "system" fn(isize, u32, usize, isize) -> isize;

unsafe extern "system" fn h_def_window_proc_w(h: isize, msg: u32, wp: usize, lp: isize) -> isize {
    if (msg == WM_ACTIVATE || msg == WM_ACTIVATEAPP) && lp == OURS {
        return 0;
    }
    unsafe { real!(DefWindowProcW, FnDef)(h, msg, wp, lp) }
}
unsafe extern "system" fn h_def_window_proc_a(h: isize, msg: u32, wp: usize, lp: isize) -> isize {
    if (msg == WM_ACTIVATE || msg == WM_ACTIVATEAPP) && lp == OURS {
        return 0;
    }
    unsafe { real!(DefWindowProcA, FnDef)(h, msg, wp, lp) }
}

// ---- start -------------------------------------------------------------------------------------

fn open_shared() -> Option<&'static Shared> {
    let name = HSTRING::from(shm::name(unsafe { GetCurrentProcessId() }));
    for _ in 0..100 {
        unsafe {
            if let Ok(h) = OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, false, &name) {
                let v = MapViewOfFile(h, FILE_MAP_ALL_ACCESS, 0, 0, size_of::<Shared>());
                if !v.Value.is_null() {
                    let s = &*(v.Value as *const Shared);
                    if s.magic.load(SeqCst) == MAGIC && s.version.load(SeqCst) == VERSION {
                        return Some(s);
                    }
                    return None;
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    None
}

fn already_registered_raw() {
    let mut n = 0u32;
    unsafe {
        let _ = GetRegisteredRawInputDevices(None, &mut n, size_of::<RAWINPUTDEVICE>() as u32);
        if n == 0 || n > 64 {
            return;
        }
        let mut devs = vec![RAWINPUTDEVICE::default(); n as usize];
        let got = GetRegisteredRawInputDevices(Some(devs.as_mut_ptr()), &mut n, size_of::<RAWINPUTDEVICE>() as u32);
        if got != u32::MAX {
            note_raw(&devs[..got as usize]);
        }
    }
}

fn run() {
    let Some(s) = open_shared() else { return };
    SHARED.store(s as *const Shared as *mut Shared, SeqCst);
    let hooks = table();
    let windir = windows_dir();
    let mut seen = Vec::new();
    patch_all(&hooks, &mut seen, &windir);
    detour_xinput();
    already_registered_raw();
    subclass(s.hwnd());
    s.ack.store(VERSION, SeqCst);
    let mut was_active = false;
    let mut tick = 0u32;
    loop {
        std::thread::sleep(std::time::Duration::from_millis(20));
        let active = s.active();
        if active && !was_active {
            tell_focused(s.hwnd());
        }
        was_active = active;
        tick += 1;
        if tick.is_multiple_of(12) {
            patch_all(&hooks, &mut seen, &windir); // modules loaded since
            detour_xinput();
        }
    }
}

static STARTED: AtomicU32 = AtomicU32::new(0);

#[unsafe(no_mangle)]
pub extern "system" fn DllMain(module: isize, reason: u32, _: *mut c_void) -> i32 {
    if reason == 1 && STARTED.swap(1, SeqCst) == 0 {
        SELF_MODULE.store(module, SeqCst);
        // never hook under the loader lock: the thread starts once DllMain returns
        std::thread::spawn(run);
    }
    1
}
