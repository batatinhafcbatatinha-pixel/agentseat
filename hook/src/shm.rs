//! Shared memory between the agentseat daemon and `agentseat_hook.dll` inside a game: one block per
//! process, named `Local\agentseat_<pid>`. The daemon writes the virtual input; the DLL reads it in
//! its hooks. All fields are atomics, so zeroed memory is a valid, inactive block.
#![allow(dead_code)]
use std::sync::atomic::{AtomicI32, AtomicU8, AtomicU32, AtomicU64, Ordering::SeqCst};

pub const MAGIC: u32 = 0x5441_4553; // "SEAT"
pub const VERSION: u32 = 1;
pub const RING: usize = 256;
/// `GetRawInputData` handles made by agentseat: `RAW_TAG | slot`. Real handles never look like this
/// (they are small kernel handles).
pub const RAW_TAG: usize = 0xA5E7_0000_0000;
pub const RAW_MASK: usize = 0xFFFF_FFFF_0000;

pub const KIND_KEY: u32 = 1;
pub const KIND_MOUSE: u32 = 2;

/// Raw input usages the game registered (`raw_registered` bits).
pub const RAW_KEYBOARD: u32 = 1;
pub const RAW_MOUSE: u32 = 2;

#[repr(C)]
#[derive(Default)]
pub struct RawEvent {
    pub kind: AtomicU32,
    /// keyboard: virtual key, scan code, `RI_KEY_*` flags; mouse: `RI_MOUSE_*` button flags, wheel data
    pub vk: AtomicU32,
    pub make: AtomicU32,
    pub flags: AtomicU32,
    pub dx: AtomicI32,
    pub dy: AtomicI32,
}

#[repr(C)]
pub struct Shared {
    pub magic: AtomicU32,
    pub version: AtomicU32,
    /// Set by the DLL to `VERSION` once its hooks are in place.
    pub ack: AtomicU32,
    /// Number of import-table entries the DLL patched (diagnostics).
    pub patched: AtomicU32,
    /// The game's main window (the seat).
    pub hwnd: AtomicU64,
    /// 1 while the AI drives the game; 0 = every hook passes through to the real function.
    pub ai_active: AtomicU32,
    /// `RAW_KEYBOARD | RAW_MOUSE`, set by the DLL when the game registers raw input.
    pub raw_registered: AtomicU32,
    /// Bit 0x80 = virtual key down.
    pub keys: [AtomicU8; 256],
    /// Virtual cursor in client pixels.
    pub mouse_x: AtomicI32,
    pub mouse_y: AtomicI32,
    /// XINPUT_GAMEPAD of the virtual pad (user index 0).
    pub pad_buttons: AtomicU32,
    pub pad_lt: AtomicU32,
    pub pad_rt: AtomicU32,
    pub pad_lx: AtomicI32,
    pub pad_ly: AtomicI32,
    pub pad_rx: AtomicI32,
    pub pad_ry: AtomicI32,
    pub pad_packet: AtomicU32,
    /// Raw input events; the daemon writes slot `ring_write % RING`, then bumps `ring_write`.
    pub ring_write: AtomicU32,
    pub ring: [RawEvent; RING],
}

pub fn name(pid: u32) -> String {
    format!("Local\\agentseat_{pid}")
}

impl Shared {
    pub fn active(&self) -> bool {
        self.ai_active.load(SeqCst) != 0
    }
    pub fn key_down(&self, vk: usize) -> bool {
        vk < 256 && self.keys[vk].load(SeqCst) & 0x80 != 0
    }
    pub fn hwnd(&self) -> isize {
        self.hwnd.load(SeqCst) as isize
    }
    /// Zero all virtual input (keys up, pad neutral); the ring is left as is.
    pub fn clear_input(&self) {
        for k in &self.keys {
            k.store(0, SeqCst);
        }
        for f in [&self.pad_buttons, &self.pad_lt, &self.pad_rt] {
            f.store(0, SeqCst);
        }
        for f in [&self.pad_lx, &self.pad_ly, &self.pad_rx, &self.pad_ry] {
            f.store(0, SeqCst);
        }
        self.pad_packet.fetch_add(1, SeqCst);
    }
}
