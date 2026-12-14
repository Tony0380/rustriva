use rustriva_edge_import::{ImportError, MAX_BYTES, read_favorites, read_session};
use std::{env, fs::File, io::Read, process::ExitCode};

const HELP: &str = "Preview a local export without opening any pages or changing a profile.

Usage: rustriva-inspect <favorites|session> <file>

  favorites   Inspect a Netscape HTML favorites export
  session     Validate a Rustriva v1 JSON session

Provide a UTF-8 file up to 16 MiB. Output contains counts only.";

fn run() -> Result<(), String> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.len() == 1 && (args[0] == "--help" || args[0] == "-h") {
        println!("{HELP}");
        return Ok(());
    }
    if args.len() != 2 || (args[0] != "favorites" && args[0] != "session") {
        return Err("Usage: rustriva-inspect <favorites|session> <file>".into());
    }
    let file = File::open(&args[1]).map_err(|_| "Could not open the input file.")?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err("Expected a regular file.".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read the input file.")?;
    if bytes.len() > MAX_BYTES {
        return Err(ImportError::TooLarge.to_string());
    }
    let input = std::str::from_utf8(&bytes).map_err(|_| "Expected a UTF-8 file.")?;

    if args[0] == "favorites" {
        let plan = read_favorites(input).map_err(|e| e.to_string())?;
        println!(
            "folders={} favorites={} skipped_links={}",
            plan.folders, plan.links, plan.skipped_links
        );
    } else {
        let windows = read_session(input).map_err(|e| e.to_string())?;
        let labels = windows.iter().filter(|w| w.workspace.is_some()).count();
        let groups: usize = windows.iter().map(|w| w.layout.groups.len()).sum();
        let tabs: usize = windows.iter().map(|w| w.layout.tabs.len()).sum();
        let pinned = windows
            .iter()
            .flat_map(|w| &w.layout.tabs)
            .filter(|t| t.pinned)
            .count();
        println!(
            "windows={} labeled_windows={labels} groups={groups} tabs={tabs} pinned={pinned}",
            windows.len()
        );
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
