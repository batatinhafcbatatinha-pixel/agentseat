//! M2 tools: drive a regular app in the background (UI Automation and window messages).
use crate::mcp::ToolResult;
use crate::seats::SeatId;
use crate::tool;
use crate::tools::State;
use crate::uia::{act, render, snapshot};
use crate::winmsg::{focus_target, guard_foreground, parse_keys, post_click, post_keys, post_text, Button};
use serde_json::{json, Value};

/// Own seat that the AI may act on right now: `(seat, hwnd)`, or the refusal as a tool error.
fn gate(st: &State, owner: u64, args: &Value) -> Result<(SeatId, isize), ToolResult> {
    let (id, h) = st.own_seat(owner, args).map_err(ToolResult::error)?;
    st.seats.lock().unwrap().can_act(id).map_err(ToolResult::error)?;
    Ok((id, h))
}

/// Chromium and Electron apps need the game lane: told in the reply of every key or click tool.
pub(crate) const CHROMIUM_HINT: &str = "esta janela é Chromium/Electron (Chrome, Edge, VS Code, Discord...): ela ignora teclas enviadas enquanto não está na frente, e um clique pode trazê-la para a frente e tirar o usuário do que ele faz. Devolva o assento e pegue de novo com `take {hwnd, game: true}`; aí `type`, `press` e `mouse` funcionam em segundo plano.";

/// The Chromium warning when the seat is such a window taken without `game: true`.
fn chromium_warning(st: &State, id: SeatId, h: isize) -> Option<&'static str> {
    (crate::winlist::is_chromium(h) && !st.games.lock().unwrap().contains_key(&id)).then_some(CHROMIUM_HINT)
}

fn with_warning(text: String, w: Option<&str>) -> ToolResult {
    match w {
        Some(w) => ToolResult::text(format!("{text}
ATENÇÃO: {w}")),
        None => ToolResult::text(text),
    }
}

fn pulse(st: &State, h: isize) {
    if let Some(o) = &st.overlay {
        o.pulse(h);
    }
}

/// Where typed text and keys go: the element's own window when given, else the focused child.
fn key_target(st: &State, id: SeatId, h: isize, args: &Value) -> Result<isize, ToolResult> {
    match args["element"].as_u64() {
        None => Ok(focus_target(h)),
        Some(e) => {
            let ui = st.ui.lock().unwrap();
            let snap = ui.get(&id).ok_or_else(|| ToolResult::error("chame ui_tree antes de usar `element`"))?;
            snap.native_hwnd(e as u32).ok_or_else(|| {
                ToolResult::error(format!("elemento {e} não tem janela própria; use ui_act set_value ou clique nele antes"))
            })
        }
    }
}

tool!(UiTree, "ui_tree",
    "Lista os controles da janela do assento (botões, campos, caixas, menus...), numerados, com tipo, nome, valor, posição em pixels do quadro e as ações que cada um aceita. Use os números em `ui_act`. Funciona em segundo plano.",
    json!({"type": "object", "properties": {"seat": {"type": "integer"}, "max_nodes": {"type": "integer"}}, "required": ["seat"]}),
    |st, ses, args| {
        let (id, h) = match st.own_seat(ses.id, &args) { Ok(v) => v, Err(e) => return ToolResult::error(e) };
        let max = args["max_nodes"].as_u64().unwrap_or(300).clamp(10, 2000) as usize;
        let snap = match snapshot(h, max, 25) {
            Ok(s) => s,
            Err(e) => return ToolResult::error(format!("{e:#}")),
        };
        let mut text = if snap.nodes.is_empty() { "nenhum controle acessível nesta janela (use click/type/key)\n".to_string() } else { render(&snap.nodes) };
        if snap.truncated {
            text.push_str(&format!("(lista cortada em {} elementos; aumente max_nodes)\n", snap.nodes.len()));
        }
        st.ui.lock().unwrap().insert(id, snap);
        ToolResult::text(text)
    });

tool!(UiAct, "ui_act",
    "Executa uma ação num controle do último `ui_tree`: invoke (apertar), set_value (com `value`), toggle, expand, collapse, select, scroll_up, scroll_down. Não mexe no mouse, no teclado nem no foco do usuário.",
    json!({"type": "object", "properties": {"seat": {"type": "integer"}, "element": {"type": "integer"},
           "action": {"type": "string", "enum": ["invoke", "set_value", "toggle", "expand", "collapse", "select", "scroll_up", "scroll_down"]},
           "value": {"type": "string"}}, "required": ["seat", "element", "action"]}),
    |st, ses, args| {
        let (id, h) = match gate(st, ses.id, &args) { Ok(v) => v, Err(e) => return e };
        let Some(el) = args["element"].as_u64() else { return ToolResult::error("informe `element`") };
        let ui = st.ui.lock().unwrap();
        let Some(snap) = ui.get(&id) else { return ToolResult::error("chame ui_tree antes") };
        let r = guard_foreground(h, || act(snap, el as u32, args["action"].as_str().unwrap_or(""), args["value"].as_str()));
        drop(ui);
        pulse(st, h);
        match r { Ok(t) => ToolResult::text(t), Err(e) => ToolResult::error(e) }
    });

tool!(Click, "click",
    "Clica no ponto (x, y) em pixels do quadro do assento (como `frame` mostra em tamanho original), por mensagem à janela: o cursor do usuário não se move. Em Chromium/Electron (Chrome, Edge, VS Code, Discord...) é recusado: pegue a janela com `take {hwnd, game: true}` e use `mouse`. `button` left/right/middle, `double` para clique duplo.",
    json!({"type": "object", "properties": {"seat": {"type": "integer"}, "x": {"type": "integer"}, "y": {"type": "integer"},
           "button": {"type": "string", "enum": ["left", "right", "middle"]}, "double": {"type": "boolean"}}, "required": ["seat", "x", "y"]}),
    |st, ses, args| {
        let (id, h) = match gate(st, ses.id, &args) { Ok(v) => v, Err(e) => return e };
        let (Some(x), Some(y)) = (args["x"].as_i64(), args["y"].as_i64()) else { return ToolResult::error("informe `x` e `y`") };
        if let Some(w) = chromium_warning(st, id, h) {
            return ToolResult::error(format!("clique recusado: {w}"));
        }
        let button = match args["button"].as_str().unwrap_or("left") {
            "left" => Button::Left,
            "right" => Button::Right,
            "middle" => Button::Middle,
            b => return ToolResult::error(format!("botão desconhecido: {b}")),
        };
        let r = guard_foreground(h, || post_click(h, x as i32, y as i32, button, args["double"].as_bool().unwrap_or(false)));
        pulse(st, h);
        match r {
            Ok(_) => ToolResult::text(format!("clique em ({x},{y}) enviado")),
            Err(e) => ToolResult::error(e),
        }
    });

tool!(TypeText, "type",
    "Digita `text` na janela do assento (no controle com foco dela, ou no `element` do último ui_tree), em segundo plano. Para trocar o conteúdo inteiro de um campo, prefira ui_act set_value. Em Chromium/Electron (Chrome, Edge, VS Code, Discord...) só funciona com o assento pego com `take {hwnd, game: true}`.",
    json!({"type": "object", "properties": {"seat": {"type": "integer"}, "text": {"type": "string"}, "element": {"type": "integer"}}, "required": ["seat", "text"]}),
    |st, ses, args| {
        let (id, h) = match gate(st, ses.id, &args) { Ok(v) => v, Err(e) => return e };
        let target = match key_target(st, id, h, &args) { Ok(t) => t, Err(e) => return e };
        let text = args["text"].as_str().unwrap_or("");
        guard_foreground(h, || post_text(target, text));
        pulse(st, h);
        with_warning(format!("{} caracteres enviados", text.chars().count()), chromium_warning(st, id, h))
    });

tool!(Key, "key",
    "Aperta teclas na janela do assento, em segundo plano: acordes separados por espaço, teclas do acorde por +. Ex.: \"enter\", \"ctrl+a backspace\", \"shift+tab\", \"f5\". Para quebrar linha num texto, prefira `type` com \n. Atalhos com ctrl/alt/shift podem ser ignorados por apps que leem o teclado real; nesse caso use ui_act (menus, botões). Em Chromium/Electron (Chrome, Edge, VS Code, Discord...) pegue com `take {hwnd, game: true}` e use `press`.",
    json!({"type": "object", "properties": {"seat": {"type": "integer"}, "keys": {"type": "string"}, "element": {"type": "integer"}}, "required": ["seat", "keys"]}),
    |st, ses, args| {
        let (id, h) = match gate(st, ses.id, &args) { Ok(v) => v, Err(e) => return e };
        let keys = match parse_keys(args["keys"].as_str().unwrap_or("")) { Ok(k) => k, Err(e) => return ToolResult::error(e) };
        let target = match key_target(st, id, h, &args) { Ok(t) => t, Err(e) => return e };
        guard_foreground(h, || post_keys(target, &keys));
        pulse(st, h);
        let mods = keys.iter().any(|k| k.ctrl || k.alt || k.shift);
        let text = if mods {
            "teclas enviadas (se o atalho não fez efeito, o app lê o teclado real: use ui_act)".to_string()
        } else {
            "teclas enviadas".to_string()
        };
        with_warning(text, chromium_warning(st, id, h))
    });
