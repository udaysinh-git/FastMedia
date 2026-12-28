//! As much of D-Bus as a call with a few values needs: the session bus, one message, its answer and
//! one signal. <https://dbus.freedesktop.org/doc/dbus-specification.html>

use std::env;
use std::fs::File;
use std::io::{self, IoSlice, Read as _, Write as _};
use std::mem::MaybeUninit;
use std::os::fd::AsFd as _;
use std::os::linux::net::SocketAddrExt as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::path::Path;
use std::time::{Duration, Instant};

use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};

/// No answer to our calls is near this size.
const LARGEST: usize = 1 << 20;

const CALL: u8 = 1;
const ANSWER: u8 = 2;
const ERROR: u8 = 3;
const SIGNAL: u8 = 4;

pub(super) struct Bus {
    stream: UnixStream,
    serial: u32,
}

pub(super) struct Call<'a> {
    pub to: &'a str,
    pub path: &'a str,
    pub interface: &'a str,
    pub member: &'a str,
    /// Of `values`.
    pub signature: &'a str,
    pub values: Values,
    /// Goes with the message, as number 0.
    pub file: Option<&'a File>,
}

/// Values in the form of the wire. Each begins at a multiple of its size.
#[derive(Default)]
pub(super) struct Values(Vec<u8>);

struct Message {
    kind: u8,
    member: Option<String>,
    error: Option<String>,
    answers: Option<u32>,
    values: Vec<u8>,
}

impl Values {
    fn align(&mut self, to: usize) -> &mut Self {
        self.0.resize(self.0.len().next_multiple_of(to), 0);
        self
    }

    pub fn number(&mut self, value: u32) -> &mut Self {
        self.align(4).0.extend(value.to_le_bytes());
        self
    }

    pub fn text(&mut self, text: &str) -> &mut Self {
        self.number(text.len() as u32).0.extend(text.as_bytes());
        self.0.push(0);
        self
    }

    fn signature(&mut self, signature: &str) -> &mut Self {
        self.0.push(signature.len() as u8);
        self.0.extend(signature.as_bytes());
        self.0.push(0);
        self
    }

    /// `as`
    pub fn texts(&mut self, texts: &[&str]) -> &mut Self {
        self.list(4, |values| {
            for text in texts {
                values.text(text);
            }
        })
    }

    /// `a{sv}`
    pub fn options(&mut self, options: &[(&str, bool)]) -> &mut Self {
        self.list(8, |values| {
            for (name, value) in options {
                values.align(8).text(name).signature("b");
                values.number(u32::from(*value));
            }
        })
    }

    /// The length of a list counts neither itself nor the gap before the first entry.
    fn list(&mut self, align: usize, entries: impl FnOnce(&mut Self)) -> &mut Self {
        self.number(0);
        let at = self.0.len();
        self.align(align);
        let start = self.0.len();
        entries(self);
        let length = (self.0.len() - start) as u32;
        self.0[at - 4..at].copy_from_slice(&length.to_le_bytes());
        self
    }
}

impl Call<'_> {
    fn write(&self, serial: u32) -> Vec<u8> {
        let mut message = Values::default();
        // Little endian, a call, no flags, version 1.
        message.0.extend([b'l', CALL, 0, 1]);
        message.number(self.values.0.len() as u32).number(serial);
        message.list(8, |fields| {
            for (code, kind, text) in [
                (1, "o", self.path),
                (2, "s", self.interface),
                (3, "s", self.member),
                (6, "s", self.to),
            ] {
                fields.align(8).0.push(code);
                fields.signature(kind).text(text);
            }
            if !self.signature.is_empty() {
                fields.align(8).0.push(8);
                fields.signature("g").signature(self.signature);
            }
            if self.file.is_some() {
                fields.align(8).0.push(9);
                fields.signature("u").number(1);
            }
        });
        message.align(8).0.extend(&self.values.0);
        message.0
    }
}

impl Bus {
    /// To the bus of the session. Nothing takes longer than `patience`.
    pub fn connect(patience: Duration) -> io::Result<Self> {
        Self::over(UnixStream::connect_addr(&address()?)?, patience)
    }

    fn over(stream: UnixStream, patience: Duration) -> io::Result<Self> {
        stream.set_read_timeout(Some(patience))?;
        stream.set_write_timeout(Some(patience))?;
        let mut bus = Self { stream, serial: 0 };
        let user = rustix::process::getuid().as_raw().to_string();
        let user: String = user.bytes().map(|byte| format!("{byte:02x}")).collect();
        bus.stream.write_all(b"\0")?;
        bus.greet(&format!("AUTH EXTERNAL {user}"), "OK")?;
        bus.greet("NEGOTIATE_UNIX_FD", "AGREE_UNIX_FD")?;
        bus.stream.write_all(b"BEGIN\r\n")?;
        bus.call(&Call {
            to: "org.freedesktop.DBus",
            path: "/org/freedesktop/DBus",
            interface: "org.freedesktop.DBus",
            member: "Hello",
            signature: "",
            values: Values::default(),
            file: None,
        })?;
        Ok(bus)
    }

    fn greet(&mut self, line: &str, wanted: &str) -> io::Result<()> {
        self.stream.write_all(format!("{line}\r\n").as_bytes())?;
        let mut answer = Vec::new();
        while !answer.ends_with(b"\r\n") {
            let mut byte = [0];
            self.stream.read_exact(&mut byte)?;
            answer.extend(byte);
            if answer.len() > 1024 {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        if answer.starts_with(wanted.as_bytes()) {
            return Ok(());
        }
        let answer = String::from_utf8_lossy(&answer);
        Err(io::Error::other(answer.trim().to_owned()))
    }

    /// Sends a call and waits until it is answered.
    pub fn call(&mut self, call: &Call<'_>) -> io::Result<()> {
        self.ask(call).map(|_| ())
    }

    /// The same for a call with an answer that counts. Returns its values.
    pub fn ask(&mut self, call: &Call<'_>) -> io::Result<Vec<u8>> {
        self.serial += 1;
        self.send(&call.write(self.serial), call.file)?;
        loop {
            let message = self.receive()?;
            if message.answers != Some(self.serial) {
                continue;
            }
            match message.kind {
                ANSWER => return Ok(message.values),
                ERROR => return Err(io::Error::other(message.error.unwrap_or_default())),
                _ => {}
            }
        }
    }

    /// Waits for a signal and returns its first value, which has to be a number.
    pub fn signal(&mut self, member: &str, patience: Duration) -> io::Result<u32> {
        let end = Instant::now() + patience;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            self.stream.set_read_timeout(Some(left))?;
            let message = self.receive()?;
            if message.kind == SIGNAL && message.member.as_deref() == Some(member) {
                return Reader::new(&message.values).number();
            }
        }
    }

    fn send(&mut self, bytes: &[u8], file: Option<&File>) -> io::Result<()> {
        let files = file.map(|file| [file.as_fd()]);
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut extra = SendAncillaryBuffer::new(&mut space);
        if let Some(files) = &files {
            extra.push(SendAncillaryMessage::ScmRights(files));
        }
        let sent = sendmsg(
            &self.stream,
            &[IoSlice::new(bytes)],
            &mut extra,
            SendFlags::NOSIGNAL,
        )?;
        self.stream.write_all(bytes.get(sent..).unwrap_or_default())
    }

    fn receive(&mut self) -> io::Result<Message> {
        let mut bytes = vec![0; 16];
        self.stream.read_exact(&mut bytes)?;
        if bytes[0] != b'l' {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let kind = bytes[1];
        let mut lengths = Reader {
            bytes: &bytes,
            at: 4,
        };
        let body = lengths.number()? as usize;
        lengths.number()?;
        let fields = lengths.number()? as usize;
        if body > LARGEST || fields > LARGEST {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let start = 16 + fields.next_multiple_of(8);
        bytes.resize(start + body, 0);
        self.stream.read_exact(&mut bytes[16..])?;
        let mut message = Message {
            kind,
            member: None,
            error: None,
            answers: None,
            values: bytes.split_off(start),
        };
        let mut reader = Reader {
            bytes: &bytes[..16 + fields],
            at: 16,
        };
        while reader.at < reader.bytes.len() {
            reader.align(8);
            let code = reader.byte()?;
            match &*reader.signature()? {
                "s" | "o" => {
                    let text = reader.text()?;
                    match code {
                        3 => message.member = Some(text),
                        4 => message.error = Some(text),
                        _ => {}
                    }
                }
                "u" => {
                    let number = reader.number()?;
                    if code == 5 {
                        message.answers = Some(number);
                    }
                }
                "g" => {
                    reader.signature()?;
                }
                _ => return Err(io::ErrorKind::InvalidData.into()),
            }
        }
        Ok(message)
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    fn align(&mut self, to: usize) {
        self.at = self.at.next_multiple_of(to);
    }

    fn take(&mut self, length: usize) -> io::Result<&'a [u8]> {
        let end = self.at.saturating_add(length);
        let taken = self.bytes.get(self.at..end);
        self.at = end;
        taken.ok_or_else(|| io::ErrorKind::InvalidData.into())
    }

    fn byte(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn number(&mut self) -> io::Result<u32> {
        self.align(4);
        let mut number = [0; 4];
        number.copy_from_slice(self.take(4)?);
        Ok(u32::from_le_bytes(number))
    }

    /// With the zero behind it.
    fn string(&mut self, length: usize) -> io::Result<String> {
        let text = String::from_utf8_lossy(self.take(length)?).into_owned();
        self.take(1)?;
        Ok(text)
    }

    fn text(&mut self) -> io::Result<String> {
        let length = self.number()? as usize;
        self.string(length)
    }

    fn signature(&mut self) -> io::Result<String> {
        let length = self.byte()?.into();
        self.string(length)
    }
}

/// `DBUS_SESSION_BUS_ADDRESS`, or where systemd puts the bus.
fn address() -> io::Result<SocketAddr> {
    let all = env::var("DBUS_SESSION_BUS_ADDRESS").unwrap_or_default();
    for address in all.split(';').filter_map(|one| one.strip_prefix("unix:")) {
        for part in address.split(',') {
            match part.split_once('=') {
                Some(("path", path)) => return SocketAddr::from_pathname(unescape(path)?),
                Some(("abstract", name)) => {
                    return SocketAddr::from_abstract_name(unescape(name)?);
                }
                _ => {}
            }
        }
    }
    let folder = env::var_os("XDG_RUNTIME_DIR").ok_or(io::ErrorKind::NotFound)?;
    SocketAddr::from_pathname(Path::new(&folder).join("bus"))
}

fn unescape(text: &str) -> io::Result<String> {
    let mut parts = text.split('%');
    let mut bytes = parts.next().unwrap_or_default().as_bytes().to_vec();
    for part in parts {
        let code = part
            .get(..2)
            .and_then(|code| u8::from_str_radix(code, 16).ok());
        bytes.push(code.ok_or(io::ErrorKind::InvalidInput)?);
        bytes.extend(part.bytes().skip(2));
    }
    String::from_utf8(bytes).map_err(|_| io::ErrorKind::InvalidInput.into())
}

pub(super) fn file_uri(path: &Path) -> String {
    let mut uri = "file://".to_owned();
    for byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(byte) {
            uri.push(char::from(*byte));
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader};
    use std::process::{Command, Stdio};

    use super::*;

    #[test]
    fn a_path_becomes_an_address() {
        let uri = file_uri(Path::new("/a b/ü,1.jpg"));
        assert_eq!(uri, "file:///a%20b/%C3%BC%2C1.jpg");
        assert_eq!(unescape("/tmp/a%2db").unwrap(), "/tmp/a-b");
        assert!(unescape("%zz").is_err());
    }

    /// A real bus reads every message and cuts the connection when one is not well formed.
    #[test]
    fn the_bus_understands_the_calls() {
        let mut daemon = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut address = String::new();
        let stdout = daemon.stdout.take().unwrap();
        BufReader::new(stdout).read_line(&mut address).unwrap();
        let address = address.trim().strip_prefix("unix:").unwrap();
        let path = address.split(',').next().unwrap();
        let result = ask(path);
        daemon.kill().unwrap();
        daemon.wait().unwrap();
        let errors = result.unwrap();
        for error in errors {
            assert_eq!(error, "org.freedesktop.DBus.Error.ServiceUnknown");
        }
    }

    fn ask(address: &str) -> io::Result<Vec<String>> {
        let address = match address.split_once('=') {
            Some(("path", path)) => SocketAddr::from_pathname(path)?,
            Some((_, name)) => SocketAddr::from_abstract_name(name)?,
            None => return Err(io::ErrorKind::InvalidInput.into()),
        };
        let stream = UnixStream::connect_addr(&address)?;
        let mut bus = Bus::over(stream, Duration::from_secs(20))?;
        let file = File::open("/dev/null")?;
        let mut open = Values::default();
        open.text("").number(0).options(&[("ask", true)]);
        let mut show = Values::default();
        show.texts(&["file:///a%20b", "file:///c"]).text("");
        let calls = [("sha{sv}", open, Some(&file)), ("ass", show, None)];
        let mut errors = Vec::new();
        for (signature, values, file) in calls {
            let answer = bus.call(&Call {
                to: "org.example.Nobody",
                path: "/org/example",
                interface: "org.example.Nobody",
                member: "Open",
                signature,
                values,
                file,
            });
            errors.extend(answer.err().map(|error| error.to_string()));
        }
        assert_eq!(errors.len(), 2);
        Ok(errors)
    }
}
