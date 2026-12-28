//! The FastMedia desktop viewer.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::{env, io, process};

use fm_config::Paths;
use fm_core::{Mark, Timeline};
use fm_instance::{Channel, Claim, Request};
use fm_shell::open::{OpenRequest, Openings};
use fm_shell::{
    Args, Options, Shell, ShellError, Startup, bench, keep_shaders, log, process_age, read_first,
    remote_url, show_error, shutdown,
};

fn main() -> ExitCode {
    Timeline::begin(process_age().unwrap_or_default()).mark(Mark::Main);
    #[cfg(feature = "worker")]
    fm_engine::isolate();
    if let Some(result) = bench::command(env::args_os().skip(1)) {
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("fastmedia: {error}");
                ExitCode::FAILURE
            }
        };
    }
    let args = match Args::parse(env::args_os().skip(1)) {
        Ok(args) => args,
        Err(error) => {
            eprintln!("fastmedia: {error}");
            return ExitCode::from(2);
        }
    };
    if args.measure.is_some() {
        bench::start::listen();
    }
    let is_private = args.is_private();
    // A measurement writes only where it was told to.
    if args.data_dir.is_some() || !is_private {
        log::start(&Paths::resolve(args.data_dir.clone()));
    }
    let code = match run(args) {
        Ok(()) => 0,
        Err(error) => {
            tracing::error!(%error, "the program ends");
            eprintln!("fastmedia: {error}");
            if !is_private {
                shutdown::over();
                show_error("FastMedia", &error.to_string());
            }
            1
        }
    };
    shutdown::finish(code);
    ExitCode::from(code)
}

fn run(args: Args) -> Result<(), ShellError> {
    // A running process may have another working folder.
    let absolute = |file: PathBuf| match remote_url(&file) {
        Some(_) => file,
        None => std::path::absolute(&file).unwrap_or(file),
    };
    let files: Vec<_> = args.files.iter().cloned().map(absolute).collect();
    let is_private = args.is_private();
    if args.data_dir.is_none() && !is_private {
        leave_folder();
    }
    let joins = read_first(args.data_dir.clone());
    Timeline::global().mark(Mark::SettingsRead);
    let mut owner = None;
    // A start that is measured has a channel of its own, where nobody answers.
    let channel = match &args.measure {
        Some(_) => Some(env::temp_dir().join(format!("start-{}", process::id()))),
        None => args.data_dir.clone(),
    };
    if joins && (!is_private || args.measure.is_some()) {
        // Before everything that costs time, since the running process is much faster.
        let request = Request::new(files.clone(), args.new_window);
        match claim(channel, &request) {
            Claim::HandedOver => return Ok(()),
            Claim::Owner(channel) => owner = Some((channel, request)),
            Claim::Alone => {}
        }
    }
    Timeline::global().mark(Mark::Claimed);
    if args.data_dir.is_some() || !is_private || args.measure.is_some() {
        keep_shaders(args.data_dir.clone());
    }
    // The order matters: the decoder and the GPU work while the event loop starts.
    let mut startup = Startup::new(files, args.exit_after_first_frame)?;
    startup.set_data_dir(args.data_dir.clone());
    if let Some(file) = args.measure {
        bench::start::watch(&startup, file)?;
    }
    let openings = owner
        .map(|(channel, request)| Openings::start(&mut startup, channel, request))
        .transpose()?;
    if let Some(openings) = &openings {
        let data_dir = args.data_dir.clone();
        openings.rescue(move |requests| start_all(&requests, data_dir.as_deref()));
    }
    let shell = Shell::new()?;
    let options = Options {
        exit_after_first_frame: args.exit_after_first_frame,
        timing_json: args.timing_json,
        script: args.script,
        frame_log: env::var_os("FASTMEDIA_FRAME_LOG").is_some(),
        watchdog: true,
    };
    shell.run(options, startup)?;
    shutdown::stage("instance channel");
    let left = openings.map(Openings::finish).unwrap_or_default();
    start_all(&left, args.data_dir.as_deref());
    shutdown::stage("end of the process");
    Ok(())
}

/// The file manager of Windows starts the program in the folder of the file. Windows lets nobody
/// rename a folder in which a program works, or eject its disk.
fn leave_folder() {
    let program = env::current_exe().ok();
    if let Some(folder) = program
        .as_deref()
        .and_then(Path::parent)
        .filter(|_| cfg!(windows))
        && let Err(error) = env::set_current_dir(folder)
    {
        tracing::debug!(%error, "the folder of the file stays the working folder");
    }
}

fn start_all(requests: &[OpenRequest], data_dir: Option<&Path>) {
    for request in requests {
        if let Err(error) = start_again(request, data_dir) {
            eprintln!("fastmedia: cannot open files that arrived at the end: {error}");
        }
    }
}

fn claim(data_dir: Option<PathBuf>, request: &Request) -> Claim {
    match Channel::new(&Paths::resolve(data_dir).data) {
        Ok(channel) => fm_instance::claim(&channel, request),
        // Without a channel every start gets a process of its own.
        Err(_) => Claim::Alone,
    }
}

/// Another process handed these files over while this one was closing its last window.
fn start_again(request: &OpenRequest, data_dir: Option<&Path>) -> io::Result<()> {
    let mut command = Command::new(env::current_exe()?);
    if let Some(folder) = data_dir {
        command.arg("--data-dir").arg(folder);
    }
    if request.new_window {
        command.arg("--new-window");
    }
    if let Some(token) = &request.activation {
        command.env("XDG_ACTIVATION_TOKEN", token);
    }
    command.arg("--").args(&request.paths).spawn().map(|_| ())
}
