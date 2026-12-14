//! Offline only. Read an explicit, bounded projection. Never discover accounts,
//! inspect the environment or print identifiers, URLs or submitted fields.

use rustriva_identity::provisioning::{self, Blocker, MAX_BYTES};
use std::io::{self, Read};
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut input = String::new();
    let mut args = std::env::args_os().skip(1);
    match (args.next(), args.next()) {
        (None, None) => {}
        (Some(arg), None) if arg == "--stdin" => {
            if io::stdin()
                .take(MAX_BYTES as u64 + 1)
                .read_to_string(&mut input)
                .is_err()
            {
                eprintln!("invalid input");
                return ExitCode::from(2);
            }
        }
        _ => {
            eprintln!("usage: identity-readiness [--stdin]");
            return ExitCode::from(2);
        }
    }
    println!("offline only | live sign-in unverified | Edge Sync blocked");
    match provisioning::assess(&input) {
        Ok(()) => {
            println!("declarations consistent");
            ExitCode::SUCCESS
        }
        Err(blockers) => {
            for blocker in &blockers {
                println!("blocked {blocker:?}");
            }
            if blockers.contains(&Blocker::InvalidInput) {
                ExitCode::from(2)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}
