fn main() {
    let arg = std::env::args().nth(1).unwrap_or_default();
    match arg.as_str() {
        "--version" | "-V" => println!("agentseat {}", env!("CARGO_PKG_VERSION")),
        _ => {
            eprintln!("uso: agentseat serve | agentseat mcp | agentseat --version");
            std::process::exit(2);
        }
    }
}
