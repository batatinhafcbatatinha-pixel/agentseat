# agentseat M1 (núcleo) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A resident Rust MCP server for Windows that lets an AI find a window by name/context, take it as its seat, see it continuously (latest frame, wait-for-change, clip) with a simple configurable border, and get told immediately when the user takes over that window.

**Architecture:** One `agentseat serve` daemon per PC holds all state (seats, captures, overlay, input watcher, hotkey) and speaks MCP (JSON-RPC 2.0, newline-delimited) over a named pipe, one thread per connection. `agentseat mcp` is a thin stdio↔pipe bridge that MCP clients launch; it starts the daemon if missing. No input is sent in M1 (app/game lanes come in M2/M3); M1 builds the seat lifecycle, capture, border and user-takeover machinery they will use.

**Tech Stack:** Rust stable (1.99, x86_64-pc-windows-msvc), `windows` crate (Win32 + WinRT Graphics.Capture/Direct3D11), `serde`/`serde_json`, `base64`, `jpeg-encoder`, `anyhow`. Std threads, no async runtime.

**Spec:** `docs/superpowers/specs/2026-12-01-agentseat-design.md`

## Global Constraints

- License MIT, our own code; dependencies only MIT, Apache-2.0, BSD-2/3, Zlib, Unicode-3.0 (checked by `cargo deny check licenses`).
- Windows 10/11 x64 only; process is DPI aware `PER_MONITOR_AWARE_V2`.
- Never call `SendInput`, `mouse_event`, `keybd_event`, `SetCursorPos`, `SetForegroundWindow` in M1.
- Input watching only observes: low-level hooks always `CallNextHookEx` and never swallow events.
- No personal data in the repo (names, paths under a user folder, IPs, keys).
- User-facing tool text in Portuguese (pt-BR); code, identifiers and comments in English.
- Border levels exactly `off`, `sutil`, `normal`, `forte`; default `normal`, color default `#FF8C00`.
- User takeover grace default 3000 ms, configurable (`grace_ms`).
- Global stop hotkey Ctrl+Alt+Pause.
- Pipe name `\\.\pipe\agentseat`, current-user-only DACL, `PIPE_REJECT_REMOTE_CLIENTS`.

## Review Focus

1. The seat's window closes or is minimized while held → tools answer a clear pt-BR error ("janela fechada" / "janela minimizada"), a closed window's seat is auto-released, nothing panics. (Task 4 + Task 6 tests.)
2. Ultrawide/high-res window (e.g. 5120x1440) → `frame` defaults to `max_px` 1280 on the longest side, JPEG quality 70, result under 1 MB. (Task 5 test.)
3. Two MCP clients take the same window → second gets "janela já é assento de outra sessão". (Task 4 test.)
4. Daemon dies or pipe vanishes mid-session → bridge exits with code 1 after writing a JSON-RPC error for any pending request id, never hangs. (Task 9 test.)
5. Window moves to a monitor with another DPI → `windows` and the border use physical pixels from `DWMWA_EXTENDED_FRAME_BOUNDS`; border follows within 100 ms. (Task 8 desktop test.)

---

## File Structure

```
Cargo.toml                      workspace; crate `agentseat` (bin + lib)
LICENSE  README.md  deny.toml  .gitignore
src/main.rs                     CLI: `serve` | `mcp` | `--version`
src/lib.rs                      module list
src/geom.rs                     Rect (shared by winlist, image, overlay, tools)
src/mcp.rs                      JSON-RPC/MCP session over any BufRead+Write; Tool trait; registry
src/config.rs                   Config load/save (%APPDATA%\agentseat\config.json)
src/winlist.rs                  enumerate top-level windows, query filter
src/seats.rs                    seat registry + takeover state machine + event queue (pure, clock injected)
src/image.rs                    Frame, crop, scale, jpeg, diff score (pure)
src/capture.rs                  Windows Graphics Capture per window → FrameStore
src/userinput.rs                WH_MOUSE_LL/WH_KEYBOARD_LL watcher + stop hotkey
src/overlay.rs                  border windows that follow a seat
src/tools.rs                    the MCP tools, wiring State → modules
src/daemon.rs                   named-pipe server, State, threads
src/bridge.rs                   stdio↔pipe bridge, auto-start daemon
tests/fixture_window.rs         helper: creates a solid-color top-level window on its own thread
tests/*.rs                      integration tests (desktop ones `#[ignore = "desktop"]`)
```

Desktop tests run with `cargo test -- --include-ignored` on a logged-in Windows desktop.

---

### Task 1: Scaffold + MCP session core

**Files:**
- Create: `Cargo.toml`, `LICENSE`, `.gitignore`, `deny.toml`, `src/main.rs`, `src/lib.rs`, `src/mcp.rs`
- Test: `tests/mcp.rs`

**Interfaces:**
- Produces:
  - `pub trait Tool: Send + Sync { fn name(&self) -> &'static str; fn description(&self) -> &'static str; fn schema(&self) -> serde_json::Value; fn call(&self, ctx: &mut Session, args: serde_json::Value) -> ToolResult; }`
  - `pub struct ToolResult { pub content: Vec<Content>, pub is_error: bool }`, `pub enum Content { Text(String), Image { jpeg: Vec<u8> } }`, helpers `ToolResult::text(s)`, `ToolResult::error(s)`.
  - `pub struct Session { pub id: u64, pub ext: Box<dyn std::any::Any + Send> }` (daemon puts its per-connection data in `ext`).
  - `pub fn serve_session<R: BufRead, W: Write>(r: R, w: W, tools: &[Box<dyn Tool>], session: &mut Session, footer: &dyn Fn(&mut Session) -> Option<String>) -> anyhow::Result<()>` — reads one JSON object per line until EOF; answers `initialize` (protocolVersion echo of client's, `capabilities: {tools:{}}`, `serverInfo {name:"agentseat", version: CARGO_PKG_VERSION}`), `ping`, `tools/list`, `tools/call`; ignores notifications (no `id`); unknown method → error -32601; bad JSON → error -32700 with id null. `footer` text (pending events, Task 4) is appended as a last text content to every `tools/call` result when `Some`.

- [ ] **Step 1: `cargo init --lib --name agentseat` in `A:\Projetos\agentseat`, add a `[[bin]]` for `src/main.rs`, MIT `LICENSE` ("Copyright (c) 2026 agentseat contributors"), `.gitignore` (`target/`), `deny.toml` allowing exactly the licenses in Global Constraints; `git init -b main`.**
- [ ] **Step 2: Write failing tests in `tests/mcp.rs`**

```rust
// echo tool: returns args["msg"] as text
#[test] fn initialize_reports_server_info() { /* send {"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}} */
  assert_eq!(resp["result"]["serverInfo"]["name"], "agentseat");
  assert_eq!(resp["result"]["protocolVersion"], "2025-06-18"); }
#[test] fn tools_list_has_schema() { assert_eq!(resp["result"]["tools"][0]["name"], "echo");
  assert!(resp["result"]["tools"][0]["inputSchema"].is_object()); }
#[test] fn tools_call_returns_text_and_footer() { // footer returns Some("evento: x")
  assert_eq!(resp["result"]["content"][0]["text"], "oi");
  assert_eq!(resp["result"]["content"][1]["text"], "evento: x"); }
#[test] fn image_content_is_base64_jpeg() { assert_eq!(c["type"], "image"); assert_eq!(c["mimeType"], "image/jpeg"); }
#[test] fn notification_gets_no_reply() { /* "notifications/initialized" without id → output empty */ }
#[test] fn unknown_method_is_32601() {}
#[test] fn garbage_line_is_32700_and_session_continues() {}
```

- [ ] **Step 3: Run `cargo test --test mcp`** — Expected: compile errors (module missing).
- [ ] **Step 4: Implement `src/mcp.rs`** (serde_json::Value based; flush after every reply; unknown tool name → result with `isError: true`, text "ferramenta desconhecida: NAME").
- [ ] **Step 5: Run `cargo test --test mcp`** — Expected: 7 passed.
- [ ] **Step 6: Commit** `feat: MCP session core`

---

### Task 2: Config

**Files:** Create `src/config.rs`; Test `tests/config.rs`

**Interfaces:**
- Produces: `#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)] pub struct Config { pub border_color: String, pub border_level: BorderLevel, pub grace_ms: u64, pub capture_fps: u32, pub clip_fps: u32, pub clip_seconds: u32 }` with `Default` = `#FF8C00`, `Normal`, 3000, 15, 4, 10; `#[serde(rename_all="lowercase")] pub enum BorderLevel { Off, Sutil, Normal, Forte }`; `impl BorderLevel { pub fn thickness(self) -> i32 }` = 0/2/4/6; `pub fn parse_color(s: &str) -> Option<(u8,u8,u8)>` (accepts `#RRGGBB`, `RRGGBB`, and names `laranja vermelho verde azul roxo amarelo branco ciano rosa`); `Config::load(path: &Path) -> Config` (missing or broken file → default, unknown fields ignored, missing fields default); `Config::save(&self, path: &Path) -> io::Result<()>` (write temp + rename); `pub fn config_path() -> PathBuf` (`%APPDATA%\agentseat\config.json`).

- [ ] **Step 1: Failing tests:** `defaults_match_spec` (asserts every default above), `roundtrip_save_load`, `broken_file_gives_default`, `partial_file_keeps_defaults` (`{"grace_ms":5000}` → grace 5000, level Normal), `colors` (`parse_color("azul") == Some((0x1E,0x90,0xFF))`, `parse_color("#00ff00") == Some((0,255,0))`, `parse_color("xyz") == None`), `thickness_per_level`.
- [ ] **Step 2: `cargo test --test config`** — fails.
- [ ] **Step 3: Implement.** Named colors: laranja FF8C00, vermelho E53935, verde 43A047, azul 1E90FF, roxo 8E24AA, amarelo FDD835, branco FFFFFF, ciano 00BCD4, rosa EC407A.
- [ ] **Step 4: `cargo test --test config`** — 6 passed.
- [ ] **Step 5: Commit** `feat: config`

---

### Task 3: Window list + query

**Files:** Create `src/winlist.rs`, `tests/fixture_window.rs`; Test `tests/winlist.rs`

**Interfaces:**
- Produces:
  - `#[derive(Clone, Debug, Serialize)] pub struct WinInfo { pub hwnd: isize, pub title: String, pub process: String /* exe file name */, pub pid: u32, pub rect: Rect, pub monitor: u32 /* 1-based index in EnumDisplayMonitors order */, pub minimized: bool, pub foreground: bool }`, `Rect` is `agentseat::geom::Rect` (created in Task 1: `x, y, w, h: i32`).
  - `pub fn list_windows() -> Vec<WinInfo>` — visible, non-cloaked (`DWMWA_CLOAKED`), non-tool, titled top-level windows, excluding our own overlay class `agentseat_border`; rect from `DWMWA_EXTENDED_FRAME_BOUNDS`.
  - `pub fn filter(list: &[WinInfo], query: &str) -> Vec<WinInfo>` — case- and accent-insensitive; every whitespace-separated word must appear in `title` or `process`; empty query → all; sorted: foreground first, then by title.
  - `pub fn window_info(hwnd: isize) -> Option<WinInfo>`.
  - Test helper `fixture_window::spawn(title: &str, rgb: (u8,u8,u8), rect: Rect) -> Fixture` (own thread + message loop, `Drop` closes it), `Fixture::hwnd() -> isize`.

- [ ] **Step 1: Failing tests:** pure `filter_words_and_accents` (title "Grand Theft Auto VI", process "GTA6.exe"; query "gta" matches via process, "grand auto" matches, "theft xyz" doesn't, "cafe" matches title "Café"); desktop `#[ignore="desktop"] fixture_is_listed` (spawn "agentseat-fixture-A" at 100,100 400x300 → found by `filter(&list_windows(),"agentseat-fixture-A")`, rect.w within ±16 of 400, monitor ≥ 1, pid == std::process::id()).
- [ ] **Step 2: Run** `cargo test --test winlist -- --include-ignored` — fails.
- [ ] **Step 3: Implement** (`EnumWindows`, `GetWindowTextW`, `GetWindowThreadProcessId`, `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` + `QueryFullProcessImageNameW`, `MonitorFromWindow` + monitor index from `EnumDisplayMonitors`; accent folding via a small table for á à â ã é ê í ó ô õ ú ç and uppercase).
- [ ] **Step 4: Run** — 2 passed.
- [ ] **Step 5: Commit** `feat: window list and query`

---

### Task 4: Seats, takeover state machine, events

**Files:** Create `src/seats.rs`; Test `tests/seats.rs`

**Interfaces:**
- Produces:
  - `pub type SeatId = u32;` `#[derive(Clone, Debug, PartialEq, Serialize)] pub enum SeatState { Active, UserControl { until_ms: u64 }, Stopped }`.
  - `#[derive(Clone, Debug, Serialize)] pub struct Seat { pub id: SeatId, pub hwnd: isize, pub owner: u64 /* session id */, pub title: String, pub state: SeatState }`.
  - `#[derive(Clone, Debug, PartialEq, Serialize)] pub enum Event { UserTookOver { seat: SeatId }, UserLeft { seat: SeatId }, WindowClosed { seat: SeatId }, GlobalStop, GlobalResume }` with `pub fn describe(&self) -> String` in pt-BR, e.g. `"o usuário assumiu o assento 1 (\"Bloco de Notas\"): suas ações nele estão pausadas"`, `"o usuário largou o assento 1: pode continuar"`, `"a janela do assento 1 fechou: assento liberado"`, `"parada geral (Ctrl+Alt+Pause): tudo pausado"`, `"parada geral desfeita"`.
  - `pub struct Seats { .. }` with `new(grace_ms: u64)`, `take(&mut self, owner: u64, hwnd: isize, title: String) -> Result<SeatId, String>` (same owner+hwnd → same id; other owner → `Err("janela já é assento de outra sessão")`), `release(&mut self, owner: u64, id: SeatId) -> Result<(), String>`, `release_owner(&mut self, owner: u64)`, `list(&self, owner: u64) -> Vec<Seat>`, `by_hwnd(&self, hwnd: isize) -> Option<SeatId>`, `user_input(&mut self, hwnd: isize, now_ms: u64)` (seat of that hwnd → `UserControl{until_ms: now+grace}`, emits `UserTookOver` only on transition), `tick(&mut self, now_ms: u64, alive: &dyn Fn(isize) -> bool)` (expired UserControl → Active + `UserLeft`; dead window → removed + `WindowClosed`), `toggle_stop(&mut self)` (all seats Stopped ↔ Active, emits GlobalStop/GlobalResume to every owner), `can_act(&self, id: SeatId) -> Result<(), String>` (Active → Ok; UserControl → Err("o usuário está usando esta janela; espere ele largar"); Stopped → Err("parada geral ativa")), `drain_events(&mut self, owner: u64) -> Vec<Event>`, `set_grace(&mut self, ms: u64)`.

- [ ] **Step 1: Failing tests** (pure, clock passed in):
  - `take_same_window_twice_same_owner_same_id`, `other_owner_rejected` (error text exact),
  - `user_input_pauses_then_resumes`: take at t=0; `user_input(h, 1000)` → `can_act` Err; events `[UserTookOver]`; `user_input(h, 2000)` → no new event; `tick(4999)` still paused; `tick(5000)` → Active, events `[UserLeft]`,
  - `input_on_other_window_ignored`,
  - `closed_window_released` (`tick` with `alive` false → `list` empty, event `WindowClosed`),
  - `global_stop_toggles`, `release_owner_drops_all`, `events_are_per_owner`.
- [ ] **Step 2: Run** `cargo test --test seats` — fails.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** — 8 passed.
- [ ] **Step 5: Commit** `feat: seats and user takeover`

---

### Task 5: Image ops

**Files:** Create `src/image.rs`; Test `tests/image.rs`

**Interfaces:**
- Produces: `#[derive(Clone)] pub struct Frame { pub t_ms: u64, pub w: u32, pub h: u32, pub bgra: std::sync::Arc<Vec<u8>> }`; `pub fn crop(f: &Frame, r: Rect) -> Frame` (clamped to bounds; empty intersection → 1x1); `pub fn scale_to_max(f: &Frame, max_px: u32) -> Frame` (box filter, keeps aspect, no upscaling); `pub fn to_jpeg(f: &Frame, quality: u8) -> Vec<u8>`; `pub fn diff_score(a: &Frame, b: &Frame) -> f32` (both reduced to 64x36 grayscale, mean absolute difference 0.0–1.0; different sizes → 1.0); `pub fn is_blank(f: &Frame) -> bool` (all pixels within 2 of the first → true; used to detect protected/minimized captures).

- [ ] **Step 1: Failing tests:** `scale_keeps_aspect` (5120x1440 → 1280x360), `no_upscale`, `crop_clamps`, `jpeg_starts_with_ffd8_and_ultrawide_under_1mb` (5120x1440 noise frame → scale 1280 → q70 < 1_000_000 bytes), `diff_identical_zero`, `diff_black_white_one`, `diff_small_change_small` (one 10x10 white square on black 1280x720 → 0 < score < 0.02), `blank_detected`.
- [ ] **Step 2–4:** run (fail) → implement (`jpeg-encoder` with `ColorType::Bgra`) → run (8 passed).
- [ ] **Step 5: Commit** `feat: frame ops`

---

### Task 6: Continuous capture

**Files:** Create `src/capture.rs`; Test `tests/capture.rs`

**Interfaces:**
- Consumes: `Frame`, `is_blank` (Task 5); `fixture_window` (Task 3).
- Produces: `pub struct Capture` with `pub fn start(hwnd: isize, fps: u32, clip_fps: u32, clip_seconds: u32) -> anyhow::Result<Capture>` (WGC `GraphicsCaptureItem` from `IGraphicsCaptureItemInterop::CreateForWindow`, D3D11 device, `Direct3D11CaptureFramePool::CreateFreeThreaded` B8G8R8A8, `IsCursorCaptureEnabled(false)`, `IsBorderRequired(false)` when supported; on `FrameArrived` copy to a staging texture and to CPU at most `fps` times per second; recreate pool on size change); `pub fn latest(&self) -> Option<Frame>`; `pub fn wait_newer(&self, after_ms: u64, timeout_ms: u64) -> Option<Frame>` (Condvar); `pub fn clip(&self, seconds: u32, frames: u32) -> Vec<Frame>` (from a ring holding `clip_fps*clip_seconds` frames scaled to max 960 px, evenly spaced picks, oldest first); `pub fn closed(&self) -> bool`; `Drop` stops the session. Timestamps: ms since daemon start (`pub fn now_ms() -> u64` in this module, monotonic).

- [ ] **Step 1: Failing desktop tests** (`#[ignore="desktop"]`): `captures_fixture_color` (red fixture 400x300 → `wait_newer(0,2000)` frame center pixel B≈0 G≈0 R≈255 ±8), `captures_when_covered` (second fixture fully overlapping on top → still red), `sees_change` (fixture repaints blue via `Fixture::fill(rgb)` → a frame within 1000 ms with center blue), `clip_returns_ordered_frames` (after 2 s, `clip(2,4)` → 4 frames, strictly increasing `t_ms`), `closed_after_window_destroyed` (drop fixture → `closed()` true within 1000 ms).
- [ ] **Step 2: Run** `cargo test --test capture -- --include-ignored` — fails.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** — 5 passed.
- [ ] **Step 5: Commit** `feat: continuous window capture`

---

### Task 7: User input watcher + stop hotkey

**Files:** Create `src/userinput.rs`; Test `tests/userinput.rs`

**Interfaces:**
- Produces: `pub enum InputSignal { UserInput { hwnd: isize /* root window */, t_ms: u64 }, StopHotkey }`; `pub fn start_watcher(tx: std::sync::mpsc::Sender<InputSignal>) -> anyhow::Result<()>` — dedicated thread with message loop; `WH_MOUSE_LL` (button down/up, wheel, and moves) → root of `WindowFromPoint`; `WH_KEYBOARD_LL` key down → root of `GetForegroundWindow`; skip events with `LLMHF_INJECTED`/`LLKHF_INJECTED`; mouse-move signals throttled to one per 100 ms per window; always `CallNextHookEx`; `RegisterHotKey(MOD_CONTROL|MOD_ALT|MOD_NOREPEAT, VK_PAUSE)` → `StopHotkey`. `pub fn classify_mouse(msg: u32) -> bool` (pure: which `WM_*` count as user activity — all of WM_MOUSEMOVE, L/R/M BUTTONDOWN/UP, MOUSEWHEEL, MOUSEHWHEEL).

- [ ] **Step 1: Failing tests:** pure `classify_mouse_messages`; desktop `#[ignore="desktop-manual"] manual_click_on_fixture` — prints "clique na janela vermelha em 10 s", asserts a `UserInput` with the fixture hwnd arrives (run only by a person: `cargo test --test userinput -- --ignored manual`).
- [ ] **Step 2–4:** run (fail) → implement → run pure test passes; run the manual one once and record the result in the commit message.
- [ ] **Step 5: Commit** `feat: observe user input and stop hotkey`

---

### Task 8: Border overlay

**Files:** Create `src/overlay.rs`; Test `tests/overlay.rs`

**Interfaces:**
- Consumes: `Config`, `BorderLevel::thickness`, `parse_color` (Task 2), `window_info` (Task 3).
- Produces: `pub struct Overlay` with `pub fn start() -> anyhow::Result<Overlay>` (own UI thread); `pub fn set_targets(&self, hwnds: Vec<isize>)`; `pub fn set_style(&self, color: (u8,u8,u8), level: BorderLevel)`; `pub fn pulse(&self, hwnd: isize)` (level `forte` only: 300 ms brighter); `pub fn borders(&self) -> Vec<(isize, Rect)>` (current outer rect drawn per target, for tests). Each target gets one window of class `agentseat_border`: `WS_POPUP`, ex-style `WS_EX_LAYERED|WS_EX_TRANSPARENT|WS_EX_TOOLWINDOW|WS_EX_NOACTIVATE`, region = outer rect minus inner rect (`CreateRectRgn` + `CombineRgn RGN_DIFF`), shown with `SW_SHOWNOACTIVATE`, z-order directly above the target (`hWndInsertAfter` = `GetWindow(target, GW_HWNDPREV)`, or `HWND_TOP` without activation if none). Follow moves/resizes/z changes via `SetWinEventHook(EVENT_OBJECT_LOCATIONCHANGE, EVENT_SYSTEM_FOREGROUND, EVENT_OBJECT_REORDER)`; hide while target minimized or cloaked; level `off` → no windows.

- [ ] **Step 1: Failing desktop tests:** `border_surrounds_target` (fixture at 200,200 400x300, level normal → one border rect = target extended frame grown by 4 on each side), `border_follows_move` (`SetWindowPos` fixture to 600,300 → within 100 ms border rect follows), `off_has_no_border`, `border_never_takes_focus` (foreground hwnd unchanged after `set_targets`), `clicks_pass_through` (`WindowFromPoint` at a border pixel returns the fixture or the window behind, never an `agentseat_border`).
- [ ] **Step 2–4:** run (fail) → implement → run (5 passed).
- [ ] **Step 5: Commit** `feat: seat border`

---

### Task 9: Tools, daemon, bridge

**Files:** Create `src/tools.rs`, `src/daemon.rs`, `src/bridge.rs`; modify `src/main.rs`; Test `tests/e2e.rs`

**Interfaces:**
- Consumes: everything above.
- Produces:
  - `pub struct State { pub seats: Mutex<Seats>, pub captures: Mutex<HashMap<SeatId, Capture>>, pub overlay: Overlay, pub config: Mutex<Config> }`.
  - Tools (all pt-BR descriptions; `seat` args are `SeatId`):
    - `windows {query?: string}` → JSON list of `WinInfo` (text).
    - `take {hwnd: integer}` → starts `Capture`, adds border, returns `{seat, title, rect, monitor}`; error if hwnd not a listed window.
    - `release {seat}`; `seats {}`.
    - `frame {seat, region?: {x,y,w,h}, max_px?: integer=1280, quality?: integer=70}` → image + text `"assento N, quadro de Xms atrás, WxH"`; minimized → error "janela minimizada"; `is_blank` → text warning "quadro vazio (janela minimizada ou conteúdo protegido)".
    - `wait_change {seat, region?, threshold?: number=0.01, timeout_ms?: integer=10000}` → returns the first frame whose `diff_score` vs the frame at call time ≥ threshold (image) or text "nada mudou em Nms"; returns early with the event text if the user takes over.
    - `clip {seat, seconds?: integer=3, frames?: integer=4}` → images oldest first.
    - `events {}` → pending events text (also delivered via footer).
    - `style {color?: string, level?: string, grace_ms?: integer}` → saves config, applies to overlay and `Seats::set_grace`.
  - Footer: `drain_events(session.id)` joined with `describe()`, prefixed `"AVISOS:\n"`.
  - Daemon: `pub fn run_daemon() -> anyhow::Result<()>` — single instance (named mutex `Local\agentseat-daemon`; second instance exits 0); pipe `\\.\pipe\agentseat` with DACL from SDDL `D:P(A;;GA;;;<current user SID>)` + `PIPE_REJECT_REMOTE_CLIENTS`; thread per connection running `serve_session`; on disconnect `release_owner`; a 100 ms ticker thread calls `Seats::tick` (alive = `IsWindow`) and feeds `userinput` signals; overlay targets = all seats.
  - Bridge: `pub fn run_bridge() -> anyhow::Result<()>` — connect to pipe; if absent, spawn current exe with `serve` (`DETACHED_PROCESS|CREATE_NO_WINDOW`) and retry every 100 ms up to 3 s; copy stdin→pipe and pipe→stdout line by line; on pipe EOF/error, answer every request id forwarded but not yet answered with JSON-RPC error -32000 "agentseat parou" and exit 1.
  - `main.rs`: `agentseat serve` | `agentseat mcp` | `--version`; first line of `serve` sets `SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2)`.

- [ ] **Step 1: Failing tests in `tests/e2e.rs`:** `bridge_starts_daemon_and_lists_tools` (spawn `target/debug/agentseat mcp`, send initialize + tools/list → tool names exactly `windows take release seats frame wait_change clip events style`); `bridge_reports_dead_daemon` (start bridge, send `tools/call windows`, kill daemon process via its pid from `Local\agentseat-daemon`… simpler: test-only env `AGENTSEAT_PIPE=\\.\pipe\agentseat-test-<pid>` honored by both sides, run daemon in-process thread, drop it mid-request → bridge prints error -32000 for id and exits 1); desktop `take_frame_flow` (fixture red → `windows {query:"agentseat-fixture-E"}` → `take` → `frame` returns an image whose decoded center is red → `seats` lists it → `release` → `seats` empty); `second_session_cannot_take`.
- [ ] **Step 2: Run** `cargo test --test e2e -- --include-ignored` — fails.
- [ ] **Step 3: Implement** (`AGENTSEAT_PIPE` env overrides the pipe name everywhere; mutex name derived from it).
- [ ] **Step 4: Run all:** `cargo test -- --include-ignored` (skip `manual`) — all pass; `cargo clippy -- -D warnings` clean; `cargo deny check licenses` ok.
- [ ] **Step 5: Commit** `feat: tools, daemon and bridge`

---

### Task 10: Docs, real-client check, publish

**Files:** Create `README.md` (pt-BR: what it is, install `cargo install --path .`, `claude mcp add agentseat -- agentseat mcp`, Codex `[mcp_servers.agentseat] command="agentseat" args=["mcp"]`, tools table, border levels, takeover behaviour, stop hotkey, roadmap M2–M6, "Agradecimentos/referências": open-computer-use (MIT), ProtoInput (MIT), Nucleus Co-op (ideias), Win32CaptureSample).

- [ ] **Step 1: Release build** `cargo build --release`; install; register in Claude Code.
- [ ] **Step 2: Real check in a fresh Claude Code session:** ask it to find Notepad by name, take it, describe the frame, then the human clicks in Notepad → next tool result shows the AVISOS takeover line; after 3 s idle, `events` shows "pode continuar". Record what happened in the commit message.
- [ ] **Step 3: Privacy scan** `git grep -nIiE "users\\\\|@gmail|[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+"` — nothing personal.
- [ ] **Step 4: Commit, create public repo `agentseat` on the user's GitHub account, push.**

---

## Desvios registrados durante a execução

- **Borda (Task 8):** segue a janela por consulta a cada 30 ms em vez de `SetWinEventHook`. Mais simples, e o teste
  `border_follows_move` prova que a borda acompanha em até 100 ms.
- **Lista de janelas (Task 3):** janelas com dono (`GW_OWNER`, ex.: diálogos) ficam fora de `windows`, para a lista
  mostrar só janelas principais.
- **Parada geral (Task 4, revisão):** a parada é um estado global; o controle do usuário por assento continua valendo
  por baixo, então desfazer a parada nunca devolve à IA uma janela em que o usuário ainda está.
- **Avisos:** o título da janela entra no rodapé `AVISOS` (Task 9), não em `Event::describe`.
- **Ponte (Task 9):** uma thread só faz toda a E/S do pipe, lendo só o que `PeekNamedPipe` diz que chegou: um handle
  de pipe síncrono atende uma operação por vez, e uma leitura bloqueada travava toda escrita.
- **Daemon (Task 9):** encerra sozinho após 10 min sem sessão (`AGENTSEAT_IDLE_EXIT_MS`).

## Verificação real (2026-12-01)

- Sessão nova do Claude Code (sonnet, sem contexto) achou o Bloco de Notas pelo nome, pegou como assento, leu o texto
  exato do quadro e devolveu o assento.
- Uma pessoa clicou e digitou no Bloco de Notas segurado pela IA: `AVISOS` trouxe "o usuário assumiu o assento 1" na
  hora e "o usuário largou o assento 1: pode continuar" 3 s depois que ela parou. Isso cobre o caminho real dos hooks
  (`userinput`) até o aviso, que o teste `manual` deixava em aberto.
