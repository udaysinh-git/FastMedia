//! The FastMedia desktop viewer.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::ExitCode;

use fm_core::Timeline;
use fm_shell::{Args, Options, Shell, ShellError, Startup};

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

fn run(args: Args) -> Result<(), ShellError> {
    // The order matters: the decoder and the GPU work while the event loop starts.
    let startup = Startup::new(args.files, args.exit_after_first_frame)?;
    let shell = Shell::new()?;
    let options = Options {
        exit_after_first_frame: args.exit_after_first_frame,
        timing_json: args.timing_json,
        script: args.script,
        frame_log: std::env::var_os("FASTMEDIA_FRAME_LOG").is_some(),
    };
    shell.run(options, startup)
}
