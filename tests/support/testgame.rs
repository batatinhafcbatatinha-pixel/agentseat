//! Test helper: the test game (src/bin/agentseat-testgame.rs) and what it last printed.
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub struct TestGame {
    child: Child,
    pub hwnd: isize,
    last: Arc<Mutex<Value>>,
    _rx: Receiver<()>,
}

impl TestGame {
    pub fn start(x: i32, y: i32) -> TestGame {
        Self::start_exe(env!("CARGO_BIN_EXE_agentseat-testgame"), x, y)
    }

    /// The test game from another path (a copy placed next to other files).
    pub fn start_exe(exe: &str, x: i32, y: i32) -> TestGame {
        let mut child = Command::new(exe)
            .args([x, y, 640, 480].map(|v| v.to_string()))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let first: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        let last = Arc::new(Mutex::new(Value::Null));
        let (tx, rx) = channel();
        let l2 = last.clone();
        std::thread::spawn(move || {
            for line in lines.map_while(Result::ok) {
                if let Ok(v) = serde_json::from_str(&line) {
                    *l2.lock().unwrap() = v;
                }
            }
            let _ = tx.send(());
        });
        std::thread::sleep(Duration::from_millis(200));
        TestGame { child, hwnd: first["hwnd"].as_i64().unwrap() as isize, last, _rx: rx }
    }
    pub fn cmd(&mut self, c: &str) {
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(stdin, "{c}").unwrap();
        stdin.flush().unwrap();
    }
    pub fn state(&self) -> Value {
        self.last.lock().unwrap().clone()
    }
    /// Wait until `f(state)` holds; panics with the last state otherwise.
    pub fn until(&self, what: &str, f: impl Fn(&Value) -> bool) -> Value {
        let end = Instant::now() + Duration::from_millis(2000);
        loop {
            let s = self.state();
            if f(&s) {
                return s;
            }
            assert!(Instant::now() < end, "{what}: last state {s}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for TestGame {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

pub fn has(v: &Value, key: &str, n: i64) -> bool {
    v[key].as_array().is_some_and(|a| a.iter().any(|x| x.as_i64() == Some(n)))
}

