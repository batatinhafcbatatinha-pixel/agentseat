use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

fn main() {
    let arg = std::env::args().nth(1).unwrap_or_default();
    let result = match arg.as_str() {
        "serve" => {
            unsafe {
                let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            }
            agentseat::daemon::run_daemon()
        }
        "mcp" => agentseat::bridge::run_bridge(),
        "--version" | "-V" => {
            println!("agentseat {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => {
            eprintln!("uso: agentseat serve | agentseat mcp | agentseat --version");
            std::process::exit(2);
        }
    };
    if let Err(e) = result {
        eprintln!("agentseat: {e:#}");
        std::process::exit(1);
    }
}
