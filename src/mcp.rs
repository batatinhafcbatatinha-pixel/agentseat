//! Minimal MCP server side: JSON-RPC 2.0, one JSON object per line.
/// What MCP clients show the model about agentseat (the `instructions` of `initialize`).
pub const INSTRUCTIONS: &str = "agentseat dá à IA uma janela própria no PC do usuário, que continua usando o resto. Fluxo: `windows` → `take {hwnd}` (ou `launch`) → `frame`/`ui_tree` para ver → `ui_act`, `type`, `key`, `click` para agir. Apps comuns: prefira `ui_act`. Jogos e apps Chromium/Electron (Chrome, Edge, VS Code, Discord, Slack...): pegue com `take {hwnd, game: true}` (ou `launch`) e use `press`, `key_down`, `mouse`, `pad`, `type`; sem isso eles ignoram as teclas e um clique tira o usuário do que ele faz. Para abrir um navegador só da IA: `launch` do chrome.exe com `--user-data-dir` próprio. Nunca use em jogos online.";

use base64::Engine;
use serde_json::{json, Value};
use std::any::Any;
use std::io::{BufRead, Write};

/// One MCP tool.
pub trait Tool: Send + Sync {
    fn name(&self) -> &'static str;
    fn description(&self) -> &'static str;
    fn schema(&self) -> Value;
    fn call(&self, ctx: &mut Session, args: Value) -> ToolResult;
}

pub enum Content {
    Text(String),
    Image { jpeg: Vec<u8> },
}

pub struct ToolResult {
    pub content: Vec<Content>,
    pub is_error: bool,
}

impl ToolResult {
    pub fn text(s: impl Into<String>) -> Self {
        ToolResult { content: vec![Content::Text(s.into())], is_error: false }
    }
    pub fn error(s: impl Into<String>) -> Self {
        ToolResult { content: vec![Content::Text(s.into())], is_error: true }
    }
}

/// Per-connection state. The daemon keeps its own data in `ext`.
pub struct Session {
    pub id: u64,
    pub ext: Box<dyn Any + Send>,
}

fn content_json(c: &Content) -> Value {
    match c {
        Content::Text(t) => json!({"type": "text", "text": t}),
        Content::Image { jpeg } => json!({
            "type": "image",
            "mimeType": "image/jpeg",
            "data": base64::engine::general_purpose::STANDARD.encode(jpeg),
        }),
    }
}

fn reply(w: &mut impl Write, id: &Value, result: Value) -> std::io::Result<()> {
    writeln!(w, "{}", json!({"jsonrpc": "2.0", "id": id, "result": result}))?;
    w.flush()
}

fn reply_err(w: &mut impl Write, id: &Value, code: i64, msg: &str) -> std::io::Result<()> {
    writeln!(w, "{}", json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": msg}}))?;
    w.flush()
}

/// Serve one MCP session until `r` reaches EOF.
/// `footer` is asked after every tool call; `Some(text)` is appended as a last text content.
pub fn serve_session<R: BufRead, W: Write>(
    r: R,
    mut w: W,
    tools: &[Box<dyn Tool>],
    session: &mut Session,
    footer: &dyn Fn(&mut Session) -> Option<String>,
) -> anyhow::Result<()> {
    for line in r.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => {
                reply_err(&mut w, &Value::Null, -32700, "parse error")?;
                continue;
            }
        };
        let Some(id) = msg.get("id").cloned() else { continue }; // notification
        let method = msg["method"].as_str().unwrap_or("");
        let params = &msg["params"];
        match method {
            "initialize" => {
                let version = params["protocolVersion"].as_str().unwrap_or("2025-06-18");
                reply(
                    &mut w,
                    &id,
                    json!({
                        "protocolVersion": version,
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "agentseat", "version": env!("CARGO_PKG_VERSION")},
                        "instructions": INSTRUCTIONS,
                    }),
                )?;
            }
            "ping" => reply(&mut w, &id, json!({}))?,
            "tools/list" => {
                let list: Vec<Value> = tools
                    .iter()
                    .map(|t| json!({"name": t.name(), "description": t.description(), "inputSchema": t.schema()}))
                    .collect();
                reply(&mut w, &id, json!({"tools": list}))?;
            }
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                let mut res = match tools.iter().find(|t| t.name() == name) {
                    Some(t) => t.call(session, args),
                    None => ToolResult::error(format!("ferramenta desconhecida: {name}")),
                };
                if let Some(extra) = footer(session) {
                    res.content.push(Content::Text(extra));
                }
                let content: Vec<Value> = res.content.iter().map(content_json).collect();
                reply(&mut w, &id, json!({"content": content, "isError": res.is_error}))?;
            }
            _ => reply_err(&mut w, &id, -32601, &format!("method not found: {method}"))?,
        }
    }
    Ok(())
}
