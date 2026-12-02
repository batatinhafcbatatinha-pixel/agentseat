//! The MCP tools of M1, wired to the shared daemon state.
use crate::capture::{now_ms, Capture};
use crate::config::{config_path, parse_color, BorderLevel, Config};
use crate::geom::Rect;
use crate::image::{crop, diff_score, is_blank, scale_to_max, to_jpeg, Frame};
use crate::mcp::{Content, Tool, ToolResult};
use crate::overlay::Overlay;
use crate::seats::{SeatId, Seats};
use crate::winlist::{filter, is_listable, list_windows, window_info};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Everything the daemon shares between sessions.
pub struct State {
    pub seats: Mutex<Seats>,
    pub captures: Mutex<HashMap<SeatId, Arc<Capture>>>,
    pub overlay: Option<Overlay>,
    pub config: Mutex<Config>,
    /// Last `ui_tree` of each seat.
    pub ui: Mutex<HashMap<SeatId, crate::uia::UiSnapshot>>,
    /// Seats in the game lane: the DLL's shared block.
    pub games: Mutex<HashMap<SeatId, Arc<crate::game::GameLink>>>,
}

impl State {
    pub fn new(config: Config, overlay: Option<Overlay>) -> State {
        if let Some(o) = &overlay {
            o.set_style(parse_color(&config.border_color).unwrap_or((255, 140, 0)), config.border_level);
        }
        State {
            seats: Mutex::new(Seats::new(config.grace_ms)),
            captures: Mutex::new(HashMap::new()),
            overlay,
            config: Mutex::new(config),
            ui: Mutex::new(HashMap::new()),
            games: Mutex::new(HashMap::new()),
        }
    }

    /// Hwnds of every seat, for the overlay.
    pub fn seat_hwnds(&self) -> Vec<isize> {
        self.seats.lock().unwrap().all().iter().map(|s| s.hwnd).collect()
    }

    /// Pending events of a session as the footer appended to every tool result.
    pub fn footer(&self, owner: u64) -> Option<String> {
        let mut seats = self.seats.lock().unwrap();
        let events = seats.drain_events(owner);
        if events.is_empty() {
            return None;
        }
        let titles: HashMap<SeatId, String> = seats.all().iter().map(|s| (s.id, s.title.clone())).collect();
        let lines: Vec<String> = events
            .iter()
            .map(|e| {
                let d = e.describe();
                match e.seat().and_then(|id| titles.get(&id)) {
                    Some(t) => format!("- {d} (\"{t}\")"),
                    None => format!("- {d}"),
                }
            })
            .collect();
        Some(format!("AVISOS:\n{}", lines.join("\n")))
    }

    pub(crate) fn own_seat(&self, owner: u64, args: &Value) -> Result<(SeatId, isize), String> {
        let id = args["seat"].as_u64().ok_or("informe `seat` (número do assento)")? as SeatId;
        let seats = self.seats.lock().unwrap();
        seats
            .list(owner)
            .into_iter()
            .find(|s| s.id == id)
            .map(|s| (s.id, s.hwnd))
            .ok_or_else(|| format!("assento {id} não existe nesta sessão (veja `seats`)"))
    }

    pub(crate) fn capture(&self, id: SeatId) -> Option<Arc<Capture>> {
        self.captures.lock().unwrap().get(&id).cloned()
    }
}

fn region(args: &Value) -> Option<Rect> {
    let r = args.get("region")?;
    Some(Rect {
        x: r["x"].as_i64()? as i32,
        y: r["y"].as_i64()? as i32,
        w: r["w"].as_i64()? as i32,
        h: r["h"].as_i64()? as i32,
    })
}

fn region_schema() -> Value {
    json!({"type": "object", "description": "recorte em pixels do quadro original",
           "properties": {"x": {"type": "integer"}, "y": {"type": "integer"}, "w": {"type": "integer"}, "h": {"type": "integer"}},
           "required": ["x", "y", "w", "h"]})
}

/// Encode a frame (optionally cropped) for the model. Returns the image and a caption.
fn picture(f: &Frame, reg: Option<Rect>, max_px: u32, quality: u8) -> (Content, String) {
    let src = match reg {
        Some(r) => crop(f, r),
        None => f.clone(),
    };
    let small = scale_to_max(&src, max_px);
    let caption = format!(
        "{}x{} (original {}x{}{}), quadro de {} ms atrás",
        small.w,
        small.h,
        f.w,
        f.h,
        reg.map(|r| format!(", recorte {},{} {}x{}", r.x, r.y, r.w, r.h)).unwrap_or_default(),
        now_ms().saturating_sub(f.t_ms)
    );
    (Content::Image { jpeg: to_jpeg(&small, quality) }, caption)
}

fn args_u(args: &Value, key: &str, default: u64) -> u64 {
    args[key].as_u64().unwrap_or(default)
}

#[macro_export]
#[doc(hidden)]
macro_rules! tool {
    ($ty:ident, $name:literal, $desc:literal, $schema:expr, |$st:ident, $ses:ident, $args:ident| $body:block) => {
        pub struct $ty(pub std::sync::Arc<$crate::tools::State>);
        impl $crate::mcp::Tool for $ty {
            fn name(&self) -> &'static str {
                $name
            }
            fn description(&self) -> &'static str {
                $desc
            }
            fn schema(&self) -> serde_json::Value {
                $schema
            }
            fn call(&self, $ses: &mut $crate::mcp::Session, $args: serde_json::Value) -> $crate::mcp::ToolResult {
                let $st: &$crate::tools::State = &self.0;
                $body
            }
        }
    };
}

tool!(Windows, "windows",
    "Lista as janelas abertas (título, processo, monitor, posição em pixels físicos). `query` filtra por palavras do título ou do processo, sem acento e sem maiúsculas. Use para achar a janela certa pelo nome e pelo contexto da conversa.",
    json!({"type": "object", "properties": {"query": {"type": "string"}}}),
    |st, _ses, args| {
        let _ = st;
        let list = filter(&list_windows(), args["query"].as_str().unwrap_or(""));
        if list.is_empty() {
            return ToolResult::text("nenhuma janela encontrada");
        }
        ToolResult::text(serde_json::to_string_pretty(&list).unwrap_or_default())
    });

/// Tell the person, on screen, that the AI entered a game with an anti-cheat (allowed by them in the
/// config). A message box: the one moment the AI's actions show something in front, on purpose.
fn warn_person(title: &str, why: &str) {
    let text = format!(
        "O agentseat entrou em \"{title}\", que tem anti-cheat:
{why}

Você liberou isso em config.json (allow_anticheat). Usar isso em jogo online pode dar banimento da sua conta."
    );
    std::thread::spawn(move || unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONWARNING, MB_OK, MB_TOPMOST};
        MessageBoxW(None, &windows::core::HSTRING::from(text), windows::core::w!("agentseat: jogo com anti-cheat"), MB_OK | MB_ICONWARNING | MB_TOPMOST);
    });
}

/// Take `h` as a seat of `owner`: capture, border and, for a game, the injected DLL.
pub(crate) fn take_seat(st: &State, owner: u64, h: isize, game: bool) -> Result<Value, String> {
    if !is_listable(h) {
        return Err("janela não encontrada (use `windows` para listar)".into());
    }
    let info = window_info(h).ok_or("janela não encontrada")?;
    let id = st.seats.lock().unwrap().take(owner, h, info.title.clone())?;
    let undo = |st: &State| {
        let _ = st.seats.lock().unwrap().release(owner, id);
        st.captures.lock().unwrap().remove(&id);
        st.games.lock().unwrap().remove(&id);
    };
    if st.capture(id).is_none() {
        let cfg = st.config.lock().unwrap().clone();
        match Capture::start(h, cfg.capture_fps, cfg.clip_fps, cfg.clip_seconds) {
            Ok(c) => {
                st.captures.lock().unwrap().insert(id, Arc::new(c));
            }
            Err(e) => {
                undo(st);
                return Err(format!("não consegui capturar esta janela: {e:#}"));
            }
        }
    }
    if game && !st.games.lock().unwrap().contains_key(&id) {
        let allow = crate::config::Config::load(&config_path()).allow_anticheat;
        match crate::game::inject_with(h, allow) {
            Ok((link, warning)) => {
                if let Some(w) = warning {
                    warn_person(&info.title, &w);
                }
                link.set_active(st.seats.lock().unwrap().can_act(id).is_ok());
                st.games.lock().unwrap().insert(id, Arc::new(link));
            }
            Err(e) => {
                undo(st);
                return Err(e);
            }
        }
    }
    if let Some(o) = &st.overlay {
        o.set_targets(st.seat_hwnds());
    }
    Ok(json!({"seat": id, "title": info.title, "process": info.process, "rect": info.rect, "monitor": info.monitor, "game": game}))
}

tool!(Take, "take",
    "Pega uma janela como assento da IA (pelo `hwnd` de `windows`): começa a captura contínua e mostra a borda. O usuário continua usando o resto do PC. Para jogos, e também para apps Chromium/Electron (Chrome, Edge, VS Code, Discord...), que ignoram teclas quando não estão na frente, use `game: true`: o agentseat entra no jogo e lhe dá teclado, mouse e controle próprios (ferramentas press, key_down, key_up, mouse, pad).",
    json!({"type": "object", "properties": {"hwnd": {"type": "integer"}, "game": {"type": "boolean"}}, "required": ["hwnd"]}),
    |st, ses, args| {
        let Some(h) = args["hwnd"].as_i64() else { return ToolResult::error("informe `hwnd` (de `windows`)") };
        match take_seat(st, ses.id, h as isize, args["game"].as_bool().unwrap_or(false)) {
            Ok(mut v) => {
                if crate::winlist::is_chromium(h as isize) && v["game"] == false {
                    v["atenção"] = json!(crate::tools_app::CHROMIUM_HINT);
                }
                ToolResult::text(v.to_string())
            }
            Err(e) => ToolResult::error(e),
        }
    });

tool!(Release, "release",
    "Devolve um assento: para a captura e tira a borda.",
    json!({"type": "object", "properties": {"seat": {"type": "integer"}}, "required": ["seat"]}),
    |st, ses, args| {
        let Some(id) = args["seat"].as_u64() else { return ToolResult::error("informe `seat`") };
        let id = id as SeatId;
        if let Err(e) = st.seats.lock().unwrap().release(ses.id, id) {
            return ToolResult::error(e);
        }
        st.captures.lock().unwrap().remove(&id);
        st.ui.lock().unwrap().remove(&id);
        st.games.lock().unwrap().remove(&id);
        if let Some(o) = &st.overlay {
            o.set_targets(st.seat_hwnds());
        }
        ToolResult::text(format!("assento {id} liberado"))
    });

tool!(SeatsTool, "seats",
    "Lista os assentos desta sessão e o estado de cada um (Active, UserControl = o usuário está usando, Stopped = parada geral).",
    json!({"type": "object", "properties": {}}),
    |st, ses, _args| {
        let list = st.seats.lock().unwrap().list(ses.id);
        if list.is_empty() {
            return ToolResult::text("nenhum assento (use `windows` e `take`)");
        }
        ToolResult::text(serde_json::to_string_pretty(&list).unwrap_or_default())
    });

tool!(FrameTool, "frame",
    "O quadro mais recente do assento (já capturado, sem espera). `region` recorta em pixels do quadro original; `max_px` limita o lado maior (padrão 1280); `quality` JPEG (padrão 70).",
    json!({"type": "object", "properties": {"seat": {"type": "integer"}, "region": region_schema(),
           "max_px": {"type": "integer"}, "quality": {"type": "integer"}}, "required": ["seat"]}),
    |st, ses, args| {
        let (id, h) = match st.own_seat(ses.id, &args) { Ok(v) => v, Err(e) => return ToolResult::error(e) };
        if window_info(h).is_some_and(|w| w.minimized) {
            return ToolResult::error("janela minimizada: não há o que ver até ela ser restaurada");
        }
        let Some(cap) = st.capture(id) else { return ToolResult::error("assento sem captura") };
        let Some(f) = cap.latest().or_else(|| cap.wait_newer(0, 1500)) else {
            return ToolResult::error("ainda sem quadro desta janela");
        };
        let (img, caption) = picture(&f, region(&args), args_u(&args, "max_px", 1280) as u32, args_u(&args, "quality", 70).min(100) as u8);
        let mut text = format!("assento {id}: {caption}");
        if is_blank(&f) {
            text.push_str("\naviso: quadro vazio (janela minimizada ou conteúdo protegido)");
        }
        ToolResult { content: vec![img, Content::Text(text)], is_error: false }
    });

tool!(WaitChange, "wait_change",
    "Espera a imagem do assento mudar (na `region`, se dada) e devolve o primeiro quadro diferente. Volta antes se o usuário assumir a janela. `threshold` 0–1 (padrão 0.01), `timeout_ms` (padrão 10000).",
    json!({"type": "object", "properties": {"seat": {"type": "integer"}, "region": region_schema(),
           "threshold": {"type": "number"}, "timeout_ms": {"type": "integer"}, "max_px": {"type": "integer"}}, "required": ["seat"]}),
    |st, ses, args| {
        let (id, _) = match st.own_seat(ses.id, &args) { Ok(v) => v, Err(e) => return ToolResult::error(e) };
        let Some(cap) = st.capture(id) else { return ToolResult::error("assento sem captura") };
        let reg = region(&args);
        let view = |f: &Frame| match reg { Some(r) => crop(f, r), None => f.clone() };
        let threshold = args["threshold"].as_f64().unwrap_or(0.01) as f32;
        let timeout = args_u(&args, "timeout_ms", 10_000);
        let start = Instant::now();
        let Some(base) = cap.latest().or_else(|| cap.wait_newer(0, 1500)) else {
            return ToolResult::error("ainda sem quadro desta janela");
        };
        let base_view = view(&base);
        let mut t = base.t_ms;
        while start.elapsed() < Duration::from_millis(timeout) {
            if let Err(e) = st.seats.lock().unwrap().can_act(id) {
                return ToolResult::text(format!("parei de esperar: {e}"));
            }
            if cap.closed() {
                return ToolResult::error("a janela fechou");
            }
            if let Some(f) = cap.wait_newer(t, 100) {
                t = f.t_ms;
                let score = diff_score(&base_view, &view(&f));
                if score >= threshold {
                    let (img, caption) = picture(&f, reg, args_u(&args, "max_px", 1280) as u32, 70);
                    return ToolResult { content: vec![img, Content::Text(format!(
                        "mudou após {} ms (diferença {:.3}): {caption}", start.elapsed().as_millis(), score))], is_error: false };
                }
            }
        }
        ToolResult::text(format!("nada mudou em {timeout} ms"))
    });

tool!(Clip, "clip",
    "Alguns quadros-chave dos últimos segundos, do mais antigo ao mais novo, para ver o que aconteceu. `seconds` (padrão 3), `frames` (padrão 4).",
    json!({"type": "object", "properties": {"seat": {"type": "integer"}, "seconds": {"type": "integer"}, "frames": {"type": "integer"}}, "required": ["seat"]}),
    |st, ses, args| {
        let (id, _) = match st.own_seat(ses.id, &args) { Ok(v) => v, Err(e) => return ToolResult::error(e) };
        let Some(cap) = st.capture(id) else { return ToolResult::error("assento sem captura") };
        let frames = cap.clip(args_u(&args, "seconds", 3).min(60) as u32, args_u(&args, "frames", 4).clamp(1, 12) as u32);
        if frames.is_empty() {
            return ToolResult::text("nenhum quadro nesse intervalo (a janela não mudou)");
        }
        let now = now_ms();
        let mut content: Vec<Content> = frames.iter().map(|f| Content::Image { jpeg: to_jpeg(f, 70) }).collect();
        let ages: Vec<String> = frames.iter().map(|f| format!("-{} ms", now.saturating_sub(f.t_ms))).collect();
        content.push(Content::Text(format!("assento {id}: {} quadros ({})", frames.len(), ages.join(", "))));
        ToolResult { content, is_error: false }
    });

tool!(Events, "events",
    "Avisos pendentes (o usuário assumiu ou largou um assento, janela fechou, parada geral). Eles também chegam junto de toda resposta.",
    json!({"type": "object", "properties": {}}),
    |st, _ses, _args| {
        let _ = st;
        ToolResult::text("sem avisos novos")
    });

tool!(Style, "style",
    "Muda a borda e a espera: `color` (#RRGGBB ou orange, red, green, blue, purple, yellow, white, cyan, pink; também em português: laranja, vermelho, verde, azul, roxo, amarelo, branco, ciano, rosa), `level` (off, subtle/sutil, normal, strong/forte), `grace_ms` (quanto tempo sem o usuário mexer até a IA retomar; padrão 3000). Fica salvo.",
    json!({"type": "object", "properties": {"color": {"type": "string"}, "level": {"type": "string", "enum": ["off", "subtle", "sutil", "normal", "strong", "forte"]}, "grace_ms": {"type": "integer"}}}),
    |st, _ses, args| {
        let mut cfg = st.config.lock().unwrap();
        if let Some(c) = args["color"].as_str() {
            if parse_color(c).is_none() {
                return ToolResult::error(format!("cor desconhecida: {c}"));
            }
            cfg.border_color = c.to_string();
        }
        if let Some(l) = args["level"].as_str() {
            cfg.border_level = match l {
                "off" => BorderLevel::Off,
                "sutil" | "subtle" => BorderLevel::Sutil,
                "normal" => BorderLevel::Normal,
                "forte" | "strong" => BorderLevel::Forte,
                _ => return ToolResult::error(format!("nível desconhecido: {l} (off, subtle, normal, strong)")),
            };
        }
        if let Some(g) = args["grace_ms"].as_u64() {
            cfg.grace_ms = g.clamp(500, 60_000);
            st.seats.lock().unwrap().set_grace(cfg.grace_ms);
        }
        if let Some(o) = &st.overlay {
            o.set_style(parse_color(&cfg.border_color).unwrap_or((255, 140, 0)), cfg.border_level);
        }
        // the person may have edited allow_anticheat by hand meanwhile: never overwrite it from memory
        cfg.allow_anticheat = crate::config::Config::load(&config_path()).allow_anticheat;
        let saved = cfg.save(&config_path()).map(|_| "salvo").unwrap_or("não consegui salvar");
        ToolResult::text(format!(
            "borda {} {:?}, retomar após {} ms ({saved})",
            cfg.border_color, cfg.border_level, cfg.grace_ms
        ))
    });

/// All M1 tools, in the order `tools/list` shows them.
pub fn all(state: &Arc<State>) -> Vec<Box<dyn Tool>> {
    vec![
        Box::new(Windows(state.clone())),
        Box::new(Take(state.clone())),
        Box::new(Release(state.clone())),
        Box::new(SeatsTool(state.clone())),
        Box::new(FrameTool(state.clone())),
        Box::new(WaitChange(state.clone())),
        Box::new(Clip(state.clone())),
        Box::new(Events(state.clone())),
        Box::new(Style(state.clone())),
        Box::new(crate::tools_app::UiTree(state.clone())),
        Box::new(crate::tools_app::UiAct(state.clone())),
        Box::new(crate::tools_app::Click(state.clone())),
        Box::new(crate::tools_app::TypeText(state.clone())),
        Box::new(crate::tools_app::Key(state.clone())),
        Box::new(crate::tools_game::Launch(state.clone())),
        Box::new(crate::tools_game::Place(state.clone())),
        Box::new(crate::tools_game::Press(state.clone())),
        Box::new(crate::tools_game::KeyDown(state.clone())),
        Box::new(crate::tools_game::KeyUp(state.clone())),
        Box::new(crate::tools_game::Mouse(state.clone())),
        Box::new(crate::tools_game::Pad(state.clone())),
        Box::new(crate::tools_game::ReleaseAll(state.clone())),
    ]
}
