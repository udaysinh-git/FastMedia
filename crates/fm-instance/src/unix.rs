//! A Unix domain socket in a folder that only the user can enter. The lock on the file beside it
//! decides who owns the socket: the system releases it with the process, however that ends, while
//! the socket file of a crashed owner stays behind.

use std::env;
use std::fs::{self, DirBuilder, File, TryLockError};
use std::io::{self, ErrorKind};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::{key, remaining};

#[derive(Clone, Debug)]
pub struct Address {
    socket: PathBuf,
    lock: PathBuf,
}

pub fn address(data_folder: &Path) -> io::Result<Address> {
    let user = rustix::process::geteuid().as_raw();
    let runtime = env::var_os("XDG_RUNTIME_DIR").filter(|folder| !folder.is_empty());
    let folder = runtime
        .and_then(|folder| private_folder(Path::new(&folder), user).ok())
        .map_or_else(|| private_folder(&env::temp_dir(), user), Ok)?;
    // One user can have several desktops, and the files belong on the one of the caller.
    let set = |name| env::var_os(name).filter(|value| !value.is_empty());
    let display = set("WAYLAND_DISPLAY").or_else(|| set("DISPLAY"));
    let display = display.unwrap_or_default();
    let name = key(&[display.as_bytes(), data_folder.as_os_str().as_bytes()]);
    Ok(Address {
        socket: folder.join(format!("{name}.sock")),
        lock: folder.join(format!("{name}.lock")),
    })
}

/// The folder for temporary files can belong to everybody, so another user may have been faster.
fn private_folder(parent: &Path, user: u32) -> io::Result<PathBuf> {
    let folder = parent.join(format!("fastmedia-{user}"));
    match DirBuilder::new().mode(0o700).create(&folder) {
        Err(error) if error.kind() != ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    let about = fs::symlink_metadata(&folder)?;
    if !about.is_dir() || about.uid() != user || about.mode() & 0o077 != 0 {
        return Err(ErrorKind::PermissionDenied.into());
    }
    Ok(folder)
}

pub struct Listener {
    listener: UnixListener,
    socket: PathBuf,
    /// Released after the socket is gone.
    _lock: File,
}

impl Listener {
    /// `None` when another process is the owner.
    pub fn claim(address: &Address) -> io::Result<Option<Self>> {
        let mut options = File::options();
        options.create(true).truncate(false).write(true);
        let lock = options.open(&address.lock)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(error)) => return Err(error),
        }
        match fs::remove_file(&address.socket) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        Ok(Some(Self {
            listener: UnixListener::bind(&address.socket)?,
            socket: address.socket.clone(),
            _lock: lock,
        }))
    }

    pub fn accept(&mut self) -> io::Result<Stream> {
        self.listener.accept().map(|(stream, _)| Stream(stream))
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket);
    }
}

/// Wakes a listener that waits.
pub fn poke(address: &Address) -> io::Result<()> {
    UnixStream::connect(&address.socket).map(|_| ())
}

pub struct Stream(UnixStream);

impl Stream {
    pub fn connect(address: &Address, _: Instant) -> io::Result<Self> {
        UnixStream::connect(&address.socket).map(Self)
    }

    /// Returns 0 when the other side is gone.
    pub fn read(&self, into: &mut [u8], deadline: Instant) -> io::Result<usize> {
        repeat(|| {
            self.0.set_read_timeout(Some(remaining(deadline)?))?;
            io::Read::read(&mut &self.0, into)
        })
    }

    pub fn write(&self, bytes: &[u8], deadline: Instant) -> io::Result<usize> {
        repeat(|| {
            self.0.set_write_timeout(Some(remaining(deadline)?))?;
            io::Write::write(&mut &self.0, bytes)
        })
    }
}

fn repeat(mut run: impl FnMut() -> io::Result<usize>) -> io::Result<usize> {
    loop {
        match run() {
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            // The name of a timeout differs between the systems.
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                return Err(ErrorKind::TimedOut.into());
            }
            done => return done,
        }
    }
}
