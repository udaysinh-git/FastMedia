//! What travels over the channel: a length, then the request in the format of `postcard`. The
//! other side may be any program of the same user, so nothing in it is trusted.

use std::ffi::OsString;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Another version is refused, and its files open in a process of their own.
const VERSION: u16 = 1;
pub const HEADER: usize = 4;
/// More than a command line can hold on any system.
const MAX_BYTES: usize = 4 << 20;
const MAX_FILES: usize = 50_000;
/// The longest path of Windows, and more than Linux and macOS open.
const MAX_UNITS: usize = 32_767;
const MAX_TOKEN: usize = 1024;

#[cfg(windows)]
type Unit = u16;
#[cfg(unix)]
type Unit = u8;

/// Files that a process was started with. The only thing that one process can ask of another.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Request {
    /// Absolute. Empty when the program was started without files.
    pub files: Vec<PathBuf>,
    pub new_window: bool,
    /// Lets the window of the owner come to the front on Wayland and X11.
    pub activation: Option<String>,
    /// Start of the caller in microseconds since 1970.
    pub started: u64,
}

impl Request {
    /// The request of this process, right after its start.
    pub fn new(files: Vec<PathBuf>, new_window: bool) -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        Self {
            files,
            new_window,
            activation: activation(),
            started: now.map_or(0, |now| u64::try_from(now.as_micros()).unwrap_or(u64::MAX)),
        }
    }
}

fn activation() -> Option<String> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let token = |name| std::env::var(name).ok();
    token("XDG_ACTIVATION_TOKEN")
        .or_else(|| token("DESKTOP_STARTUP_ID"))
        .filter(|token| is_token(token))
}

#[derive(Serialize, Deserialize)]
struct Wire {
    version: u16,
    new_window: bool,
    activation: Option<String>,
    started: u64,
    files: Vec<Vec<Unit>>,
}

fn invalid(what: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, what)
}

pub fn encode(request: &Request) -> io::Result<Vec<u8>> {
    let wire = Wire {
        version: VERSION,
        new_window: request.new_window,
        activation: request.activation.clone(),
        started: request.started,
        files: request.files.iter().map(|file| units(file)).collect(),
    };
    let body = postcard::to_stdvec(&wire).map_err(|_| invalid("the request has no encoding"))?;
    if body.len() > MAX_BYTES {
        return Err(invalid("the request is too long"));
    }
    let mut bytes = (body.len() as u32).to_le_bytes().to_vec();
    bytes.extend(body);
    Ok(bytes)
}

/// Reads the header.
pub fn length(header: [u8; HEADER]) -> io::Result<usize> {
    let length = u32::from_le_bytes(header) as usize;
    if length > MAX_BYTES {
        return Err(invalid("the request is too long"));
    }
    Ok(length)
}

pub fn decode(body: &[u8]) -> io::Result<Request> {
    let (wire, rest) =
        postcard::take_from_bytes::<Wire>(body).map_err(|_| invalid("not a request"))?;
    if wire.version != VERSION || !rest.is_empty() {
        return Err(invalid("a request of another version"));
    }
    if wire.files.len() > MAX_FILES {
        return Err(invalid("too many files"));
    }
    if wire.activation.as_deref().is_some_and(|t| !is_token(t)) {
        return Err(invalid("a wrong activation token"));
    }
    let files = wire.files.into_iter().map(path);
    Ok(Request {
        files: files.collect::<io::Result<_>>()?,
        new_window: wire.new_window,
        activation: wire.activation,
        started: wire.started,
    })
}

fn is_token(token: &str) -> bool {
    (1..=MAX_TOKEN).contains(&token.len()) && token.bytes().all(|b| (b' '..=b'~').contains(&b))
}

fn units(path: &Path) -> Vec<Unit> {
    #[cfg(windows)]
    return std::os::windows::ffi::OsStrExt::encode_wide(path.as_os_str()).collect();
    #[cfg(unix)]
    return std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str()).to_vec();
}

fn path(units: Vec<Unit>) -> io::Result<PathBuf> {
    if units.len() > MAX_UNITS || units.contains(&0) {
        return Err(invalid("a wrong path"));
    }
    #[cfg(windows)]
    let name: OsString = std::os::windows::ffi::OsStringExt::from_wide(&units);
    #[cfg(unix)]
    let name: OsString = std::os::unix::ffi::OsStringExt::from_vec(units);
    let path = PathBuf::from(name);
    if !path.is_absolute() || !is_file_name(&path) {
        return Err(invalid("a wrong path"));
    }
    Ok(path)
}

/// Whether the path can belong to a file system. Windows also has paths for disks, pipes and other
/// devices.
#[cfg(windows)]
fn is_file_name(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    match prefix.kind() {
        Prefix::Disk(_) | Prefix::VerbatimDisk(_) => true,
        Prefix::UNC(_, share) | Prefix::VerbatimUNC(_, share) => {
            !share.eq_ignore_ascii_case("pipe") && !share.eq_ignore_ascii_case("mailslot")
        }
        _ => false,
    }
}

#[cfg(unix)]
fn is_file_name(_: &Path) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = if cfg!(windows) { r"C:\" } else { "/" };

    fn request(files: &[&str]) -> Request {
        Request {
            files: files.iter().map(PathBuf::from).collect(),
            new_window: true,
            activation: Some("token 1".into()),
            started: 7,
        }
    }

    fn pass(request: &Request) -> io::Result<Request> {
        let bytes = encode(request)?;
        let (header, body) = bytes.split_at(HEADER);
        assert_eq!(length(header.try_into().unwrap()).unwrap(), body.len());
        decode(body)
    }

    #[test]
    fn a_request_arrives_as_it_was_sent() {
        let mut sent = request(&[]);
        assert_eq!(pass(&sent).unwrap(), sent);
        sent.files = vec![
            Path::new(ROOT).join("a b.jpg"),
            Path::new(ROOT).join("ü 写.png"),
        ];
        assert_eq!(pass(&sent).unwrap(), sent);
    }

    #[test]
    fn names_that_are_no_text_arrive() {
        #[cfg(windows)]
        let name: OsString = std::os::windows::ffi::OsStringExt::from_wide(&[0xd800, 0x61]);
        #[cfg(unix)]
        let name: OsString = std::os::unix::ffi::OsStringExt::from_vec(vec![0xff, 0x61]);
        let mut sent = request(&[]);
        sent.files = vec![Path::new(ROOT).join(name)];
        assert_eq!(pass(&sent).unwrap(), sent);
    }

    #[test]
    fn wrong_paths_are_refused() {
        let nul = format!("{ROOT}a\0b");
        let long = format!("{ROOT}{}", "a".repeat(MAX_UNITS));
        for file in ["", "a.jpg", "../a.jpg", &nul, &long] {
            assert!(pass(&request(&[file])).is_err(), "{file:.20}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn devices_are_refused_and_shares_are_not() {
        for file in [
            r"\\.\PhysicalDrive0",
            r"\\.\pipe\a",
            r"\\server\pipe\a",
            r"\\?\GLOBALROOT\Device\a",
            r"C:a.jpg",
            r"\a.jpg",
        ] {
            assert!(pass(&request(&[file])).is_err(), "{file}");
        }
        for file in [r"\\server\share\a.jpg", r"\\?\C:\a.jpg"] {
            assert!(pass(&request(&[file])).is_ok(), "{file}");
        }
    }

    #[test]
    fn damaged_requests_are_refused() {
        let bytes = encode(&request(&[])).unwrap();
        let body = &bytes[HEADER..];
        for end in 0..body.len() {
            assert!(decode(&body[..end]).is_err());
        }
        assert!(decode(&[body, &[0]].concat()).is_err());
        let mut other = body.to_vec();
        other[0] += 1;
        assert!(decode(&other).is_err());
        // Claims to hold billions of files.
        let end = body.len() - 1;
        assert!(decode(&[&body[..end], &[0xff, 0xff, 0xff, 0xff, 0x0f]].concat()).is_err());
        assert!(length([0xff; HEADER]).is_err());
    }

    #[test]
    fn odd_tokens_are_refused() {
        for token in ["", "a\nb", &"a".repeat(MAX_TOKEN + 1)] {
            let mut sent = request(&[]);
            sent.activation = Some(token.into());
            assert!(pass(&sent).is_err());
        }
    }
}
