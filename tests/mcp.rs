use agentseat::mcp::{serve_session, Content, Session, Tool, ToolResult};
use serde_json::{json, Value};

struct Echo;
impl Tool for Echo {
    fn name(&self) -> &'static str {
        "echo"
    }
    fn description(&self) -> &'static str {
        "devolve msg"
    }
    fn schema(&self) -> Value {
        json!({"type":"object","properties":{"msg":{"type":"string"}}})
    }
    fn call(&self, _ctx: &mut Session, args: Value) -> ToolResult {
        ToolResult::text(args["msg"].as_str().unwrap_or("").to_string())
    }
}

struct Img;
impl Tool for Img {
    fn name(&self) -> &'static str {
        "img"
    }
    fn description(&self) -> &'static str {
        "imagem"
    }
    fn schema(&self) -> Value {
        json!({"type":"object"})
    }
    fn call(&self, _ctx: &mut Session, _args: Value) -> ToolResult {
        ToolResult { content: vec![Content::Image { jpeg: vec![0xFF, 0xD8, 0xFF] }], is_error: false }
    }
}

fn run(lines: &[Value], footer: Option<&str>) -> Vec<Value> {
    let mut input = String::new();
    for l in lines {
        input.push_str(&l.to_string());
        input.push('\n');
    }
    run_raw(&input, footer)
}

fn run_raw(input: &str, footer: Option<&str>) -> Vec<Value> {
    let tools: Vec<Box<dyn Tool>> = vec![Box::new(Echo), Box::new(Img)];
    let mut out = Vec::new();
    let mut s = Session { id: 1, ext: Box::new(()) };
    let f = footer.map(|s| s.to_string());
    serve_session(input.as_bytes(), &mut out, &tools, &mut s, &move |_s: &mut Session| f.clone()).unwrap();
    String::from_utf8(out)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn initialize_reports_server_info() {
    let r = run(
        &[json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}})],
        None,
    );
    assert_eq!(r[0]["id"], 1);
    assert_eq!(r[0]["result"]["serverInfo"]["name"], "agentseat");
    assert_eq!(r[0]["result"]["protocolVersion"], "2025-06-18");
    assert!(r[0]["result"]["capabilities"]["tools"].is_object());
}

#[test]
fn tools_list_has_schema() {
    let r = run(&[json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})], None);
    assert_eq!(r[0]["result"]["tools"][0]["name"], "echo");
    assert!(r[0]["result"]["tools"][0]["inputSchema"].is_object());
    assert_eq!(r[0]["result"]["tools"][0]["description"], "devolve msg");
}

#[test]
fn tools_call_returns_text_and_footer() {
    let r = run(
        &[json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"echo","arguments":{"msg":"oi"}}})],
        Some("evento: x"),
    );
    assert_eq!(r[0]["result"]["content"][0]["type"], "text");
    assert_eq!(r[0]["result"]["content"][0]["text"], "oi");
    assert_eq!(r[0]["result"]["content"][1]["text"], "evento: x");
    assert_eq!(r[0]["result"]["isError"], false);
}

#[test]
fn image_content_is_base64_jpeg() {
    let r = run(&[json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"img","arguments":{}}})], None);
    let c = &r[0]["result"]["content"][0];
    assert_eq!(c["type"], "image");
    assert_eq!(c["mimeType"], "image/jpeg");
    assert_eq!(c["data"], "/9j/");
}

#[test]
fn notification_gets_no_reply() {
    let r = run(&[json!({"jsonrpc":"2.0","method":"notifications/initialized"})], None);
    assert!(r.is_empty());
}

#[test]
fn unknown_method_is_32601() {
    let r = run(&[json!({"jsonrpc":"2.0","id":5,"method":"nope"})], None);
    assert_eq!(r[0]["error"]["code"], -32601);
}

#[test]
fn unknown_tool_is_error_result() {
    let r = run(&[json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"zzz","arguments":{}}})], None);
    assert_eq!(r[0]["result"]["isError"], true);
    assert_eq!(r[0]["result"]["content"][0]["text"], "ferramenta desconhecida: zzz");
}

#[test]
fn garbage_line_is_32700_and_session_continues() {
    let input = format!("not json\n{}\n", json!({"jsonrpc":"2.0","id":7,"method":"ping"}));
    let r = run_raw(&input, None);
    assert_eq!(r[0]["error"]["code"], -32700);
    assert!(r[0]["id"].is_null());
    assert_eq!(r[1]["id"], 7);
    assert!(r[1]["result"].is_object());
}
