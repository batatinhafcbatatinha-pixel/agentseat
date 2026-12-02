# agentseat

**English** | [Português (Brasil)](docs/README.pt-BR.md)

A seat for the AI on your PC: it uses **one window** while you use the rest.

Ultrawide monitor: the AI opens a game on the left side to check the graphics, while you watch a video on the right.
It never touches your cursor, your keyboard or your focus. If you click into its window, it pauses right away and
resumes on its own a few seconds after you stop.

An [MCP](https://modelcontextprotocol.io) server in Rust for Windows 10/11 (x64). Works with Claude Code, Codex and
any MCP client.

> [!WARNING]
> **Do not use agentseat in online games.** To play a game it injects a DLL into the game process and changes how
> the game reads input. Anti-cheat systems and game rules may see this as cheating, and **your account can be
> banned**. By default agentseat refuses games with a known anti-cheat (EasyAntiCheat, BattlEye, Vanguard and
> others), but that list is not complete and an online game may ban without one. Use it only in offline games, at your own risk.

## Status

**M1 (core) is done:** find windows by name, take one as a seat, see it live (continuous capture, wait for a change,
clip of the last seconds), a configurable border, a notice when you take the window over, a global stop.
**M2 (regular apps) is done:** the AI reads the window's controls (accessibility tree) and presses, fills, toggles
and scrolls them, and clicks, types and presses keys, all in the background: your cursor, keyboard and front window
stay yours.
**M3 (games) is done:** the AI opens a game on part of the monitor (left half by default) and plays it with a
keyboard, mouse and Xbox pad of its own, injected into the game, while you keep yours and use the rest of the PC.
Tested with three recompiled console games (Xbox 360, PSP and Xbox): menus, title screens and a fight.

## Install

```
cargo install --path .
```

Claude Code:

```
claude mcp add agentseat -- agentseat mcp
```

Codex (`~/.codex/config.toml`):

```toml
[mcp_servers.agentseat]
command = "agentseat"
args = ["mcp"]
```

The client launches `agentseat mcp`, a thin bridge; it starts the single server of the PC (`agentseat serve`) if it
is not running. Several clients at once share that server. It shuts down by itself after 10 minutes with no client.

## Tools

Tool descriptions and messages are in Portuguese (pt-BR) for now; the models handle them fine.

| Tool | What it does |
| --- | --- |
| `windows {query?}` | Lists windows (title, process, monitor, position); `query` filters by words, accent-insensitive |
| `take {hwnd, game?}` | Takes the window as a seat: starts the continuous capture and shows the border. `game: true` gives a running game the AI's own input |
| `release {seat}` / `seats` | Gives a seat back / lists this session's seats and their state |
| `frame {seat, region?, max_px?, quality?}` | The latest frame, no waiting (JPEG, longest side 1280 by default) |
| `wait_change {seat, region?, threshold?, timeout_ms?}` | Waits until the image changes; returns early if you take the window over |
| `clip {seat, seconds?, frames?}` | A few key frames from the last seconds |
| `events` | Pending notices (they also come with every answer, under `AVISOS`) |
| `style {color?, level?, grace_ms?}` | Border color and level, time before resuming after you; saved |
| `ui_tree {seat, max_nodes?}` | The window's controls, numbered: kind, name, value, position, accepted actions |
| `ui_act {seat, element, action, value?}` | `invoke`, `set_value`, `toggle`, `expand`, `collapse`, `select`, `scroll_up`, `scroll_down` |
| `click {seat, x, y, button?, double?}` | Clicks a point of the frame, by window message: your cursor does not move |
| `type {seat, text, element?}` | Types text into the focused control (or a `ui_tree` element) |
| `key {seat, keys, element?}` | Keys and chords: `"enter"`, `"ctrl+a backspace"`, `"shift+tab"` |
| `launch {exe, args?, cwd?, env?, area?, game?}` | Opens a program in the background (never in front), places it (`left` half by default) and takes it; for games, injects the AI's input |
| `place {seat, area}` | Moves and sizes the window without activating it: `left`, `right`, `top`, `bottom`, `full` or `{x,y,w,h}` |
| `press {seat, keys, ms?}` | Game keys: each chord held `ms` (default 80) and released |
| `key_down` / `key_up {seat, key}` | Holds / releases a game key (walk, accelerate) |
| `mouse {seat, action, x?, y?, dx?, dy?, button?}` | The game's own mouse: move to a point or by deltas (aiming), down, up, click |
| `pad {seat, buttons?, lx?, ly?, rx?, ry?, lt?, rt?, ms?}` | The game's own Xbox pad: buttons, sticks (-1..1), triggers (0..1) |
| `release_all {seat}` | Lets go of every key, button and stick |

**Border:** drawn around the window; when the window fills a screen edge or half, inside its edge instead.  `off`, `subtle` (2 px), `normal` (4 px, default), `strong` (6 px, pulses on actions). Color `#RRGGBB` or
`orange` (default), `red`, `green`, `blue`, `purple`, `yellow`, `white`, `cyan`, `pink`. Ask the AI ("make the border
blue and subtle") or edit `%APPDATA%\agentseat\config.json`.

**You take over:** clicking or typing in the AI's window pauses its actions there; after `grace_ms` (default 3000)
without you touching it, it resumes and is told so. agentseat only **observes** your mouse and keyboard; it never
blocks or injects anything.

**Your front window stays yours:** while an AI action runs, the AI's window cannot be activated, so a clicked
control never brings it to the front or cancels what you are doing (a drag, a menu). Some apps read the real
keyboard for shortcuts (`ctrl+s`); for those the AI uses `ui_act` on the menu or button instead, or takes the window
with `game: true` (Chrome, VS Code and other Electron apps ignore keys while not in front, and work this way; give the AI's Chrome its own `--user-data-dir`
so it is a browser of its own, apart from yours).

**Games:** agentseat injects a small DLL into the game. While the AI plays, the game believes it has focus and
reads the AI's keys, mouse and pad (key state, raw input, XInput, even when loaded by SDL), never yours. Your
cursor is never moved or confined. When you click into the game it is yours at once: the DLL steps aside and the
game reads your real input; when you leave, the AI resumes. 64-bit games only. See the warning at the top.

**Games with anti-cheat** are refused by default. Only you can allow them, at your own risk, by adding
`"allow_anticheat": true` to `%APPDATA%\agentseat\config.json`: no tool changes this setting, so the AI cannot turn it
on. With it on, agentseat enters the game anyway and shows **you** a warning box naming the anti-cheat it found. Most
anti-cheats block or detect the injection: expect the game to close, and an online account to be banned.

**Global stop:** `Ctrl+Alt+Pause` pauses everything; press again to undo.

## Roadmap

1. **Core** (done).
2. **Regular apps** (done): click, type and read the accessibility tree, in the background.
3. **Games** (done): an injected DLL gives the game a keyboard, mouse and gamepad of its own and makes it believe
   it has focus (refuses processes with anti-cheat).
4. Local OCR and reflexes (hold a key until something shows up on screen, precisely timed sequences).
5. The AI's own browser through the Chrome DevTools Protocol.
6. Extras: ghost cursor, session recording, several agents with seats of their own.

## Development

```
cargo test                                       # tests that need no desktop
cargo test -- --include-ignored --skip manual    # all of them, in a Windows session with a desktop
cargo test --test userinput -- --ignored manual  # needs a person clicking
```

Design and plan: [`docs/superpowers/specs/`](docs/superpowers/specs/) and
[`docs/superpowers/plans/`](docs/superpowers/plans/) (in Portuguese).

## Related

Part of our AI tools: [ai-tools](https://github.com/batatinhafcbatatinha-pixel/ai-tools) (the agent team
`team.py`, skills and an index of the tools we use).

## References and thanks

Our own code (MIT license). Studied as references, no code copied:
[open-computer-use](https://github.com/iFurySt/open-computer-use) (MIT, non-intrusive computer use through
accessibility), [ProtoInput](https://github.com/Ilyaki/ProtoInput) (MIT, per-window input for games),
[Nucleus Co-op](https://github.com/SplitScreen-Me/splitscreenme-nucleus) (ideas only) and
[Win32CaptureSample](https://github.com/robmikh/Win32CaptureSample) (Windows Graphics Capture).
