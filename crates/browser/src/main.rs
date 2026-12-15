#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#![cfg_attr(all(test, not(any(windows, target_os = "macos"))), allow(dead_code))]

#[cfg(any(windows, target_os = "macos", test))]
mod controller;
#[cfg(any(windows, target_os = "macos", test))]
mod daily;
#[cfg(any(windows, target_os = "macos", test))]
mod daily_default;
#[cfg(any(windows, target_os = "macos", test))]
mod daily_download;
#[cfg(any(windows, target_os = "macos", test))]
mod desktop_features;
#[cfg(any(windows, target_os = "macos", test))]
mod engine;
#[cfg(any(windows, target_os = "macos"))]
mod host;
#[cfg(any(windows, target_os = "macos", test))]
mod import;
#[cfg(any(windows, target_os = "macos", test))]
mod link_activation;
#[cfg(windows)]
mod network;
#[cfg(any(windows, target_os = "macos", test))]
mod options;
#[cfg(any(windows, target_os = "macos", test))]
mod page;
#[cfg(any(windows, target_os = "macos", test))]
mod saved;
#[cfg(any(windows, target_os = "macos", test))]
mod session;
#[cfg(any(windows, target_os = "macos", test))]
mod update;
#[cfg(any(windows, target_os = "macos", test))]
mod workspace;

#[cfg(any(windows, target_os = "macos"))]
fn main() -> std::process::ExitCode {
    let Ok(args) = std::env::args_os()
        .skip(1)
        .map(|a| a.into_string())
        .collect::<Result<Vec<_>, _>>()
    else {
        eprintln!("Rustriva: Invalid command line encoding.");
        return std::process::ExitCode::FAILURE;
    };
    if args == ["--help"] || args == ["-h"] {
        println!(
            "Rustriva\n\nUsage: rustriva [--profile 1|2 [--open URL] | --private]\n       rustriva --check-desktop PORT\n       rustriva --check-daily-modes PORT\n       rustriva --check-daily-content PORT\n       rustriva --check-live-workspaces PORT\n       rustriva --check-startup\n       rustriva --check-shell\n       rustriva --check-engine PORT\n       rustriva --check-import PORT\n       rustriva --check-import-routes PORT\n       rustriva --check-open PORT\n       rustriva --check-profiles PORT\n       rustriva --check-recovery PORT\n       rustriva [--mcp | --mcp-http PORT] [--allow-origin ORIGIN ...] [--hidden]\n\nMCP uses a disposable browser session. List each permitted HTTP(S) origin explicitly.\nHTTP mode binds to loopback and requires RUSTRIVA_MCP_TOKEN. --hidden is for agent tests. With --mcp-http and --hidden, --exit-on-stdin-close ends a supervised session on EOF."
        );
        return std::process::ExitCode::SUCCESS;
    }
    let outcome = options::Options::parse(args).and_then(host::run);
    match outcome {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("Rustriva: {message}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn main() -> std::process::ExitCode {
    eprintln!("The desktop browser requires Windows or macOS.");
    std::process::ExitCode::FAILURE
}
