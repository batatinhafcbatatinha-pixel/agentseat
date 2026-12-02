//! Game lane, daemon side: injects `agentseat_hook.dll` into a game and writes its virtual
//! keyboard, mouse and gamepad into the shared block the DLL reads (`shm.rs`).
use crate::shm::{self, KIND_KEY, KIND_MOUSE, MAGIC, RAW_KEYBOARD, RAW_MOUSE, RAW_TAG, RING, Shared, VERSION};
use crate::winlist::hwnd;
use std::path::PathBuf;
use std::sync::atomic::Ordering::SeqCst;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::System::Diagnostics::Debug::WriteProcessMemory;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Memory::*;
use windows::Win32::System::ProcessStatus::{EnumProcessModulesEx, GetModuleBaseNameW, LIST_MODULES_ALL};
use windows::Win32::System::SystemInformation::IMAGE_FILE_MACHINE_UNKNOWN;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{MapVirtualKeyW, MAPVK_VK_TO_VSC};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{s, w, HSTRING, PWSTR};

/// The DLL, built by `build.rs` from `hook/`.
const HOOK_DLL: &[u8] = include_bytes!(env!("AGENTSEAT_HOOK_DLL"));

/// Module or file names of known anti-cheats (lowercase substrings).
const ANTICHEATS: [(&str, &str); 12] = [
    ("easyanticheat", "EasyAntiCheat"),
    ("eosanticheat", "Easy Anti-Cheat (EOS)"),
    ("beclient", "BattlEye"),
    ("beservice", "BattlEye"),
    ("battleye", "BattlEye"),
    ("vgk", "Riot Vanguard"),
    ("vgc", "Riot Vanguard"),
    ("pnkbstr", "PunkBuster"),
    ("x3.xem", "XIGNCODE3"),
    ("gamemon", "nProtect GameGuard"),
    ("mhyprot", "mhyprot"),
    ("ace-", "ACE (Anti-Cheat Expert)"),
];

/// Why agentseat refuses this game, if it carries a known anti-cheat.
pub fn anticheat_reason(modules: &[String], files: &[String]) -> Option<String> {
    for name in modules.iter().chain(files) {
        let n = name.to_lowercase();
        let base = n.rsplit(['\\', '/']).next().unwrap_or(&n);
        for (needle, what) in ANTICHEATS {
            let hit = if needle.len() <= 4 { base.starts_with(needle) } else { base.contains(needle) };
            if hit {
                return Some(format!(
                    "anti-cheat detectado ({what}, \"{base}\"): o agentseat não mexe em jogos com anti-cheat, para não causar banimento"
                ));
            }
        }
    }
    None
}

fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

/// The embedded DLL written to `%LOCALAPPDATA%\agentseat\agentseat_hook-<hash>.dll` (once).
pub fn hook_dll_path() -> Result<PathBuf, String> {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let dir = base.join("agentseat");
    let path = dir.join(format!("agentseat_hook-{:08x}.dll", fnv(HOOK_DLL) as u32));
    if !path.exists() {
        std::fs::create_dir_all(&dir).map_err(|e| format!("pasta {}: {e}", dir.display()))?;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, HOOK_DLL).map_err(|e| format!("gravar a DLL: {e}"))?;
        std::fs::rename(&tmp, &path).map_err(|e| format!("gravar a DLL: {e}"))?;
    }
    Ok(path)
}

struct Proc(HANDLE);
impl Drop for Proc {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn module_names(p: HANDLE) -> Vec<String> {
    let mut mods = vec![HMODULE::default(); 1024];
    let mut needed = 0u32;
    unsafe {
        if EnumProcessModulesEx(p, mods.as_mut_ptr(), (mods.len() * 8) as u32, &mut needed, LIST_MODULES_ALL).is_err() {
            return vec![];
        }
    }
    mods.iter()
        .take((needed as usize / 8).min(mods.len()))
        .map(|m| {
            let mut buf = [0u16; 260];
            let n = unsafe { GetModuleBaseNameW(p, Some(*m), &mut buf) } as usize;
            String::from_utf16_lossy(&buf[..n])
        })
        .collect()
}

fn exe_path(p: HANDLE) -> Option<PathBuf> {
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    unsafe { QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len) }.ok()?;
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
}

/// File names in the game's folder and its direct subfolders.
fn game_files(exe: &std::path::Path) -> Vec<String> {
    let mut out = vec![];
    let Some(dir) = exe.parent() else { return out };
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            out.push(e.file_name().to_string_lossy().into_owned());
            if e.file_type().map(|t| t.is_dir()).unwrap_or(false)
                && let Ok(sub) = std::fs::read_dir(e.path())
            {
                out.extend(sub.flatten().take(500).map(|s| s.file_name().to_string_lossy().into_owned()));
            }
        }
    }
    out
}

/// The shared block of one game process.
pub struct GameLink {
    pub pid: u32,
    map: HANDLE,
    view: *mut Shared,
}
unsafe impl Send for GameLink {}
unsafe impl Sync for GameLink {}

impl std::ops::Deref for GameLink {
    type Target = Shared;
    fn deref(&self) -> &Shared {
        unsafe { &*self.view }
    }
}

impl Drop for GameLink {
    fn drop(&mut self) {
        self.release_all();
        self.ai_active.store(0, SeqCst);
        unsafe {
            let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.view as _ });
            let _ = CloseHandle(self.map);
        }
    }
}

fn open_block(pid: u32, game: isize) -> Result<GameLink, String> {
    let name = HSTRING::from(shm::name(pid));
    unsafe {
        let map = CreateFileMappingW(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, size_of::<Shared>() as u32, &name)
            .map_err(|e| format!("memória compartilhada: {}", e.message()))?;
        let v = MapViewOfFile(map, FILE_MAP_ALL_ACCESS, 0, 0, size_of::<Shared>());
        if v.Value.is_null() {
            let _ = CloseHandle(map);
            return Err("memória compartilhada: sem acesso".into());
        }
        let link = GameLink { pid, map, view: v.Value as *mut Shared };
        if link.magic.load(SeqCst) == 0 {
            link.version.store(VERSION, SeqCst);
            link.magic.store(MAGIC, SeqCst);
        } else if link.version.load(SeqCst) != VERSION {
            return Err("a DLL que já está no jogo é de outra versão do agentseat; reabra o jogo".into());
        }
        link.hwnd.store(game as u64, SeqCst);
        Ok(link)
    }
}

/// Inject the hook DLL into the process that owns `game` (or reuse it when already there).
pub fn inject(game: isize) -> Result<GameLink, String> {
    inject_with(game, false).map(|(link, _)| link)
}

/// Like `inject`; with `allow_anticheat` a game with a known anti-cheat is entered anyway, and the
/// anti-cheat found comes back as a warning.
pub fn inject_with(game: isize, allow_anticheat: bool) -> Result<(GameLink, Option<String>), String> {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd(game), Some(&mut pid)) };
    if pid == 0 {
        return Err("janela inexistente".into());
    }
    let access = PROCESS_CREATE_THREAD | PROCESS_QUERY_INFORMATION | PROCESS_VM_OPERATION | PROCESS_VM_WRITE | PROCESS_VM_READ;
    let p = Proc(unsafe { OpenProcess(access, false, pid) }.map_err(|e| format!("sem acesso ao processo (protegido ou de administrador?): {}", e.message()))?);
    let mut machine = IMAGE_FILE_MACHINE_UNKNOWN;
    unsafe { IsWow64Process2(p.0, &mut machine, None) }.map_err(|e| e.message())?;
    if machine != IMAGE_FILE_MACHINE_UNKNOWN {
        return Err("jogo de 32 bits: o agentseat só entra em jogos de 64 bits por enquanto".into());
    }
    let files = exe_path(p.0).map(|e| game_files(&e)).unwrap_or_default();
    let warning = anticheat_reason(&module_names(p.0), &files);
    if let Some(why) = &warning
        && !allow_anticheat
    {
        return Err(format!("{why} (só o usuário pode liberar: \"allow_anticheat\": true em %APPDATA%/agentseat/config.json)"));
    }
    let link = open_block(pid, game)?;
    if link.ack.load(SeqCst) == VERSION {
        return Ok((link, warning)); // already inside from an earlier take
    }
    let dll = hook_dll_path()?;
    let wide: Vec<u16> = dll.as_os_str().to_string_lossy().encode_utf16().chain([0]).collect();
    unsafe {
        let mem = VirtualAllocEx(p.0, None, wide.len() * 2, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
        if mem.is_null() {
            return Err("VirtualAllocEx falhou".into());
        }
        let free = || {
            let _ = VirtualFreeEx(p.0, mem, 0, MEM_RELEASE);
        };
        if WriteProcessMemory(p.0, mem, wide.as_ptr() as _, wide.len() * 2, None).is_err() {
            free();
            return Err("WriteProcessMemory falhou".into());
        }
        let k32 = GetModuleHandleW(w!("kernel32.dll")).map_err(|e| e.message())?;
        let load = GetProcAddress(k32, s!("LoadLibraryW")).ok_or("LoadLibraryW não encontrada")?;
        let start: LPTHREAD_START_ROUTINE = Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "system" fn(*mut core::ffi::c_void) -> u32>(load));
        let th = match CreateRemoteThread(p.0, None, 0, start, Some(mem), 0, None) {
            Ok(t) => t,
            Err(e) => {
                free();
                return Err(format!("CreateRemoteThread falhou: {}", e.message()));
            }
        };
        let waited = WaitForSingleObject(th, 10_000);
        let mut code = 0u32;
        let _ = GetExitCodeThread(th, &mut code);
        let _ = CloseHandle(th);
        if waited == WAIT_OBJECT_0 {
            free(); // otherwise the thread may still read it
        }
        if code == 0 {
            return Err("o jogo não carregou a DLL (LoadLibrary falhou)".into());
        }
    }
    let end = Instant::now() + Duration::from_secs(5);
    while link.ack.load(SeqCst) != VERSION {
        if Instant::now() > end {
            return Err("a DLL carregou mas não respondeu".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok((link, warning))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

fn key_lparam(vk: u16, scan: u32, up: bool) -> LPARAM {
    let ext = matches!(vk, 0x21..=0x28 | 0x2D | 0x2E) as u32;
    let mut v = 1 | scan << 16 | ext << 24;
    if up {
        v |= 1 << 30 | 1 << 31;
    }
    LPARAM(v as i32 as isize)
}

fn xy(x: i32, y: i32) -> LPARAM {
    LPARAM(((y as u16 as u32) << 16 | (x as u16 as u32)) as isize)
}

impl GameLink {
    fn post(&self, msg: u32, wp: usize, lp: LPARAM) {
        unsafe {
            let _ = PostMessageW(Some(hwnd(self.hwnd())), msg, WPARAM(wp), lp);
        }
    }

    /// Write one raw-input event and tell the game with a `WM_INPUT` it can read through the hook.
    fn push_raw(&self, kind: u32, vk: u32, make: u32, flags: u32, dx: i32, dy: i32) {
        let i = self.ring_write.load(SeqCst);
        let e = &self.ring[i as usize % RING];
        e.kind.store(kind, SeqCst);
        e.vk.store(vk, SeqCst);
        e.make.store(make, SeqCst);
        e.flags.store(flags, SeqCst);
        e.dx.store(dx, SeqCst);
        e.dy.store(dy, SeqCst);
        self.ring_write.store(i.wrapping_add(1), SeqCst);
        self.post(WM_INPUT, 0, LPARAM((RAW_TAG | (i as usize % RING)) as isize));
    }

    pub fn set_active(&self, on: bool) {
        if !on {
            self.release_all();
        }
        self.ai_active.store(on as u32, SeqCst);
    }

    /// Press or release a virtual key: key state for polling games, raw input when the game
    /// registered a raw keyboard, and window messages, as a real keyboard would produce.
    pub fn key(&self, vk: u16, down: bool) {
        if vk == 0 || vk > 255 {
            return;
        }
        self.keys[vk as usize].store(if down { 0x80 } else { 0 }, SeqCst);
        let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } & 0xFF;
        let ext = matches!(vk, 0x21..=0x28 | 0x2D | 0x2E);
        if self.raw_registered.load(SeqCst) & RAW_KEYBOARD != 0 {
            let flags = (!down) as u32 | if ext { 2 } else { 0 };
            self.push_raw(KIND_KEY, vk as u32, scan, flags, 0, 0);
        }
        self.post(if down { WM_KEYDOWN } else { WM_KEYUP }, vk as usize, key_lparam(vk, scan, !down));
    }

    /// Cursor at client pixel (`x`, `y`), or moved by (`dx`, `dy`) when `relative`.
    pub fn mouse_move(&self, x: i32, y: i32, relative: bool) {
        let (ox, oy) = (self.mouse_x.load(SeqCst), self.mouse_y.load(SeqCst));
        let (nx, ny) = if relative { (ox + x, oy + y) } else { (x, y) };
        self.mouse_x.store(nx, SeqCst);
        self.mouse_y.store(ny, SeqCst);
        if self.raw_registered.load(SeqCst) & RAW_MOUSE != 0 {
            self.push_raw(KIND_MOUSE, 0, 0, 0, nx - ox, ny - oy);
        }
        self.post(WM_MOUSEMOVE, self.mk(), xy(nx, ny));
    }

    fn mk(&self) -> usize {
        let mut m = 0;
        for (vk, bit) in [(1usize, 0x1usize), (2, 0x2), (4, 0x10)] {
            if self.key_down(vk) {
                m |= bit;
            }
        }
        m
    }

    pub fn mouse_button(&self, b: MouseButton, down: bool) {
        let (vk, raw_down, raw_up, msg_down, msg_up) = match b {
            MouseButton::Left => (1, 0x1, 0x2, WM_LBUTTONDOWN, WM_LBUTTONUP),
            MouseButton::Right => (2, 0x4, 0x8, WM_RBUTTONDOWN, WM_RBUTTONUP),
            MouseButton::Middle => (4, 0x10, 0x20, WM_MBUTTONDOWN, WM_MBUTTONUP),
        };
        self.keys[vk].store(if down { 0x80 } else { 0 }, SeqCst);
        if self.raw_registered.load(SeqCst) & RAW_MOUSE != 0 {
            self.push_raw(KIND_MOUSE, 0, 0, if down { raw_down } else { raw_up }, 0, 0);
        }
        let p = xy(self.mouse_x.load(SeqCst), self.mouse_y.load(SeqCst));
        self.post(if down { msg_down } else { msg_up }, self.mk(), p);
    }

    /// Set the virtual pad (XINPUT_GAMEPAD values).
    #[allow(clippy::too_many_arguments)]
    pub fn pad(&self, buttons: u16, lt: u8, rt: u8, lx: i16, ly: i16, rx: i16, ry: i16) {
        self.pad_buttons.store(buttons as u32, SeqCst);
        self.pad_lt.store(lt as u32, SeqCst);
        self.pad_rt.store(rt as u32, SeqCst);
        self.pad_lx.store(lx as i32, SeqCst);
        self.pad_ly.store(ly as i32, SeqCst);
        self.pad_rx.store(rx as i32, SeqCst);
        self.pad_ry.store(ry as i32, SeqCst);
        self.pad_packet.fetch_add(1, SeqCst);
    }

    /// Every key and button up (with their up events), pad neutral.
    pub fn release_all(&self) {
        for (vk, b) in [(1usize, MouseButton::Left), (2, MouseButton::Right), (4, MouseButton::Middle)] {
            if self.key_down(vk) {
                self.mouse_button(b, false);
            }
        }
        for vk in 8..256u16 {
            if self.key_down(vk as usize) {
                self.key(vk, false);
            }
        }
        self.clear_input();
    }
}
