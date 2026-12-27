//! Repository tasks, run with `cargo xtask <task>`.

#![allow(clippy::print_stdout)]

mod check_deps;
mod package;

use std::process::ExitCode;

fn main() -> ExitCode {
    let task = std::env::args().nth(1);
    let result = match task.as_deref() {
        Some("check-deps") => check_deps::run(),
        Some("package") => package::run(),
        _ => Err("usage: cargo xtask <check-deps|package>".to_owned()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
