//! `agentseat mcp`: what MCP clients launch. Pipes stdio to the daemon, starting it if needed.
use crate::daemon::pipe_name;
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, Write};
use std::time::{Duration, Instant};

const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn open_pipe(name: &str) -> std::io::Result<File> {
    OpenOptions::new().read(true).write(true).open(name)
}

/// Start `agentseat serve` detached and inheriting no handle at all. `std::process::Command`
/// always inherits every inheritable handle of this process, among them the pipes of whoever
/// started us (an MCP client, a test harness): the daemon outlives us for minutes, and a client
/// waiting for its pipes to close would hang that long.
fn spawn_daemon(exe: &std::path::Path) -> Result<()> {
    use windows::Win32::System::Threading::{CreateProcessW, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, STARTUPINFOW};
    use windows::core::{HSTRING, PWSTR};
    let mut line: Vec<u16> = format!("\"{}\" serve", exe.display()).encode_utf16().chain([0]).collect();
    let si = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut pi = PROCESS_INFORMATION::default();
    unsafe {
        CreateProcessW(
            &HSTRING::from(exe.as_os_str()),
            Some(PWSTR(line.as_mut_ptr())),
            None,
            None,
            false,
            PROCESS_CREATION_FLAGS(DETACHED_PROCESS | CREATE_NO_WINDOW),
            None,
            None,
            &si,
            &mut pi,
        )?;
        let _ = windows::Win32::Foundation::CloseHandle(pi.hThread);
        let _ = windows::Win32::Foundation::CloseHandle(pi.hProcess);
    }
    Ok(())
}

/// Connect to the daemon, starting `agentseat serve` when nobody answers; gives up after 3 s.
fn connect() -> Result<File> {
    let name = pipe_name();
    if let Ok(f) = open_pipe(&name) {
        return Ok(f);
    }
    let exe = std::env::current_exe()?;
    spawn_daemon(&exe)?;
    let start = Instant::now();
    loop {
        match open_pipe(&name) {
            Ok(f) => return Ok(f),
            Err(e) if start.elapsed() > Duration::from_secs(3) => bail!("agentseat não respondeu: {e}"),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

fn request_id(line: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(line).ok()?;
    v.get("method")?;
    v.get("id").cloned()
}

fn response_id(line: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(line).ok()?;
    v.get("id").cloned()
}

/// Bytes waiting in the pipe, or `None` when the daemon is gone.
fn available(pipe: &File) -> Option<u32> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Pipes::PeekNamedPipe;
    let mut n = 0u32;
    unsafe { PeekNamedPipe(HANDLE(pipe.as_raw_handle() as _), None, 0, None, Some(&mut n), None) }.ok()?;
    Some(n)
}

/// Run the bridge until stdin closes (exit 0) or the daemon goes away (exit 1).
///
/// A synchronous pipe handle serves one operation at a time: a blocked read would hold every
/// write behind it. So one thread does all pipe I/O, reading only what `PeekNamedPipe` says is there.
pub fn run_bridge() -> Result<()> {
    let mut pipe = connect()?;
    let (tx, rx) = std::sync::mpsc::channel::<Option<String>>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            match line {
                Ok(l) => {
                    if tx.send(Some(l)).is_err() {
                        return;
                    }
                }
                Err(_) => break,
            }
        }
        let _ = tx.send(None); // stdin closed
    });
    let mut pending: HashSet<String> = HashSet::new();
    let mut buf: Vec<u8> = Vec::new();
    let mut stdin_closed = false;
    let stdout = std::io::stdout();
    loop {
        let mut idle = true;
        // client -> daemon
        loop {
            match rx.try_recv() {
                Ok(Some(line)) => {
                    idle = false;
                    if let Some(id) = request_id(&line) {
                        pending.insert(id.to_string());
                    }
                    if writeln!(pipe, "{line}").and_then(|_| pipe.flush()).is_err() {
                        return daemon_gone(&stdout, pending);
                    }
                }
                Ok(None) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    stdin_closed = true;
                    break;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
            }
        }
        // stdin closed: finish delivering the answers still owed, then leave
        if stdin_closed && pending.is_empty() {
            return Ok(());
        }
        // daemon -> client
        match available(&pipe) {
            None => return daemon_gone(&stdout, pending),
            Some(0) => {}
            Some(n) => {
                idle = false;
                let mut chunk = vec![0u8; n as usize];
                let got = std::io::Read::read(&mut pipe, &mut chunk).unwrap_or(0);
                if got == 0 {
                    return daemon_gone(&stdout, pending);
                }
                buf.extend_from_slice(&chunk[..got]);
                while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
                    let line: Vec<u8> = buf.drain(..=pos).collect();
                    let line = String::from_utf8_lossy(&line).trim_end().to_string();
                    if let Some(id) = response_id(&line) {
                        pending.remove(&id.to_string());
                    }
                    let mut o = stdout.lock();
                    if writeln!(o, "{line}").and_then(|_| o.flush()).is_err() {
                        return Ok(()); // the client is gone
                    }
                }
            }
        }
        if idle {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

/// Answer every request still waiting with an error, then exit 1.
fn daemon_gone(stdout: &std::io::Stdout, pending: HashSet<String>) -> Result<()> {
    let mut o = stdout.lock();
    for id in pending {
        let id: Value = serde_json::from_str(&id).unwrap_or(Value::Null);
        let _ = writeln!(o, "{}", json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": "agentseat parou"}}));
    }
    let _ = o.flush();
    std::process::exit(1);
}
