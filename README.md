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
> banned**. agentseat refuses games with a known anti-cheat (EasyAntiCheat, BattlEye, Vanguard and others), but
> that list is not complete and an online game may ban without one. Use it only in offline games, at your own risk.

## Status

**M1 (core) is done:** find windows by name, take one as a seat, see it live (continuous capture, wait for a change,
clip of the last seconds), a configurable border, a notice when you take the window over, a global stop.
**M2 (regular apps) is done:** the AI reads the window's controls (accessibility tree) and presses, fills, toggles
and scrolls them, and clicks, types and presses keys, all in the background: your cursor, keyboard and front window
stay yours. Games come next (see *Roadmap*).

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
| `take {hwnd}` | Takes the window as a seat: starts the continuous capture and shows the border |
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

**Border:** `off`, `sutil` (subtle, 2 px), `normal` (4 px, default), `forte` (strong, 6 px, pulses on actions). Color
`#RRGGBB` or a Portuguese name: `laranja` (orange, default), `vermelho`, `verde`, `azul`, `roxo`, `amarelo`, `branco`,
`ciano`, `rosa`. Ask the AI ("make the border blue and subtle") or edit `%APPDATA%\agentseat\config.json`.

**You take over:** clicking or typing in the AI's window pauses its actions there; after `grace_ms` (default 3000)
without you touching it, it resumes and is told so. agentseat only **observes** your mouse and keyboard; it never
blocks or injects anything.

**Your front window stays yours:** while an AI action runs, the AI's window cannot be activated, so a clicked
control never brings it to the front or cancels what you are doing (a drag, a menu). Some apps read the real
keyboard for shortcuts (`ctrl+s`); for those the AI uses `ui_act` on the menu or button instead.

**Global stop:** `Ctrl+Alt+Pause` pauses everything; press again to undo.

## Roadmap

1. **Core** (done).
2. **Regular apps** (done): click, type and read the accessibility tree, in the background.
3. Games: an injected DLL gives the game a keyboard, mouse and gamepad of its own and makes it believe it has focus
   (refuses processes with anti-cheat).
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
