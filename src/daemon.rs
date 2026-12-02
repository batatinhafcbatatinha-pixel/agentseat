//! The one agentseat per PC: holds the state and serves MCP sessions over a named pipe.
use crate::capture::now_ms;
use crate::config::{config_path, Config};
use crate::mcp::{serve_session, Session};
use crate::overlay::Overlay;
use crate::tools::{self, State};
use crate::userinput::{start_watcher, InputSignal};
use crate::winlist::hwnd;
use anyhow::{bail, Context, Result};
use std::fs::File;
use std::io::BufReader;
use std::os::windows::io::{FromRawHandle, RawHandle};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER};
use windows::Win32::Storage::FileSystem::{FILE_FLAGS_AND_ATTRIBUTES, PIPE_ACCESS_DUPLEX};
use windows::Win32::System::Pipes::*;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::WindowsAndMessaging::IsWindow;
use windows::core::{HSTRING, PWSTR};

/// Pipe name; `AGENTSEAT_PIPE` overrides it (tests).
pub fn pipe_name() -> String {
    std::env::var("AGENTSEAT_PIPE").unwrap_or_else(|_| r"\\.\pipe\agentseat".to_string())
}

/// How long the daemon stays up with no session; `AGENTSEAT_IDLE_EXIT_MS` overrides (default 10 min).
fn idle_exit() -> Duration {
    let ms = std::env::var("AGENTSEAT_IDLE_EXIT_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(600_000);
    Duration::from_millis(ms)
}

fn current_user_sid() -> Result<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let mut len = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut len);
        let mut buf = vec![0u8; len as usize];
        GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr() as _), len, &mut len)?;
        let _ = CloseHandle(token);
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut s = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut s)?;
        let out = s.to_string()?;
        let _ = LocalFree(Some(HLOCAL(s.0 as _)));
        Ok(out)
    }
}

/// Create one instance of the pipe, readable and writable only by the current user, local clients only.
pub fn create_pipe(name: &str) -> Result<HANDLE> {
    unsafe {
        let sddl = HSTRING::from(format!("D:P(A;;GA;;;{})", current_user_sid()?));
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(&sddl, SDDL_REVISION_1, &mut sd, None)?;
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: false.into(),
        };
        let h = CreateNamedPipeW(
            &HSTRING::from(name),
            FILE_FLAGS_AND_ATTRIBUTES(PIPE_ACCESS_DUPLEX.0),
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            65536,
            65536,
            0,
            Some(&sa),
        );
        let _ = LocalFree(Some(HLOCAL(sd.0)));
        if h.is_invalid() {
            bail!("CreateNamedPipeW: {}", windows::core::Error::from_thread());
        }
        Ok(h)
    }
}

/// Block until a client connects to `h`.
pub fn accept(h: HANDLE) -> Result<File> {
    unsafe {
        if let Err(e) = ConnectNamedPipe(h, None)
            && e.code() != ERROR_PIPE_CONNECTED.to_hresult()
        {
            let _ = CloseHandle(h);
            return Err(e.into());
        }
        Ok(File::from_raw_handle(h.0 as RawHandle))
    }
}

fn single_instance(pipe: &str) -> Result<bool> {
    let name = format!("Local\\agentseat-daemon-{}", pipe.rsplit('\\').next().unwrap_or("agentseat"));
    unsafe {
        // never closed: the mutex is held for the life of the process
        let _mutex = CreateMutexW(None, true, &HSTRING::from(name))?;
        Ok(GetLastError() != ERROR_ALREADY_EXISTS)
    }
}

/// Feed user input signals and liveness into the seats; keep the overlay in sync. Runs forever.
fn ticker(state: Arc<State>, signals: Receiver<InputSignal>) {
    let mut last_targets: Vec<isize> = vec![];
    loop {
        // wake at once on the person's input, so a game hands its input back without delay
        let first = signals.recv_timeout(Duration::from_millis(100)).ok();
        let now = now_ms();
        {
            let mut seats = state.seats.lock().unwrap();
            for sig in first.into_iter().chain(std::iter::from_fn(|| signals.try_recv().ok())) {
                match sig {
                    InputSignal::UserInput { hwnd, t_ms } => seats.user_input(hwnd, t_ms),
                    InputSignal::StopHotkey => seats.toggle_stop(),
                }
            }
            seats.tick(now, &|h| unsafe { IsWindow(Some(hwnd(h))) }.as_bool());
            let alive: Vec<u32> = seats.all().iter().map(|s| s.id).collect();
            state.captures.lock().unwrap().retain(|id, _| alive.contains(id));
            state.ui.lock().unwrap().retain(|id, _| alive.contains(id));
            state.games.lock().unwrap().retain(|id, _| alive.contains(id));
            // the DLL drives the game only while the AI may act on the seat
            for (id, link) in state.games.lock().unwrap().iter() {
                let on = seats.can_act(*id).is_ok();
                if link.active() != on {
                    link.set_active(on);
                }
            }
        }
        let targets = state.seat_hwnds();
        if targets != last_targets {
            if let Some(o) = &state.overlay {
                o.set_targets(targets.clone());
            }
            last_targets = targets;
        }
    }
}

/// `agentseat serve`: run the daemon until it has been idle for `AGENTSEAT_IDLE_EXIT_MS`.
pub fn run_daemon() -> Result<()> {
    let pipe = pipe_name();
    if !single_instance(&pipe)? {
        return Ok(()); // another daemon already serves this pipe
    }
    let overlay = Overlay::start().map_err(|e| eprintln!("agentseat: sem borda: {e:#}")).ok();
    let state = Arc::new(State::new(Config::load(&config_path()), overlay));
    let (tx, rx) = channel();
    if let Err(e) = start_watcher(tx) {
        eprintln!("agentseat: sem detecção do usuário: {e:#}");
    }
    let st = state.clone();
    std::thread::spawn(move || ticker(st, rx));

    let sessions = Arc::new(AtomicUsize::new(0));
    let last_seen = Arc::new(AtomicU64::new(now_ms()));
    {
        let (sessions, last_seen) = (sessions.clone(), last_seen.clone());
        let idle = idle_exit();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_millis(100));
            if sessions.load(Ordering::SeqCst) == 0
                && now_ms().saturating_sub(last_seen.load(Ordering::SeqCst)) > idle.as_millis() as u64
            {
                std::process::exit(0);
            }
        });
    }
    let next_id = AtomicU64::new(1);
    let started = Instant::now();
    loop {
        let h = create_pipe(&pipe).context("pipe")?;
        let file = match accept(h) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("agentseat: conexão falhou: {e:#}");
                if started.elapsed() < Duration::from_secs(1) {
                    std::thread::sleep(Duration::from_millis(50));
                }
                continue;
            }
        };
        let id = next_id.fetch_add(1, Ordering::SeqCst);
        let (state, sessions, last_seen) = (state.clone(), sessions.clone(), last_seen.clone());
        sessions.fetch_add(1, Ordering::SeqCst);
        std::thread::spawn(move || {
            let tools = tools::all(&state);
            let mut session = Session { id, ext: Box::new(()) };
            if let Ok(reader) = file.try_clone() {
                let st = state.clone();
                let _ = serve_session(BufReader::new(reader), &file, &tools, &mut session, &move |s: &mut Session| {
                    st.footer(s.id)
                });
            }
            // the client left: give its seats back
            let ids: Vec<u32> = state.seats.lock().unwrap().list(id).iter().map(|s| s.id).collect();
            state.seats.lock().unwrap().release_owner(id);
            state.captures.lock().unwrap().retain(|k, _| !ids.contains(k));
            state.ui.lock().unwrap().retain(|k, _| !ids.contains(k));
            state.games.lock().unwrap().retain(|k, _| !ids.contains(k));
            last_seen.store(now_ms(), Ordering::SeqCst);
            sessions.fetch_sub(1, Ordering::SeqCst);
        });
    }
}
