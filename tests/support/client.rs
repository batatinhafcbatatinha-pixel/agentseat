//! Test helper: an MCP client that talks to `agentseat mcp` (which starts its own daemon).
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

pub struct Client {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    next: u64,
}

pub fn pipe_for(test: &str) -> String {
    format!(r"\\.\pipe\agentseat-test-{}-{test}", std::process::id())
}

impl Client {
    pub fn start(pipe: &str) -> Client {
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

    pub fn send_raw(&mut self, v: Value) {
        writeln!(self.stdin, "{v}").unwrap();
        self.stdin.flush().unwrap();
    }

    pub fn request(&mut self, method: &str, params: Value) -> Value {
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

    pub fn call(&mut self, tool: &str, args: Value) -> Value {
        self.request("tools/call", json!({"name": tool, "arguments": args}))["result"].clone()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

pub fn text(r: &Value) -> String {
    r["content"].as_array().unwrap().iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n")
}

