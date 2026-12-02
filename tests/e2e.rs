mod support;
use agentseat::geom::Rect;
use base64::Engine;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

struct Client {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    next: u64,
}

fn pipe_for(test: &str) -> String {
    format!(r"\\.\pipe\agentseat-test-{}-{test}", std::process::id())
}

impl Client {
    fn start(pipe: &str) -> Client {
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentseat"))
            .arg("mcp")
            .env("AGENTSEAT_PIPE", pipe)
            .env("AGENTSEAT_IDLE_EXIT_MS", "1500")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout: ChildStdout = child.stdout.take().unwrap();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for l in BufReader::new(stdout).lines().map_while(Result::ok) {
                let _ = tx.send(l);
            }
        });
        let mut c = Client { child, stdin, lines: rx, next: 1 };
        let r = c.request("initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}));
        assert_eq!(r["result"]["serverInfo"]["name"], "agentseat");
        c
    }

    fn send_raw(&mut self, v: Value) {
        writeln!(self.stdin, "{v}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.send_raw(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let l = self.lines.recv_timeout(Duration::from_secs(15)).expect("reply");
            let v: Value = serde_json::from_str(&l).unwrap();
            if v["id"] == id {
                return v;
            }
        }
    }

    fn call(&mut self, tool: &str, args: Value) -> Value {
        self.request("tools/call", json!({"name": tool, "arguments": args}))["result"].clone()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

fn text(r: &Value) -> String {
    r["content"].as_array().unwrap().iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n")
}

#[test]
fn bridge_starts_daemon_and_lists_tools() {
    let mut c = Client::start(&pipe_for("list"));
    let r = c.request("tools/list", json!({}));
    let names: Vec<&str> = r["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["windows", "take", "release", "seats", "frame", "wait_change", "clip", "events", "style"]);
}

#[test]
fn bridge_reports_dead_daemon() {
    // a fake daemon that reads one request and hangs up without answering
    let pipe = pipe_for("dead");
    let (ready_tx, ready_rx) = channel();
    let p = pipe.clone();
    let server = std::thread::spawn(move || {
        let h = agentseat::daemon::create_pipe(&p).unwrap();
        ready_tx.send(()).unwrap();
        let f = agentseat::daemon::accept(h).unwrap();
        let mut r = BufReader::new(&f);
        let mut line = String::new();
        r.read_line(&mut line).unwrap(); // initialize: never answered
        drop(f);
    });
    ready_rx.recv().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentseat"))
        .arg("mcp")
        .env("AGENTSEAT_PIPE", &pipe)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    writeln!(stdin, "{}", json!({"jsonrpc": "2.0", "id": 42, "method": "initialize", "params": {}})).unwrap();
    stdin.flush().unwrap();
    server.join().unwrap();
    let out = BufReader::new(child.stdout.take().unwrap()).lines().next().unwrap().unwrap();
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["id"], 42);
    assert_eq!(v["error"]["code"], -32000);
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(1));
}

fn center_rgb(jpeg_b64: &str) -> (u8, u8, u8) {
    let bytes = base64::engine::general_purpose::STANDARD.decode(jpeg_b64).unwrap();
    let mut d = jpeg_decoder::Decoder::new(&bytes[..]);
    let px = d.decode().unwrap();
    let info = d.info().unwrap();
    let (w, h) = (info.width as usize, info.height as usize);
    let i = ((h / 2) * w + w / 2) * 3;
    (px[i], px[i + 1], px[i + 2])
}

#[test]
#[ignore = "desktop"]
fn take_frame_flow() {
    let fx = support::spawn("agentseat-fixture-E", (255, 0, 0), Rect { x: 300, y: 300, w: 400, h: 300 });
    let mut c = Client::start(&pipe_for("flow"));
    let found: Value = serde_json::from_str(&text(&c.call("windows", json!({"query": "agentseat-fixture-E"})))).unwrap();
    assert_eq!(found[0]["hwnd"], fx.hwnd() as i64);
    let took = c.call("take", json!({"hwnd": fx.hwnd()}));
    assert_eq!(took["isError"], false, "{took}");
    let seat = serde_json::from_str::<Value>(&text(&took)).unwrap()["seat"].as_u64().unwrap();
    let f = c.call("frame", json!({"seat": seat}));
    assert_eq!(f["content"][0]["type"], "image", "{f}");
    let (r, g, b) = center_rgb(f["content"][0]["data"].as_str().unwrap());
    assert!(r > 200 && g < 60 && b < 60, "{:?}", (r, g, b));
    assert!(text(&c.call("seats", json!({}))).contains("agentseat-fixture-E"));
    assert_eq!(c.call("release", json!({"seat": seat}))["isError"], false);
    assert!(text(&c.call("seats", json!({}))).contains("nenhum assento"));
}

#[test]
#[ignore = "desktop"]
fn second_session_cannot_take() {
    let fx = support::spawn("agentseat-fixture-E2", (0, 255, 0), Rect { x: 320, y: 320, w: 400, h: 300 });
    let pipe = pipe_for("two");
    let mut a = Client::start(&pipe);
    let mut b = Client::start(&pipe);
    assert_eq!(a.call("take", json!({"hwnd": fx.hwnd()}))["isError"], false);
    let r = b.call("take", json!({"hwnd": fx.hwnd()}));
    assert_eq!(r["isError"], true);
    assert_eq!(text(&r), "janela já é assento de outra sessão");
}

#[test]
#[ignore = "desktop"]
fn wait_change_sees_repaint() {
    let fx = support::spawn("agentseat-fixture-E3", (255, 0, 0), Rect { x: 340, y: 340, w: 400, h: 300 });
    let mut c = Client::start(&pipe_for("wait"));
    let seat = serde_json::from_str::<Value>(&text(&c.call("take", json!({"hwnd": fx.hwnd()})))).unwrap()["seat"].as_u64().unwrap();
    let _ = c.call("frame", json!({"seat": seat}));
    let h = fx.hwnd();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        // repaint via a message to the fixture's window (Fixture isn't Send)
        unsafe {
            use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
            use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
            let _ = PostMessageW(Some(HWND(h as _)), WM_APP + 1, WPARAM(0x00FF0000), LPARAM(0)); // blue
        }
    });
    let r = c.call("wait_change", json!({"seat": seat, "timeout_ms": 3000}));
    assert_eq!(r["content"][0]["type"], "image", "{r}");
    assert!(text(&r).starts_with("mudou após"));
}
