//! Repository tasks, run with `cargo xtask <task>`.

#![allow(clippy::print_stdout)]

mod check_deps;

use std::process::ExitCode;

fn main() -> ExitCode {
    let task = std::env::args().nth(1);
    let result = match task.as_deref() {
        Some("check-deps") => check_deps::run(),
        _ => Err("usage: cargo xtask check-deps".to_owned()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
