//! The FastMedia desktop viewer.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::ExitCode;

use fm_core::Timeline;
use fm_shell::{Args, Options, Shell, ShellError, StandIn};

fn main() -> ExitCode {
    Timeline::global();
    let args = match Args::parse(std::env::args_os().skip(1)) {
        Ok(args) => args,
        Err(error) => {
            eprintln!("fastmedia: {error}");
            return ExitCode::from(2);
        }
    };
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("fastmedia: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Shows a generated picture. M0.6 starts the decode and GPU threads here.
fn run(args: Args) -> Result<(), ShellError> {
    let options = Options {
        exit_after_first_frame: args.exit_after_first_frame,
        timing_json: args.timing_json,
    };
    Shell::new()?.run(options, StandIn::default())
}
