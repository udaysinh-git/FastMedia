//! The program of the user, which ends with ours, also when ours is killed.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};
use std::{io, thread};

use fm_core::{Cancel, Cause, VfsError, VfsErrorKind};

use crate::access::Secret;

/// Until it listens. The first start after a while reads a large file from the disk.
const START: Duration = Duration::from_secs(20);
const LOOK: Duration = Duration::from_millis(100);
const LISTENS: &str = "Serving remote control on http://127.0.0.1:";

pub(super) struct Running {
    pub port: u16,
    child: Child,
    #[cfg(windows)]
    _job: job::Job,
}

/// Where the program is, unless the settings say so.
fn usual() -> PathBuf {
    let name = if cfg!(windows) {
        "rclone.exe"
    } else {
        "rclone"
    };
    let path = std::env::var_os("PATH").unwrap_or_default();
    // A program that was started from the desktop of macOS has a short `PATH`.
    let more = ["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from);
    let mut all = std::env::split_paths(&path).chain(more.into_iter().filter(|_| cfg!(unix)));
    all.find_map(|folder| Some(folder.join(name)).filter(|program| program.is_file()))
        .unwrap_or_else(|| name.into())
}

const ARGUMENTS: [&str; 5] = [
    "rcd",
    "--rc-serve",
    "--rc-addr=127.0.0.1:0",
    "--ask-password=false",
    "--use-json-log=false",
];

/// A shell waits for the end of its input, which comes with the end of our process however that
/// happens, and then ends the program.
#[cfg(unix)]
fn command(program: &Path) -> Command {
    const WATCH: &str = r#""$0" "$@" </dev/null & child=$!
trap 'kill $child 2>/dev/null' EXIT
read -r _"#;
    let mut command = Command::new("/bin/sh");
    command.arg("-c").arg(WATCH).arg(program);
    command.stdin(Stdio::piped());
    command
}

#[cfg(windows)]
fn command(program: &Path) -> Command {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut command = Command::new(program);
    command
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null());
    command
}

impl Running {
    /// `secret` is for a configuration that has a password of its own.
    pub fn start(
        program: Option<PathBuf>,
        login: (&str, &str),
        secret: Option<&Secret>,
        cancel: &Cancel,
    ) -> Result<Self, VfsError> {
        let program = program.unwrap_or_else(usual);
        let missing = || Cause::NoRclone.error(VfsErrorKind::Other);
        if !program.is_file() {
            return Err(missing());
        }
        let mut command = command(&program);
        // Arguments can be read by every user of the computer.
        command
            .args(ARGUMENTS)
            .env("RCLONE_RC_USER", login.0)
            .env("RCLONE_RC_PASS", login.1)
            .env("RCLONE_LOG_LEVEL", "NOTICE")
            .env_remove("RCLONE_LOG_FILE")
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        if let Some(secret) = secret {
            command.env("RCLONE_CONFIG_PASS", secret.expose());
        }
        let child = command.spawn().map_err(|error| {
            tracing::warn!(%error, "cannot start rclone");
            if error.kind() == io::ErrorKind::NotFound {
                missing()
            } else {
                error.into()
            }
        })?;
        #[cfg(windows)]
        let job = {
            let mut child = child;
            match job::Job::new(&child) {
                Ok(job) => (child, job),
                Err(error) => {
                    tracing::warn!(%error, "rclone could outlive this program");
                    let _ = child.kill();
                    return Err(error.into());
                }
            }
        };
        #[cfg(windows)]
        let (child, _job) = job;
        let mut running = Self {
            port: 0,
            child,
            #[cfg(windows)]
            _job,
        };
        running.port = running.wait(cancel)?;
        Ok(running)
    }

    fn wait(&mut self, cancel: &Cancel) -> Result<u16, VfsError> {
        let lines = self.child.stderr.take().ok_or(VfsErrorKind::Other)?;
        let (tell, inbox) = channel();
        thread::Builder::new()
            .name("rclone".into())
            .spawn(move || {
                // To the end, since a full pipe would stop the program.
                for line in BufReader::new(lines).lines().map_while(Result::ok) {
                    let port = line.split_once(LISTENS).and_then(|(_, rest)| {
                        let end = rest.find(|c: char| !c.is_ascii_digit());
                        rest[..end.unwrap_or(rest.len())].parse::<u16>().ok()
                    });
                    // Only whether it is about a password, because a line can hold anything.
                    let _ = tell.send((port, line.contains("password")));
                }
            })?;
        let begun = Instant::now();
        let mut wants_password = false;
        loop {
            match inbox.recv_timeout(LOOK) {
                Ok((Some(port), _)) => return Ok(port),
                Ok((None, is_password)) => wants_password |= is_password,
                Err(RecvTimeoutError::Timeout) if begun.elapsed() < START => {
                    if cancel.is_cancelled() {
                        return Err(VfsErrorKind::Cancelled.into());
                    }
                }
                Err(RecvTimeoutError::Timeout) => return Err(VfsErrorKind::TimedOut.into()),
                Err(RecvTimeoutError::Disconnected) if wants_password => {
                    return Err(VfsErrorKind::AuthNeeded.into());
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(Cause::NoRclone.error(VfsErrorKind::Other));
                }
            }
        }
    }

    pub fn is_there(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // The shell ends the program when its input is over.
        #[cfg(unix)]
        drop(self.child.stdin.take());
        #[cfg(windows)]
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Everything in a job ends with its last handle, and the system closes ours when we are gone.
#[cfg(windows)]
#[allow(unsafe_code)] // There is no safe way to it.
mod job {
    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::process::Child;

    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };

    pub struct Job(#[allow(dead_code)] OwnedHandle);

    impl Job {
        pub fn new(child: &Child) -> io::Result<Self> {
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: the handle is checked before it is used and owned from then on, `limits` has
            // the type that this class of information wants, and the child is alive.
            unsafe {
                let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if handle.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let job = Self(OwnedHandle::from_raw_handle(handle));
                let is_set = SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of_val(&limits) as u32,
                );
                if is_set == 0 || AssignProcessToJobObject(handle, child.as_raw_handle()) == 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(job)
            }
        }
    }
}
