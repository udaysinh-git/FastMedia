//! Repository tasks, run with `cargo xtask <task>`.

#![allow(clippy::print_stdout)]

mod check_deps;
mod check_text;
mod gen_icons;
mod gen_text;
mod package;

use std::process::ExitCode;

fn main() -> ExitCode {
    let task = std::env::args().nth(1);
    let result = match task.as_deref() {
        Some("check-deps") => check_deps::run(),
        Some("check-text") => check_text::run(),
        Some("gen-icons") => gen_icons::run(),
        Some("gen-text") => gen_text::run(),
        Some("package") => package::run(),
        _ => {
            Err("usage: cargo xtask <check-deps|check-text|gen-icons|gen-text|package>".to_owned())
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
