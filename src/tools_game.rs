//! M3 tools: open a game on part of the monitor and play it with a keyboard, mouse and gamepad of
//! its own (the DLL in `hook/`), while the person keeps theirs.
use crate::game::{GameLink, MouseButton};
use crate::mcp::ToolResult;
use crate::seats::SeatId;
use crate::tool;
use crate::tools::{take_seat, State};
use crate::winlist::{frame_rect, hwnd};
use crate::winmsg::{parse_keys, KeyStroke};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, ScreenToClient, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PWSTR};

/// The game seat of this session the AI may act on now, or the refusal.
fn game_gate(st: &State, owner: u64, args: &Value) -> Result<(SeatId, isize, Arc<GameLink>), ToolResult> {
    let (id, h) = st.own_seat(owner, args).map_err(ToolResult::error)?;
    st.seats.lock().unwrap().can_act(id).map_err(ToolResult::error)?;
    let link = st.games.lock().unwrap().get(&id).cloned().ok_or_else(|| {
        ToolResult::error("este assento não é de jogo: pegue a janela com `take {hwnd, game: true}` ou abra com `launch`")
    })?;
    Ok((id, h, link))
}

fn pulse(st: &State, h: isize) {
    if let Some(o) = &st.overlay {
        o.pulse(h);
    }
}

/// Screen rectangle for `area` on the monitor of window `h`: a half, `full`, or `{x,y,w,h}`.
/// `area_rect` minus the border's thickness on every side: the border is drawn outside the window, so
/// a window filling half the screen would have its border off screen, under the taskbar and under the
/// person's window on the other half.
fn area_with_border(st: &State, h: isize, area: &Value) -> Result<RECT, String> {
    let r = area_rect(h, area)?;
    if area.is_object() {
        return Ok(r); // exact pixels asked for
    }
    let t = st.config.lock().unwrap().border_level.thickness();
    Ok(RECT { left: r.left + t, top: r.top + t, right: r.right - t, bottom: r.bottom - t })
}

fn area_rect(h: isize, area: &Value) -> Result<RECT, String> {
    if let Some(o) = area.as_object() {
        let g = |k: &str| o.get(k).and_then(Value::as_i64).map(|v| v as i32).ok_or(format!("`area.{k}` faltando"));
        let (x, y, w, hh) = (g("x")?, g("y")?, g("w")?, g("h")?);
        return Ok(RECT { left: x, top: y, right: x + w, bottom: y + hh });
    }
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        let _ = GetMonitorInfoW(MonitorFromWindow(hwnd(h), MONITOR_DEFAULTTONEAREST), &mut mi);
    }
    let w = mi.rcWork;
    let (mx, my) = ((w.left + w.right) / 2, (w.top + w.bottom) / 2);
    Ok(match area.as_str().unwrap_or("left") {
        "left" => RECT { right: mx, ..w },
        "right" => RECT { left: mx, ..w },
        "top" => RECT { bottom: my, ..w },
        "bottom" => RECT { top: my, ..w },
        "full" => w,
        a => return Err(format!("área desconhecida: {a} (left, right, top, bottom, full ou {{x,y,w,h}})")),
    })
}

/// Move and size `h` so its visible frame fills `r`, without activating it.
fn place_window(h: isize, r: RECT) {
    let hw = hwnd(h);
    unsafe {
        if IsIconic(hw).as_bool() || IsZoomed(hw).as_bool() {
            let _ = ShowWindow(hw, SW_SHOWNOACTIVATE);
            let _ = ShowWindow(hw, SW_RESTORE); // restore without the zoom, still in the background
        }
        // the window rect includes invisible resize borders around the visible frame
        let mut wr = RECT::default();
        let _ = GetWindowRect(hw, &mut wr);
        let f = frame_rect(hw);
        let (dl, dt) = (f.x - wr.left, f.y - wr.top);
        let (dr, db) = (wr.right - (f.x + f.w), wr.bottom - (f.y + f.h));
        let _ = SetWindowPos(
            hw,
            None,
            r.left - dl,
            r.top - dt,
            (r.right - r.left) + dl + dr,
            (r.bottom - r.top) + dt + db,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
        );
    }
}

/// Games often resize their own window once their renderer starts: for 30 s, put it back (at most
/// 3 times) when its size changes. A move alone is the person's doing and is left alone.
fn keep_placed(h: isize, r: RECT) {
    let (w, hh) = (r.right - r.left, r.bottom - r.top);
    std::thread::spawn(move || {
        let end = Instant::now() + Duration::from_secs(30);
        let mut left = 3;
        while left > 0 && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(500));
            if !crate::winlist::is_window(h) {
                return;
            }
            let f = frame_rect(hwnd(h));
            if (f.w - w).abs() > 2 || (f.h - hh).abs() > 2 {
                place_window(h, RECT { left: f.x, top: f.y, right: f.x + w, bottom: f.y + hh });
                left -= 1;
            }
        }
    });
}

fn quote(a: &str) -> String {
    if !a.is_empty() && !a.contains([' ', '\t', '"']) {
        return a.to_string();
    }
    format!("\"{}\"", a.replace('"', "\\\""))
}

/// Start `exe` in the background (never activated) and return its pid.
fn spawn(exe: &str, args: &[String], cwd: Option<&str>, env: &[(String, String)]) -> Result<u32, String> {
    let mut line = quote(exe);
    for a in args {
        line.push(' ');
        line.push_str(&quote(a));
    }
    let mut wide: Vec<u16> = line.encode_utf16().chain([0]).collect();
    let dir = cwd.map(str::to_string).or_else(|| std::path::Path::new(exe).parent().map(|p| p.display().to_string()));
    let si = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, dwFlags: STARTF_USESHOWWINDOW, wShowWindow: SW_SHOWNOACTIVATE.0 as u16, ..Default::default() };
    let mut pi = PROCESS_INFORMATION::default();
    let dir_h = dir.filter(|d| !d.is_empty()).map(HSTRING::from);
    // our environment plus `env` (replacing variables of the same name, case-insensitively)
    let block: Option<Vec<u16>> = (!env.is_empty()).then(|| {
        let mut vars: Vec<(String, String)> = std::env::vars().filter(|(k, _)| !env.iter().any(|(e, _)| e.eq_ignore_ascii_case(k))).collect();
        vars.extend(env.iter().cloned());
        let mut b: Vec<u16> = vars.iter().flat_map(|(k, v)| format!("{k}={v}").encode_utf16().chain([0]).collect::<Vec<_>>()).collect();
        b.push(0);
        b
    });
    unsafe {
        CreateProcessW(
            &HSTRING::from(exe),
            Some(PWSTR(wide.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT, // CREATE_NO_WINDOW: no console window in front
            block.as_ref().map(|b| b.as_ptr() as *const std::ffi::c_void),
            dir_h.as_ref().map(|d| windows::core::PCWSTR(d.as_ptr())).unwrap_or(windows::core::PCWSTR::null()),
            &si,
            &mut pi,
        )
        .map_err(|e| format!("não consegui abrir {exe}: {}", e.message()))?;
        let _ = CloseHandle(pi.hThread);
        let _ = CloseHandle(pi.hProcess);
    }
    Ok(pi.dwProcessId)
}

/// The largest listable top-level window of `pid`, if any.
/// The largest listable top-level window of `pid`, or else a window that was not there before the
/// launch (`before`) of a process with the same executable name: programs that start themselves
/// again in another process (Chrome, launchers) open their window there.
fn main_window(pid: u32, exe_name: &str, before: &std::collections::HashSet<isize>) -> Option<isize> {
    let all: Vec<_> = crate::winlist::list_windows().into_iter().filter(|w| !w.minimized).collect();
    let pick = |ok: &dyn Fn(&crate::winlist::WinInfo) -> bool| {
        all.iter().filter(|w| ok(w)).max_by_key(|w| w.rect.w as i64 * w.rect.h as i64).map(|w| w.hwnd)
    };
    pick(&|w| w.pid == pid).or_else(|| pick(&|w| !before.contains(&w.hwnd) && w.process.eq_ignore_ascii_case(exe_name)))
}


tool!(Launch, "launch",
    "Abre um programa (normalmente um jogo) em segundo plano, sem roubar a frente, coloca a janela numa parte do monitor (`area`, padrão \"left\": metade esquerda) e pega como assento. Com `game` (padrão true) o agentseat entra no jogo e lhe dá teclado, mouse e controle próprios. Recusa jogos de 32 bits e jogos com anti-cheat. Para abrir em janela, passe nos `args` as opções do próprio jogo; `env` acrescenta variáveis de ambiente.",
    json!({"type": "object", "properties": {
        "exe": {"type": "string"}, "args": {"type": "array", "items": {"type": "string"}}, "cwd": {"type": "string"},
        "env": {"type": "object", "additionalProperties": {"type": "string"}},
        "area": {"description": "left | right | top | bottom | full | none | {x,y,w,h}"},
        "game": {"type": "boolean"}, "wait_ms": {"type": "integer"}}, "required": ["exe"]}),
    |st, ses, args| {
        let Some(exe) = args["exe"].as_str() else { return ToolResult::error("informe `exe`") };
        let list: Vec<String> = args["args"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
        let env: Vec<(String, String)> = args["env"].as_object().map(|o| o.iter().map(|(k, v)| (k.clone(), v.as_str().map(String::from).unwrap_or_else(|| v.to_string()))).collect()).unwrap_or_default();
        let before: std::collections::HashSet<isize> = crate::winlist::list_windows().into_iter().map(|w| w.hwnd).collect();
        let exe_name = std::path::Path::new(exe).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let pid = match spawn(exe, &list, args["cwd"].as_str(), &env) { Ok(p) => p, Err(e) => return ToolResult::error(e) };
        let wait = Duration::from_millis(args["wait_ms"].as_u64().unwrap_or(30_000).min(120_000));
        let end = Instant::now() + wait;
        let h = loop {
            if let Some(h) = main_window(pid, &exe_name, &before) {
                break h;
            }
            if Instant::now() > end {
                return ToolResult::error(format!("o processo {pid} abriu mas nenhuma janela apareceu em {} s (se for um lançador, abra o jogo e use `windows` + `take`)", wait.as_secs()));
            }
            std::thread::sleep(Duration::from_millis(200));
        };
        std::thread::sleep(Duration::from_millis(500)); // let it finish creating its window
        let area = &args["area"];
        if area.as_str() != Some("none") {
            match area_with_border(st, h, if area.is_null() { &Value::Null } else { area }) {
                Ok(r) => {
                    place_window(h, r);
                    keep_placed(h, r);
                }
                Err(e) => return ToolResult::error(e),
            }
        }
        match take_seat(st, ses.id, h, args["game"].as_bool().unwrap_or(true)) {
            Ok(mut v) => {
                v["pid"] = json!(pid);
                v["hwnd"] = json!(h);
                ToolResult::text(v.to_string())
            }
            Err(e) => ToolResult::error(format!("o programa abriu (pid {pid}), mas: {e}")),
        }
    });

tool!(Place, "place",
    "Move e redimensiona a janela do assento sem ativá-la, deixando espaço para a borda: `area` left (metade esquerda do monitor dela), right, top, bottom, full ou {x,y,w,h} em pixels da tela.",
    json!({"type": "object", "properties": {"seat": {"type": "integer"}, "area": {}}, "required": ["seat", "area"]}),
    |st, ses, args| {
        let (_, h) = match st.own_seat(ses.id, &args) { Ok(v) => v, Err(e) => return ToolResult::error(e) };
        match area_with_border(st, h, &args["area"]) {
            Ok(r) => {
                place_window(h, r);
                std::thread::sleep(Duration::from_millis(100));
                ToolResult::text(json!({"rect": frame_rect(hwnd(h))}).to_string())
            }
            Err(e) => ToolResult::error(e),
        }
    });

fn mods(k: &KeyStroke) -> Vec<u16> {
    [(k.ctrl, 0x11u16), (k.shift, 0x10), (k.alt, 0x12)].iter().filter(|(on, _)| *on).map(|(_, vk)| *vk).collect()
}

fn hold_ms(args: &Value, default: u64) -> Duration {
    Duration::from_millis(args["ms"].as_u64().unwrap_or(default).min(10_000))
}

fn one_key(args: &Value) -> Result<KeyStroke, ToolResult> {
    let k = parse_keys(args["key"].as_str().unwrap_or("")).map_err(ToolResult::error)?;
    if k.len() != 1 {
        return Err(ToolResult::error("uma tecla só (ex.: \"w\", \"shift\" não; \"space\", \"left\")"));
    }
    Ok(k[0])
}

tool!(Press, "press",
    "Aperta teclas no jogo do assento: acordes separados por espaço, cada um segurado `ms` (padrão 80) e solto. Ex.: \"enter\", \"w w space\", \"shift+w\". Chega ao jogo como teclado de verdade (estado das teclas, entrada bruta e mensagens), sem tocar no seu teclado.",
    json!({"type": "object", "properties": {"seat": {"type": "integer"}, "keys": {"type": "string"}, "ms": {"type": "integer"}}, "required": ["seat", "keys"]}),
    |st, ses, args| {
        let (_, h, g) = match game_gate(st, ses.id, &args) { Ok(v) => v, Err(e) => return e };
        let keys = match parse_keys(args["keys"].as_str().unwrap_or("")) { Ok(k) => k, Err(e) => return ToolResult::error(e) };
        let ms = hold_ms(&args, 80);
        pulse(st, h);
        for k in &keys {
            for m in mods(k) {
                g.key(m, true);
            }
            g.key(k.vk, true);
            std::thread::sleep(ms);
            g.key(k.vk, false);
            for m in mods(k).into_iter().rev() {
                g.key(m, false);
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        ToolResult::text(format!("{} tecla(s) apertada(s)", keys.len()))
    });

tool!(KeyDown, "key_down",
    "Segura uma tecla no jogo até `key_up` (ou `release_all`). Ex.: \"w\" para andar.",
    json!({"type": "object", "properties": {"seat": {"type": "integer"}, "key": {"type": "string"}}, "required": ["seat", "key"]}),
    |st, ses, args| {
        let (_, h, g) = match game_gate(st, ses.id, &args) { Ok(v) => v, Err(e) => return e };
        let k = match one_key(&args) { Ok(k) => k, Err(e) => return e };
        for m in mods(&k) {
            g.key(m, true);
        }
        g.key(k.vk, true);
        pulse(st, h);
        ToolResult::text("tecla segurada")
    });

tool!(KeyUp, "key_up",
    "Solta uma tecla segurada com `key_down`.",
    json!({"type": "object", "properties": {"seat": {"type": "integer"}, "key": {"type": "string"}}, "required": ["seat", "key"]}),
    |st, ses, args| {
        let (_, _, g) = match game_gate(st, ses.id, &args) { Ok(v) => v, Err(e) => return e };
        let k = match one_key(&args) { Ok(k) => k, Err(e) => return e };
        g.key(k.vk, false);
        for m in mods(&k).into_iter().rev() {
            g.key(m, false);
        }
        ToolResult::text("tecla solta")
    });

tool!(Mouse, "mouse",
    "Mouse próprio do jogo (o seu cursor não se move): `action` move (até x,y em pixels do quadro, ou por dx,dy relativos, para mirar), down, up ou click, com `button` left/right/middle.",
    json!({"type": "object", "properties": {"seat": {"type": "integer"}, "action": {"type": "string", "enum": ["move", "down", "up", "click"]},
           "x": {"type": "integer"}, "y": {"type": "integer"}, "dx": {"type": "integer"}, "dy": {"type": "integer"},
           "button": {"type": "string", "enum": ["left", "right", "middle"]}}, "required": ["seat", "action"]}),
    |st, ses, args| {
        let (_, h, g) = match game_gate(st, ses.id, &args) { Ok(v) => v, Err(e) => return e };
        // a point of the frame (as `frame` shows it) → client pixels of the game
        if let (Some(x), Some(y)) = (args["x"].as_i64(), args["y"].as_i64()) {
            let f = frame_rect(hwnd(h));
            let mut p = POINT { x: f.x + x as i32, y: f.y + y as i32 };
            unsafe {
                let _ = ScreenToClient(hwnd(h), &mut p);
            }
            g.mouse_move(p.x, p.y, false);
        }
        if args["dx"].is_i64() || args["dy"].is_i64() {
            g.mouse_move(args["dx"].as_i64().unwrap_or(0) as i32, args["dy"].as_i64().unwrap_or(0) as i32, true);
        }
        let b = match args["button"].as_str().unwrap_or("left") {
            "left" => MouseButton::Left,
            "right" => MouseButton::Right,
            "middle" => MouseButton::Middle,
            o => return ToolResult::error(format!("botão desconhecido: {o}")),
        };
        match args["action"].as_str().unwrap_or("") {
            "move" => {}
            "down" => g.mouse_button(b, true),
            "up" => g.mouse_button(b, false),
            "click" => {
                g.mouse_button(b, true);
                std::thread::sleep(Duration::from_millis(60));
                g.mouse_button(b, false);
            }
            o => return ToolResult::error(format!("ação desconhecida: {o}")),
        }
        pulse(st, h);
        ToolResult::text(json!({"cursor": [g.mouse_x.load(std::sync::atomic::Ordering::SeqCst), g.mouse_y.load(std::sync::atomic::Ordering::SeqCst)]}).to_string())
    });

const PAD_BUTTONS: [(&str, u16); 14] = [
    ("up", 0x1), ("down", 0x2), ("left", 0x4), ("right", 0x8), ("start", 0x10), ("back", 0x20), ("ls", 0x40),
    ("rs", 0x80), ("lb", 0x100), ("rb", 0x200), ("a", 0x1000), ("b", 0x2000), ("x", 0x4000), ("y", 0x8000),
];

fn axis(v: &Value) -> i16 {
    (v.as_f64().unwrap_or(0.0).clamp(-1.0, 1.0) * 32767.0) as i16
}

tool!(Pad, "pad",
    "Controle de Xbox próprio do jogo (o seu controle continua seu): `buttons` (a b x y lb rb start back ls rs up down left right), sticks `lx ly rx ry` de -1 a 1 (ly positivo = para cima), gatilhos `lt rt` de 0 a 1. Com `ms` segura esse estado e depois volta ao neutro; sem `ms` fica assim até o próximo `pad` ou `release_all`.",
    json!({"type": "object", "properties": {"seat": {"type": "integer"}, "buttons": {"type": "array", "items": {"type": "string"}},
           "lx": {"type": "number"}, "ly": {"type": "number"}, "rx": {"type": "number"}, "ry": {"type": "number"},
           "lt": {"type": "number"}, "rt": {"type": "number"}, "ms": {"type": "integer"}}, "required": ["seat"]}),
    |st, ses, args| {
        let (_, h, g) = match game_gate(st, ses.id, &args) { Ok(v) => v, Err(e) => return e };
        let mut bits = 0u16;
        for b in args["buttons"].as_array().into_iter().flatten() {
            let name = b.as_str().unwrap_or("").to_lowercase();
            match PAD_BUTTONS.iter().find(|(n, _)| *n == name) {
                Some((_, bit)) => bits |= bit,
                None => return ToolResult::error(format!("botão desconhecido: {name}")),
            }
        }
        let trig = |k: &str| (args[k].as_f64().unwrap_or(0.0).clamp(0.0, 1.0) * 255.0) as u8;
        g.pad(bits, trig("lt"), trig("rt"), axis(&args["lx"]), axis(&args["ly"]), axis(&args["rx"]), axis(&args["ry"]));
        pulse(st, h);
        if args["ms"].is_u64() {
            std::thread::sleep(hold_ms(&args, 100));
            g.pad(0, 0, 0, 0, 0, 0, 0);
            return ToolResult::text("controle acionado e de volta ao neutro");
        }
        ToolResult::text("controle nesse estado até o próximo `pad`")
    });

tool!(ReleaseAll, "release_all",
    "Solta tudo no jogo do assento: teclas, botões do mouse e controle neutro.",
    json!({"type": "object", "properties": {"seat": {"type": "integer"}}, "required": ["seat"]}),
    |st, ses, args| {
        let (id, _) = match st.own_seat(ses.id, &args) { Ok(v) => v, Err(e) => return ToolResult::error(e) };
        match st.games.lock().unwrap().get(&id) {
            Some(g) => {
                g.release_all();
                ToolResult::text("tudo solto")
            }
            None => ToolResult::error("este assento não é de jogo"),
        }
    });
