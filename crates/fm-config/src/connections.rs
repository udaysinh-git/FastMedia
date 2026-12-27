//! The servers that the user has saved, and the addresses that name them. Passwords are not in
//! here: `fm-net` keeps them in the key store of the system.

use std::fmt;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::Paths;
use crate::file::{name, read, write};

const FILE: &str = "connections.toml";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Protocol {
    /// Over HTTP. The password can be read by others in the same network.
    Copyparty,
    /// Over HTTPS.
    Copypartys,
    Sftp,
}

impl Protocol {
    const ALL: [Self; 3] = [Self::Copyparty, Self::Copypartys, Self::Sftp];

    pub fn scheme(self) -> &'static str {
        match self {
            Self::Copyparty => "copyparty",
            Self::Copypartys => "copypartys",
            Self::Sftp => "sftp",
        }
    }

    pub fn usual_port(self) -> u16 {
        match self {
            Self::Copyparty | Self::Copypartys => 3923,
            Self::Sftp => 22,
        }
    }
}

/// How to reach a server.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Connection {
    pub protocol: Protocol,
    /// Without the brackets of an IPv6 address.
    pub host: String,
    pub port: u16,
    /// Empty when the server needs none. A copyparty server asks for one only when it was started
    /// with `--usernames`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub user: String,
    /// What the user calls it. Empty shows the host.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// The folder that opens first, separated by `/`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folder: String,
    /// A private key for SFTP. Without it the usual files in `~/.ssh` are tried.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_file: Option<PathBuf>,
    /// The fingerprint of the host key that the user has approved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_key: Option<String>,
}

impl Connection {
    pub fn new(protocol: Protocol, host: impl Into<String>) -> Self {
        Self {
            protocol,
            host: host.into(),
            port: protocol.usual_port(),
            user: String::new(),
            name: String::new(),
            folder: String::new(),
            key_file: None,
            host_key: None,
        }
    }

    /// The same for the same account on the same server, whatever else has changed. It is the
    /// beginning of every address in this place.
    pub fn id(&self) -> String {
        let mut id = format!("{}://", self.protocol.scheme());
        if !self.user.is_empty() {
            encode(self.user.as_bytes(), false, &mut id);
            id.push('@');
        }
        if self.host.contains(':') {
            id.extend(["[", &self.host, "]"]);
        } else {
            id.push_str(&self.host);
        }
        if self.port != self.protocol.usual_port() {
            id.push_str(&format!(":{}", self.port));
        }
        id
    }

    /// The address of a file or folder. `path` starts with `/`.
    pub fn url(&self, path: &[u8]) -> String {
        let mut url = self.id();
        encode(path, true, &mut url);
        url
    }
}

/// An address such as `sftp://user@host/path`, taken apart.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RemoteUrl {
    pub connection: Connection,
    /// Decoded. Starts with `/` and ends without one, except for the root.
    pub path: Vec<u8>,
    /// The address ends with `/`.
    pub is_folder: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum UrlError {
    #[error("not an address of a server")]
    Unknown,
    #[error("the address has no host")]
    NoHost,
    #[error("the port of the address is not a number")]
    Port,
    /// Other programs can see the command line, and the history of the shell keeps it.
    #[error("a password does not belong in an address")]
    Password,
}

impl RemoteUrl {
    /// Whether the text begins like an address that [`RemoteUrl::parse`] knows.
    pub fn is_one(text: &str) -> bool {
        split_scheme(text).is_some()
    }

    pub fn parse(text: &str) -> Result<Self, UrlError> {
        let (protocol, rest) = split_scheme(text).ok_or(UrlError::Unknown)?;
        let (server, path) = match rest.find('/') {
            Some(at) => rest.split_at(at),
            None => (rest, "/"),
        };
        let (user, server) = server.rsplit_once('@').unwrap_or(("", server));
        if user.contains(':') {
            return Err(UrlError::Password);
        }
        let (host, port) = if let Some(rest) = server.strip_prefix('[') {
            let (host, rest) = rest.split_once(']').ok_or(UrlError::NoHost)?;
            (host, rest.strip_prefix(':'))
        } else {
            match server.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (server, None),
            }
        };
        if host.is_empty() {
            return Err(UrlError::NoHost);
        }
        let mut connection = Connection::new(protocol, host.to_ascii_lowercase());
        if let Some(port) = port {
            connection.port = port.parse().map_err(|_| UrlError::Port)?;
        }
        connection.user = String::from_utf8_lossy(&percent_decode(user)).into_owned();
        let mut decoded = vec![b'/'];
        // Leaves out what a server would resolve in its own way.
        let parts = path.split('/').map(percent_decode);
        for part in parts.filter(|part| !matches!(&part[..], b"" | b"." | b"..")) {
            if decoded.len() > 1 {
                decoded.push(b'/');
            }
            decoded.extend(part);
        }
        Ok(Self {
            connection,
            is_folder: rest.ends_with('/') || decoded.len() == 1,
            path: decoded,
        })
    }
}

fn split_scheme(text: &str) -> Option<(Protocol, &str)> {
    let (scheme, rest) = text.split_once("://")?;
    let mut all = Protocol::ALL.into_iter();
    let protocol = all.find(|known| known.scheme().eq_ignore_ascii_case(scheme))?;
    Some((protocol, rest))
}

/// Writes every byte that is not a letter, a digit or one of `-._~` as `%XX`.
fn encode(bytes: &[u8], is_path: bool, to: &mut String) {
    for byte in bytes {
        let plain = byte.is_ascii_alphanumeric() || b"-._~".contains(byte);
        if plain || is_path && *byte == b'/' {
            to.push(char::from(*byte));
        } else {
            to.push_str(&format!("%{byte:02X}"));
        }
    }
}

/// Turns `%XX` into bytes. Anything else stays as it is.
pub fn percent_decode(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let digit = |at: usize| char::from(*bytes.get(at)?).to_digit(16);
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(byte) = bytes.get(at) {
        match (byte, digit(at + 1), digit(at + 2)) {
            (b'%', Some(high), Some(low)) => {
                decoded.push((high * 16 + low) as u8);
                at += 3;
            }
            _ => {
                decoded.push(*byte);
                at += 1;
            }
        }
    }
    decoded
}

impl fmt::Display for Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = if self.name.is_empty() {
            &self.host
        } else {
            &self.name
        };
        f.write_str(name)
    }
}

/// The saved servers, in the order of the sidebar: `connections.toml` beside the settings.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Connections {
    #[serde(default, rename = "connection")]
    pub list: Vec<Connection>,
}

impl Connections {
    /// The error is a line for the user. Do not save afterwards, or the file is lost.
    pub fn load(paths: &Paths) -> Result<Self, String> {
        let path = paths.config.join(FILE);
        match read(&path)? {
            Some(text) => {
                toml::from_str(&text).map_err(|error| format!("{}: {error}", name(&path)))
            }
            None => Ok(Self::default()),
        }
    }

    pub fn save(&self, paths: &Paths) -> io::Result<()> {
        let text = toml::to_string(self).map_err(io::Error::other)?;
        write(&paths.config.join(FILE), &text)
    }

    pub fn get(&self, id: &str) -> Option<&Connection> {
        self.list.iter().find(|known| known.id() == id)
    }

    /// Takes the place of the one with the same id, or goes to the end.
    pub fn set(&mut self, connection: Connection) {
        let id = connection.id();
        match self.list.iter_mut().find(|known| known.id() == id) {
            Some(known) => *known = connection,
            None => self.list.push(connection),
        }
    }

    pub fn remove(&mut self, id: &str) {
        self.list.retain(|known| known.id() != id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_taken_apart_and_put_together() {
        let url = RemoteUrl::parse("sftp://me%40home@Host:2222/a%20b/%FF.jpg").unwrap();
        assert_eq!(url.connection.user, "me@home");
        assert_eq!((&*url.connection.host, url.connection.port), ("host", 2222));
        assert_eq!(url.path, b"/a b/\xff.jpg");
        assert!(!url.is_folder);
        let again = url.connection.url(&url.path);
        assert_eq!(again, "sftp://me%40home@host:2222/a%20b/%FF.jpg");

        let url = RemoteUrl::parse("copyparty://[::1]").unwrap();
        assert_eq!((&*url.path, url.is_folder), (&b"/"[..], true));
        assert_eq!(url.connection.url(&url.path), "copyparty://[::1]/");
        let url = RemoteUrl::parse("copypartys://host/a/../b//").unwrap();
        assert_eq!((&*url.path, url.is_folder), (&b"/a/b"[..], true));
    }

    #[test]
    fn other_texts_are_no_addresses() {
        assert!(!RemoteUrl::is_one(r"C:\a.jpg"));
        assert!(!RemoteUrl::is_one("https://host/a.jpg"));
        let error = |text| RemoteUrl::parse(text).unwrap_err();
        assert_eq!(error("sftp:///a"), UrlError::NoHost);
        assert_eq!(error("sftp://host:x/a"), UrlError::Port);
        assert_eq!(error("sftp://a:b@host/a"), UrlError::Password);
    }

    #[test]
    fn connections_survive_a_restart() {
        let folder = tempfile::tempdir().unwrap();
        let paths = Paths::resolve(Some(folder.path().to_owned()));
        assert_eq!(Connections::load(&paths), Ok(Connections::default()));
        let mut connections = Connections::default();
        let mut one = Connection::new(Protocol::Sftp, "host");
        one.key_file = Some("key".into());
        connections.set(one.clone());
        one.host_key = Some("SHA256:abc".into());
        connections.set(one.clone());
        connections.set(Connection::new(Protocol::Copyparty, "host"));
        connections.save(&paths).unwrap();
        let loaded = Connections::load(&paths).unwrap();
        assert_eq!(loaded, connections);
        assert_eq!(loaded.get("sftp://host"), Some(&one));
        assert_eq!(loaded.list.len(), 2);
    }
}
