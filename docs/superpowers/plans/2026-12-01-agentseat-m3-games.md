# agentseat M3 (games) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The AI plays a game in a window on part of the monitor (the left half by default) while the person uses the rest: the game believes it has focus and reads a keyboard, mouse and gamepad of its own, fed by agentseat; the person's cursor, keyboard and front window never change.

**Architecture:** `agentseat_hook.dll` (own cargo package under `hook/`, built by `build.rs` and embedded in `agentseat.exe`, written to `%LOCALAPPDATA%\agentseat\` at run time) is injected with `CreateRemoteThread(LoadLibraryW)`. It patches the import tables of every loaded module (and of modules loaded later, through `LoadLibrary*`/`GetProcAddress` hooks) and subclasses the game window. It reads one shared-memory block per process (`Local\agentseat_<pid>`) the daemon writes: virtual keys, mouse, pad, raw-input event ring, and an `ai_active` flag. With `ai_active == 0` (the person holds the seat, or global stop) every hook passes through to the real function.

**Tech Stack:** as M1/M2; no hooking crate (IAT patching by hand); `hook/` depends only on `windows`.

**Spec:** `docs/superpowers/specs/2026-12-01-agentseat-design.md` (faixa 3, marco 3). Real input APIs found in the person's recompiled games (imports): Doritos Crash Course `GetAsyncKeyState GetKeyState GetKeyboardState GetRawInputData RegisterRawInputDevices GetFocus GetForegroundWindow GetCursorPos SetCursorPos ClipCursor`; GTA Chinatown Wars native port `GetAsyncKeyState GetRawInputData RegisterRawInputDevices`; MK Armageddon recomp `GetForegroundWindow xinput1_4`.

## Global Constraints

- M1/M2 constraints hold. Inside the game the DLL may call the real functions only; it never calls `SendInput`, never moves the real cursor, never clips it.
- Refuse (clear error, nothing injected): 32-bit processes; processes with a known anti-cheat (modules or files `EasyAntiCheat*`, `EOSAntiCheat*`, `BEClient*`, `BEService*`, `BattlEye`, `vgk.sys`/`vgc`, `PnkBstrA/B`, `x3.xem` (XIGNCODE), `GameMon*` (GameGuard), `mhyprot*`, `ACE-*`); system/protected processes (OpenProcess fails).
- Shared memory layout is versioned (`MAGIC`, `VERSION`); DLL and daemon refuse a mismatch.
- Hooks are installed from a DLL thread, never inside `DllMain`.
- Default placement for `launch`/`place`: left half of the monitor the window is on (`area: "left"`), `SWP_NOACTIVATE`.

## Review Focus

1. Person clicks into the game while the AI plays → `ai_active` drops at once (seat goes UserControl), real input reaches the game unchanged, virtual keys are released (no stuck key when the AI resumes). (Task 3 test.)
2. Game calls `SetCursorPos`/`ClipCursor` (mouse-look) while the AI plays → real cursor never moves or gets clipped. (Task 2 test with the test game.)
3. AI releases the seat or its session ends → all virtual input zeroed, DLL stays loaded but inert (passes through). (Task 3 test.)
4. Game loads `xinput1_4` late or resolves it by `GetProcAddress` → still virtual pad. (Task 2 test: test game resolves XInput dynamically too.)
5. Injection into a 32-bit or anti-cheat process → refused with the reason, process untouched. (Task 1 pure test of `anticheat_reason`; manual 32-bit check.)

---

## File Structure

```
hook/Cargo.toml, hook/src/lib.rs     agentseat_hook cdylib: DllMain → hook thread; IAT patcher; hooks; subclass
hook/src/shm.rs                      shared-memory layout (also compiled into the daemon via #[path])
build.rs                             builds hook/ (release, own target dir) and exposes its path to include_bytes!
src/game.rs                          inject, anti-cheat/bitness checks, Shm writer, virtual input state per seat
src/tools_game.rs                    tools: launch, place, key_down, key_up, press, mouse, pad, release_all
src/bin/agentseat-testgame.rs        test game: window that polls the hooked APIs and prints its state as JSON lines
tests/game.rs                        desktop tests against the test game; tests/game_e2e.rs through the bridge
```

### Task 1: Shared memory, build and injection

- `shm.rs`: `#[repr(C)] struct Shared { magic: u32, version: u32, hwnd: u64, ai_active: u32, keys: [u8; 256], mouse_x: i32, mouse_y: i32 /* client px */, mouse_buttons: u32, pad: Pad /* XINPUT_GAMEPAD layout + connected */, pad_packet: u32, ring_write: u32, ring: [RawEvent; 256] }`, `RawEvent { kind: u32 /* 1 key, 2 mouse */, vk: u16, make: u16, flags: u16, dx: i32, dy: i32, buttons: u16 }`. `fn name(pid) -> String = "Local\\agentseat_{pid}"`.
- `build.rs`: `cargo build --release --manifest-path hook/Cargo.toml --target-dir $OUT_DIR/hook` (hook has its own `Cargo.lock`, excluded from any workspace); `rerun-if-changed=hook/src`; sets `AGENTSEAT_HOOK_DLL` for `include_bytes!`.
- `game::hook_dll_path() -> PathBuf` writes the embedded bytes to `%LOCALAPPDATA%\agentseat\agentseat_hook-<sha8>.dll` once.
- `game::inject(pid) -> Result<(), String>`: bitness check (`IsWow64Process2`), anti-cheat check, `VirtualAllocEx`+`WriteProcessMemory`+`CreateRemoteThread(LoadLibraryW)`, wait ≤5 s, then wait for the DLL to set `Shared.version_ack`.
- `game::anticheat_reason(modules: &[String], files: &[String]) -> Option<String>` (pure).
- [ ] Tests: `anticheat_detects` (pure), `inject_test_game` (DLL acknowledges), commit.

### Task 2: Hooks in the DLL

- IAT patch of all modules for: `GetForegroundWindow GetActiveWindow GetFocus GetAsyncKeyState GetKeyState GetKeyboardState GetCursorPos SetCursorPos ClipCursor GetRawInputData SetForegroundWindow SetActiveWindow BringWindowToTop XInputGetState(1_4, 1_3, 9_1_0) GetProcAddress LoadLibraryA/W LoadLibraryExA/W`.
- While `ai_active`: focus APIs return `Shared.hwnd`; key-state APIs OR the virtual keys with the real ones; cursor APIs read/write the virtual cursor (client→screen through the window); `ClipCursor` and focus-taking APIs are no-ops returning success; XInput returns the virtual pad on user index 0 (real pads on other indices); `GetRawInputData` serves handles tagged `0xA5E7_0000 | slot` from the ring, real handles pass through.
- Window subclass: swallows `WM_ACTIVATEAPP(FALSE)`, `WM_ACTIVATE(WA_INACTIVE)`, `WM_KILLFOCUS` while `ai_active`; when it turns on, the DLL posts `WM_ACTIVATEAPP(TRUE)`, `WM_ACTIVATE(WA_ACTIVE)`, `WM_SETFOCUS`.
- [ ] Test game prints `{"fg":bool,"keys":[..],"raw":[..],"pad":{..},"cursor":[x,y]}` on change; tests: `focus_spoofed`, `async_key`, `raw_input_key`, `xinput_pad` (static and dynamic), `cursor_virtual_and_real_untouched`, `passthrough_when_inactive`. Commit.

### Task 3: Tools

- `launch {exe, args?, cwd?, area?="left", game?=true}`: `CreateProcess` (`SW_SHOWNOACTIVATE`), wait ≤30 s for its main window, place it, inject (when `game`), take it as a seat. Reply: seat + window.
- `take {hwnd, game?}`: `game: true` injects into an already running process.
- `place {seat, area: "left"|"right"|"top"|"bottom"|"full"|{x,y,w,h}}`: work area of the window's monitor; the outer frame takes the area (games resize or letterbox); `SWP_NOACTIVATE | SWP_NOZORDER`.
- `key_down {seat, key}`, `key_up {seat, key}`, `press {seat, keys, ms?=80}` (chords from `parse_keys`; also pushes raw-input key events and posts `WM_INPUT`/`WM_KEYDOWN/UP` so message-driven games see them too), `mouse {seat, action: move|down|up|click, x?, y?, dx?, dy?, button?}`, `pad {seat, buttons?, lx?, ly?, rx?, ry?, lt?, rt?, ms?}` (`ms` → back to neutral after), `release_all {seat}`.
- Seat state drives `ai_active`; `UserControl`, `Stopped` and `release` zero the virtual input.
- [ ] e2e through the bridge with the test game, tool list updated, clippy, commit.

### Task 4: Real games, docs

- Doritos Crash Course, GTA Chinatown Wars, MK Armageddon (person's recompiled builds) launched windowed on the left half: AI gets past the title screen with `press`/`pad` while the person uses the right half; record in this plan. READMEs (en + pt-BR), push.

## Results (2026-12-02)

All four tasks done. `cargo test -- --include-ignored --skip manual`: 79 passed; clippy clean on both crates.

Deviations from the plan:
- XInput is not hooked through import tables but **detoured in the XInput DLLs** (a 14-byte absolute jump at
  the start of `XInputGetState`, `XInputGetCapabilities`, ordinals 100 and 108). Found with Doritos: SDL3 resolves
  `XInputGetStateEx` by ordinal before the DLL arrives and keeps the pointer, so neither IAT nor `GetProcAddress`
  hooks see it. The real functions come from a private copy of `xinput1_4.dll`, so no original byte runs again and
  no trampoline is needed. The test game now also resolves ordinal 100 at start (`early`).
- `WM_SETFOCUS` is not posted, and the DLL's own `WM_ACTIVATE` skips `DefWindowProc` (which calls `SetFocus` and
  took the front for real).
- `launch` gained `env` (recomps configured by environment variables) and starts with `CREATE_NO_WINDOW` (a console
  window came to the front). It re-places the window for 30 s when the game resizes it itself (MK Armageddon does
  so when D3D starts), at most 3 times, and only on a size change, so a person moving it is left alone.
- The bridge starts the daemon with `CreateProcessW(bInheritHandles = false)`: `std::process::Command` made the
  daemon inherit the client's pipes, which hung any client (and `cargo test | grep`) waiting for them to close.

Real games (left half of a 2560x1080 monitor, x 0..1280, frame 1280x1032):
- Doritos Crash Course 2 (Xbox 360 recomp, SDL3): launched in the background; virtual pad A/Start took it from the
  intro logos through "Press A to continue" to the level select. Keys alone did nothing before (the game reads
  the pad only), and the pad did nothing before the XInput detour.
- GTA Chinatown Wars (PSP recomp): `Fullscreen=false`, `ResolutionMode=Custom` 1280x720 in CTWNative.ini (backed up
  and restored); launched with the decrypted EBOOT and game root as arguments; pad and Enter went through the
  auto-save notice into the opening cutscene.
- MK Armageddon (Xbox recomp): the `RECOMP_*` profile passed in `env`; pad Start/A through the menus and the
  character select to the arcade tower and a fight, then a combo loop (stick + X/Y/A/B, 100-150 ms per button).
  The person watched it play on the left half.
- Dreaming Sarah (PS5), on two emulators/relinkers: AnyPS5 (`app.exe` of the converted port, its settings passed in
  `env`) and Kyty (`--game <app0>`). Both opened windowed on the left half at 60 fps; the virtual pad picked
  "New game" and reached the first level on each.
