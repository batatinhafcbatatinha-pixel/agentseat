# agentseat M2 (apps) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The AI clicks, types, presses keys and drives controls in a regular Windows app it holds as a seat, in the background: the user's cursor, keyboard and foreground window never change.

**Architecture:** Two delivery paths, both per window. (1) UI Automation: `ui_tree` snapshots the seat's accessibility tree into numbered elements; `ui_act` runs a pattern on one (Invoke, Value, Toggle, ExpandCollapse, SelectionItem, Scroll). (2) Window messages: `click`, `type`, `key` post `WM_*BUTTON*`, `WM_CHAR`, `WM_KEYDOWN/UP` to the right child window found inside the seat's own hierarchy (never by screen z-order, so a window of the user's on top is never hit). Every action first checks `Seats::can_act` and pulses the border.

**Tech Stack:** as M1; `windows` features `Win32_UI_Accessibility`, `Win32_System_Com`, `Win32_System_Variant`, `Win32_System_Ole`.

**Spec:** `docs/superpowers/specs/2026-12-01-agentseat-design.md` (faixa 1, Apps) and M1 plan Global Constraints.

## Global Constraints

- Everything in M1's Global Constraints still holds. Still forbidden: `SendInput`, `mouse_event`, `keybd_event`, `SetCursorPos`, UIA `SetFocus` (it activates the window), and `SetForegroundWindow` except in `winmsg::guard_foreground`, which only gives the foreground back to the window the person was using when an action made the seat's app jump to the front.
- Every action tool refuses with `can_act`'s text when the user holds the seat or the global stop is on.
- Coordinates for `click` are pixels of the seat's frame as `frame` returns it at full size (origin = top-left of the extended frame bounds).
- `ui_tree` defaults: at most 300 elements, depth 25; elements outside the window or off-screen are skipped.

## Review Focus

1. A window of the user's overlaps the seat at the click point → the click still reaches the seat's control (hierarchy search, not `WindowFromPoint`). (Task 2 test.)
2. `ui_act` on a stale index (tree changed, control gone) → error "elemento N não existe mais; chame ui_tree de novo", nothing else happens. (Task 3 test.)
3. After any action the foreground window and the cursor position are unchanged. (Task 4 e2e test.)
4. Shortcuts with modifiers (`ctrl+s`) by message may be ignored by apps that read the real keyboard state → `key` says so in its description and reply; `ui_act` is the fallback. (Task 2 note + reply text.)
5. Huge trees (browsers, IDEs) → capped at `max_nodes`, reply says "lista cortada em N elementos". (Task 3 test with a 500-button fixture.)

---

## File Structure

```
src/winmsg.rs      key-spec parsing (pure), child-at-point search, post click/char/key
src/uia.rs         UIA snapshot (UiNode list + element handles) and pattern actions
src/tools_app.rs   MCP tools ui_tree, ui_act, click, type, key (registered by tools::all)
tests/support/     fixture gains `spawn_form`: a window with a BUTTON "Aperte", an EDIT and a CHECKBOX "Marcar",
                   counting BN_CLICKED; reads back edit text / check state
tests/winmsg.rs, tests/uia.rs, tests/apps_e2e.rs
```

### Task 1: Form fixture

`support::spawn_form(title, rect) -> Form` with `Form::hwnd()`, `button_hwnd()`, `edit_hwnd()`, `check_hwnd()`, `clicks() -> u32` (BN_CLICKED of the button), `edit_text() -> String` (`GetWindowTextW`), `checked() -> bool` (`BM_GETCHECK`). Button at client (20,20) 120x30 text "Aperte"; edit at (20,70) 300x24; checkbox at (20,110) 150x24 "Marcar". Shown with `SW_SHOWNOACTIVATE`. Commit with Task 2.

### Task 2: Window messages

**Interfaces (src/winmsg.rs):**
- `pub struct KeyStroke { pub vk: u16, pub ctrl: bool, pub shift: bool, pub alt: bool }`
- `pub fn parse_keys(spec: &str) -> Result<Vec<KeyStroke>, String>` — space-separated chords, `+` inside a chord: `"ctrl+s"`, `"enter"`, `"alt+f4"`, `"shift+tab tab"`; names: enter esc tab space backspace delete insert home end pageup pagedown up down left right f1–f24, a–z, 0–9; unknown → `Err("tecla desconhecida: X")`.
- `pub fn child_at(top: isize, screen_x: i32, screen_y: i32) -> isize` — deepest visible, enabled child of `top` containing the point, by `ChildWindowFromPointEx(CWP_SKIPINVISIBLE|CWP_SKIPTRANSPARENT)` repeated; `top` itself when none.
- `pub fn post_click(top: isize, fx: i32, fy: i32, button: Button, double: bool) -> Result<isize, String>` (`Button::{Left, Right, Middle}`); frame coords → screen via `frame_rect(top)`; target = `child_at`; client coords via `ScreenToClient`; posts `WM_MOUSEMOVE`, down, up (and `WM_*BUTTONDBLCLK` + up for double) with `MK_*` flags; returns the target hwnd.
- `pub fn post_text(target: isize, text: &str)` — one `WM_CHAR` per UTF-16 unit; `\n` → `\r`.
- `pub fn post_keys(target: isize, keys: &[KeyStroke])` — `WM_KEYDOWN`/`WM_KEYUP` (`WM_SYSKEYDOWN/UP` with alt) with scan code and repeat/transition bits in lParam; modifiers sent as their own key messages around the key.
- `pub fn focus_target(top: isize) -> isize` — `GetGUIThreadInfo(thread of top).hwndFocus` if it is `top` or a descendant, else `top`.

- [ ] Tests (pure): `parse_chords`, `parse_errors`. Desktop: `click_reaches_button` (form button center → `clicks()==1`), `click_through_user_window` (another fixture placed over the button; click → still `clicks()==1`), `type_into_edit` (`post_text(edit,"olá mundo")` → `edit_text()=="olá mundo"`), `backspace_key` (type "abc", `post_keys(edit, parse_keys("backspace"))` → "ab"), `no_focus_or_cursor_change` (foreground and `GetCursorPos` equal before/after all of the above).
- [ ] Run → fail, implement, run → pass. Commit `feat: background window messages`.

### Task 3: UI Automation

**Interfaces (src/uia.rs):**
- `#[derive(Serialize, Clone)] pub struct UiNode { pub id: u32, pub depth: u32, pub kind: String /* "Button", "Edit"… */, pub name: String, pub value: Option<String>, pub rect: Rect /* frame pixels */, pub actions: Vec<&'static str> /* subset of invoke set_value toggle expand collapse select scroll_up scroll_down */, pub enabled: bool }`
- `pub struct UiSnapshot { pub nodes: Vec<UiNode>, pub truncated: bool, /* + element handles, runtime ids */ }`
- `pub fn snapshot(top: isize, max_nodes: usize, max_depth: u32) -> anyhow::Result<UiSnapshot>` (MTA COM per thread, `CUIAutomation`, `ElementFromHandle`, control-view walker with a cache request; rect converted to frame pixels; ids from 1 in walk order).
- `pub fn act(snap: &UiSnapshot, id: u32, action: &str, value: Option<&str>) -> Result<String, String>` — re-checks the element (runtime id still resolves); errors: `"elemento {id} não existe"`, `"elemento {id} não existe mais; chame ui_tree de novo"`, `"elemento {id} não aceita {action}"`.
- `pub fn render(nodes: &[UiNode]) -> String` — one line per node, indented by depth: `[3] Button "Aperte" (20,52 120x30) invoke`; value shown as `= "..."`.

- [ ] Tests (desktop): `tree_lists_form_controls` (has Button "Aperte" with invoke, Edit with set_value, CheckBox "Marcar" with toggle), `invoke_button`, `set_value_edit`, `toggle_checkbox`, `stale_element_refused` (destroy the button, act → the stale text), `big_tree_truncated` (form with 500 buttons, max 300 → `truncated`, 300 nodes). Pure: `render_format`.
- [ ] Run → fail, implement, run → pass. Commit `feat: UI Automation snapshot and actions`.

### Task 4: Tools

**Interfaces (src/tools_app.rs):** tools (pt-BR descriptions) registered after `style` in `tools::all`; `State` gains `ui: Mutex<HashMap<SeatId, UiSnapshot>>` (dropped with the seat).
- `ui_tree {seat, max_nodes?=300}` → `render` text (+ "lista cortada em N elementos").
- `ui_act {seat, element, action, value?}`.
- `click {seat, x, y, button?="left", double?=false}`.
- `type {seat, text, element?}` → target = element's native window when given (from the snapshot), else `focus_target`.
- `key {seat, keys, element?}` → same targeting; reply reminds that modifier shortcuts may be ignored and suggests `ui_act`.
- All five: `can_act` first (refusal text as the error), `overlay.pulse(hwnd)` after.

- [ ] Tests `tests/apps_e2e.rs` through the bridge: `tree_then_invoke` (ui_tree contains "Aperte"; ui_act invoke → `clicks()==1`), `click_and_type` (click edit, type "teste" → `edit_text()=="teste"`), `refused_while_user_holds` (in-process: build `State`, take the form, `seats.user_input(hwnd, now)`, call `UiAct` → error with the user text), `focus_and_cursor_untouched` (foreground + cursor unchanged after the flow). Tool list test updated to 14 names.
- [ ] Run all tests, clippy clean, commit `feat: app tools`.

### Task 5: Real check, docs, push

- [ ] Fresh headless Claude Code session (sonnet): in Notepad held as a seat, type a sentence, select all with `ui_act`/keys, confirm by `frame`; the person meanwhile uses another window. Record in this plan.
- [ ] READMEs (en + pt-BR): tools table + "Status" for M2; push.

## Desvios e achados durante a execução

- A trava (`LockSetForegroundWindow`) não basta: um controle clicado chama `SetFocus` e um `Invoke` de botão WinForms
  ativa o formulário, e até uma ativação breve cancela o arrasto da pessoa. `winmsg::guard_foreground` deixa a janela
  do assento `WS_EX_NOACTIVATE` durante a ação e 150 ms depois (o estilo original volta), trava o foreground e, se o
  app ainda vier para frente, devolve o foreground à janela da pessoa (único `SetForegroundWindow`, só para devolver).
- `click` espera o app tratar o clique (captura do mouse solta): caracteres postados durante a seleção do edit se perdiam.
- Janela nunca ativada não tem controle com foco: teclas e texto vão para a maior caixa de texto dela (Bloco de Notas
  do Windows 11: `RichEditD2DPT`). `key enter` por mensagem não quebra linha ali; `type` com `\n` sim.
- `ui_tree` escapa quebras de linha e aspas e corta valores em 200 caracteres.
- Testes que olham o cursor ou a janela da frente só afirmam quando a pessoa não mexeu no PC durante o teste.

## Verificação real (2026-12-01)

- Bloco de Notas do Windows 11 (outro processo, WinUI): `type` em segundo plano entrou no documento; `ui_tree` leu o texto.
- Formulário WinForms em outro processo, com a janela da pessoa na frente: clique, digitação e 5 `invoke` seguidos sem
  roubar a frente. A pessoa arrastou abas do Firefox durante 30 s de ações (clique + digitar + botão a cada 0,3 s): o
  arrasto nunca foi interrompido.
- Sessão nova do Claude Code (sonnet, sem contexto) achou o formulário pelo nome, pegou como assento, preencheu o campo
  com `ui_act set_value`, apertou o botão, confirmou por `ui_tree` e `frame` e devolveu o assento.
