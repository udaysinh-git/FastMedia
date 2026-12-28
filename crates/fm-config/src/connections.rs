//! The servers that the user has saved, and the addresses that name them. Passwords are not in
//! here: `fm-net` keeps them in the key store of the system.

use std::collections::BTreeMap;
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
    Webdav,
    /// Over HTTPS.
    Webdavs,
    /// The shares of Windows and Samba.
    Smb,
    /// Of a server at home. The keys are never sent, and the files are not encrypted.
    S3,
    /// Over HTTPS.
    S3s,
    /// The password can be read by others in the same network.
    Ftp,
    /// Over TLS, which the connection begins with a command.
    Ftps,
    /// The program of that name on this computer, which knows many services.
    Rclone,
}

impl Protocol {
    const ALL: [Self; 11] = [
        Self::Copyparty,
        Self::Copypartys,
        Self::Sftp,
        Self::Webdav,
        Self::Webdavs,
        Self::Smb,
        Self::S3,
        Self::S3s,
        Self::Ftp,
        Self::Ftps,
        Self::Rclone,
    ];

    pub fn scheme(self) -> &'static str {
        match self {
            Self::Copyparty => "copyparty",
            Self::Copypartys => "copypartys",
            Self::Sftp => "sftp",
            Self::Webdav => "webdav",
            Self::Webdavs => "webdavs",
            Self::Smb => "smb",
            Self::S3 => "s3",
            Self::S3s => "s3s",
            Self::Ftp => "ftp",
            Self::Ftps => "ftps",
            Self::Rclone => "rclone",
        }
    }

    pub fn usual_port(self) -> u16 {
        match self {
            Self::Copyparty | Self::Copypartys => 3923,
            Self::Sftp => 22,
            Self::Webdav | Self::S3 => 80,
            Self::Webdavs | Self::S3s => 443,
            Self::Smb => 445,
            Self::Ftp | Self::Ftps => 21,
            // Of its remote control, but ours gets a free one.
            Self::Rclone => 5572,
        }
    }

    /// Whether others in the same network can read what is sent.
    pub fn is_open(self) -> bool {
        matches!(self, Self::Copyparty | Self::Webdav | Self::S3 | Self::Ftp)
    }
}

fn yes() -> bool {
    true
}

// Serde calls these two with a reference.
fn is_yes(value: &bool) -> bool {
    *value
}

fn is_no(value: &bool) -> bool {
    !*value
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
    /// The fingerprint of the certificate that the user has approved, for HTTPS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certificate: Option<String>,
    /// Whether opened files stay on this computer, so that they open faster the next time.
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub cache_files: bool,
    /// Nothing on this server may be changed from here.
    #[serde(default, skip_serializing_if = "is_no")]
    pub read_only: bool,

    /// The address under which it was saved first, when that was another one. Passwords and kept
    /// files stay under that name when the user changes the port or the account.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kept_as: String,
    /// What only some protocols need, such as the name of a share. The last one, because it is a
    /// table in the file.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub options: BTreeMap<String, String>,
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
            certificate: None,
            cache_files: true,
            read_only: false,
            options: BTreeMap::new(),
            kept_as: String::new(),
        }
    }

    /// The approved fingerprint of the kind that this protocol has.
    pub fn approved(&self) -> Option<&String> {
        match self.protocol {
            Protocol::Sftp => self.host_key.as_ref(),
            _ => self.certificate.as_ref(),
        }
    }

    pub fn approve(&mut self, fingerprint: Option<String>) {
        match self.protocol {
            Protocol::Sftp => self.host_key = fingerprint,
            _ => self.certificate = fingerprint,
        }
    }

    /// What passwords and kept files belong to. Stays the same when the address changes.
    pub fn key(&self) -> String {
        if self.kept_as.is_empty() {
            self.id()
        } else {
            self.kept_as.clone()
        }
    }

    /// Makes this the new form of a connection that the user has edited.
    pub fn replaces(&mut self, old: &Self) {
        self.kept_as = old.key();
        if self.kept_as == self.id() {
            self.kept_as.clear();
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

/// What a user types or pastes to name a server, taken apart: an address from a browser, one of
/// ours, `user@host`, `host:port/folder` or only a host.
#[derive(Clone, Eq, PartialEq)]
pub struct Pasted {
    /// Set when the text names it.
    pub protocol: Option<Protocol>,
    /// It was `http` or `https`, which many kinds of servers have.
    pub is_web: bool,
    /// Without the brackets of an IPv6 address.
    pub host: String,
    /// Also set when the text starts with `http://` or `https://`, which have a usual port of
    /// their own.
    pub port: Option<u16>,
    pub user: String,
    pub password: String,
    /// Decoded, without a slash at the start and the end.
    pub folder: String,
    /// The text ends with a slash.
    pub is_folder: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PasteError {
    /// There is nothing in it.
    Empty,
    /// It has characters that no name of a server has.
    Host,
    Port,
    /// Of an address that begins with something like `gopher://`.
    Protocol,
}

impl Pasted {
    pub fn parse(text: &str) -> Result<Self, PasteError> {
        // Mails and documents put them around an address.
        let around = |c: char| c.is_whitespace() || c.is_control() || "<>\"'\u{feff}".contains(c);
        let text = text.trim_matches(around);
        let (scheme, rest) = match text.split_once("://") {
            Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest),
            None => (String::new(), text),
        };
        let is_ssh = matches!(&*scheme, "ssh" | "scp");
        let (protocol, usual_port) = match &*scheme {
            "" => (None, None),
            "http" => (Some(Protocol::Copyparty), Some(80)),
            "https" => (Some(Protocol::Copypartys), Some(443)),
            name => {
                let mut all = Protocol::ALL.into_iter();
                let known = all.find(|known| known.scheme() == name);
                let known = known.or(is_ssh.then_some(Protocol::Sftp));
                let known = known.or(match name {
                    "dav" => Some(Protocol::Webdav),
                    "davs" => Some(Protocol::Webdavs),
                    "cifs" => Some(Protocol::Smb),
                    _ => None,
                });
                let known = known.ok_or(PasteError::Protocol)?;
                (Some(known), Some(known.usual_port()))
            }
        };
        // A browser adds these, and copyparty takes a password in there.
        let (rest, query) = match rest.find(['?', '#']) {
            Some(at) => rest.split_at(at),
            None => (rest, ""),
        };
        let query = query.split('#').next().unwrap_or_default();
        let mut query = query.trim_start_matches('?').split('&');
        let query_password = query.find_map(|pair| pair.strip_prefix("pw="));
        let (server, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let (login, server) = server.rsplit_once('@').unwrap_or(("", server));
        let (user, password) = login.split_once(':').unwrap_or((login, ""));
        let (host, port) = if let Some(rest) = server.strip_prefix('[') {
            let (host, rest) = rest.split_once(']').ok_or(PasteError::Host)?;
            (host, rest.strip_prefix(':'))
        } else if server.matches(':').count() > 1 {
            // An IPv6 address without brackets has no port.
            (server, None)
        } else {
            match server.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (server, None),
            }
        };
        let host = host.trim();
        if host.is_empty() {
            return Err(PasteError::Empty);
        }
        let is_address = host.contains(':');
        let is_strange = |c: char| {
            c.is_whitespace()
                || c.is_control()
                || "/\\@?#%<>[]{}|^`\"'*,;=!$&()+".contains(c)
                || is_address && !(c.is_ascii_hexdigit() || c == ':' || c == '.')
        };
        if host.contains(is_strange) {
            return Err(PasteError::Host);
        }
        let port = match port.map(str::trim).filter(|port| !port.is_empty()) {
            Some(port) => {
                let port = port.parse().ok().filter(|port| *port > 0);
                Some(port.ok_or(PasteError::Port)?)
            }
            None => usual_port,
        };
        let text_of = |part: &str| String::from_utf8_lossy(&percent_decode(part)).into_owned();
        let parts = path.split('/').map(text_of);
        let parts: Vec<String> = parts
            .filter(|part| !matches!(&**part, "" | "." | ".."))
            .collect();
        let password = if password.is_empty() {
            query_password.unwrap_or_default().replace('+', " ")
        } else {
            password.to_owned()
        };
        Ok(Self {
            protocol,
            is_web: matches!(&*scheme, "http" | "https"),
            host: host.trim_end_matches('.').to_ascii_lowercase(),
            port,
            user: text_of(user),
            password: text_of(&password),
            is_folder: parts.is_empty() || path.ends_with('/'),
            folder: parts.join("/"),
        })
    }
}

/// Leaves the password out.
impl fmt::Debug for Pasted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pasted")
            .field("protocol", &self.protocol)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("folder", &self.folder)
            .finish_non_exhaustive()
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

    /// The connection with a key of its own: another one may have been saved first under this
    /// address and moved away since.
    pub fn with_key(&self, mut connection: Connection) -> Connection {
        if !connection.kept_as.is_empty() {
            return connection;
        }
        let id = connection.id();
        if let Some(known) = self.get(&id) {
            connection.kept_as.clone_from(&known.kept_as);
            return connection;
        }
        let is_taken = |key: &str| self.list.iter().any(|known| known.key() == key);
        if is_taken(&id) {
            let mut others = (2..).map(|number: u32| format!("{id}#{number}"));
            connection.kept_as = others.find(|key| !is_taken(key)).unwrap_or_default();
        }
        connection
    }

    /// Takes the place of the one with the same key, or goes to the end.
    pub fn set(&mut self, connection: Connection) {
        let (key, id) = (connection.key(), connection.id());
        self.list
            .retain(|known| known.key() == key || known.id() != id);
        match self.list.iter_mut().find(|known| known.key() == key) {
            Some(known) => *known = connection,
            None => self.list.push(connection),
        }
    }

    pub fn remove(&mut self, key: &str) {
        self.list.retain(|known| known.key() != key);
    }

    /// One place up or down in the list.
    pub fn shift(&mut self, key: &str, up: bool) {
        let Some(at) = self.list.iter().position(|known| known.key() == key) else {
            return;
        };
        let other = if up { at.checked_sub(1) } else { Some(at + 1) };
        if let Some(other) = other.filter(|other| *other < self.list.len()) {
            self.list.swap(at, other);
        }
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

    fn pasted(text: &str) -> Pasted {
        Pasted::parse(text).unwrap_or_else(|error| panic!("{text}: {error:?}"))
    }

    #[test]
    fn what_people_paste_is_taken_apart() {
        let one = pasted(" https://example.org:3923/pics/ \n");
        assert_eq!(one.protocol, Some(Protocol::Copypartys));
        assert_eq!((&*one.host, one.port), ("example.org", Some(3923)));
        assert_eq!((&*one.folder, one.is_folder), ("pics", true));

        let one = pasted("nas:3923");
        assert_eq!(
            (one.protocol, &*one.host, one.port),
            (None, "nas", Some(3923))
        );
        let one = pasted("192.0.2.5:3923/photos/Lisbon%202025");
        assert_eq!((&*one.host, one.port), ("192.0.2.5", Some(3923)));
        assert_eq!((&*one.folder, one.is_folder), ("photos/Lisbon 2025", false));

        let one = pasted("http://u:p%40ss@NAS:3923/x");
        assert_eq!((&*one.user, &*one.password), ("u", "p@ss"));
        assert_eq!((&*one.host, &*one.folder), ("nas", "x"));
        assert!(!format!("{one:?}").contains("p@ss"));
        let one = pasted("http://nas:3923/photos/?pw=secret&v#gallery");
        assert_eq!((&*one.password, &*one.folder), ("secret", "photos"));

        for (text, host, port) in [
            ("[::1]:3923", "::1", Some(3923)),
            ("[::1]", "::1", None),
            ("fe80::1", "fe80::1", None),
            ("https://[2001:db8::5]/", "2001:db8::5", Some(443)),
            ("nas", "nas", None),
            ("nas:", "nas", None),
            ("HTTP://nas", "nas", Some(80)),
            ("copyparty://nas", "nas", Some(3923)),
            ("<sftp://nas.>", "nas", Some(22)),
            ("ssh://nas:2222", "nas", Some(2222)),
        ] {
            let one = pasted(text);
            assert_eq!((&*one.host, one.port), (host, port), "{text}");
        }
        assert_eq!(pasted("sftp://nas").protocol, Some(Protocol::Sftp));
        assert_eq!(pasted("me@nas:/home/me").folder, "home/me");
    }

    #[test]
    fn a_text_that_names_no_server_says_why() {
        let wrong = |text| Pasted::parse(text).unwrap_err();
        assert_eq!(wrong("  "), PasteError::Empty);
        assert_eq!(wrong("http://"), PasteError::Empty);
        assert_eq!(wrong("my nas"), PasteError::Host);
        assert_eq!(wrong(r"\\\\nas\photos"), PasteError::Host);
        assert_eq!(wrong("nas:99999"), PasteError::Port);
        assert_eq!(wrong("nas:0"), PasteError::Port);
        assert_eq!(wrong("nas:photos"), PasteError::Port);
        assert_eq!(wrong("gopher://nas"), PasteError::Protocol);
    }

    #[test]
    fn a_new_address_keeps_the_key() {
        let mut saved = Connections::default();
        let old = Connection::new(Protocol::Copyparty, "nas");
        saved.set(old.clone());
        let mut moved = Connection::new(Protocol::Copypartys, "nas");
        moved.replaces(&old);
        assert_eq!(moved.key(), "copyparty://nas");
        saved.set(moved.clone());
        assert_eq!(saved.list, [moved.clone()]);

        // A new one at the old address gets no password of the other.
        let new = saved.with_key(old.clone());
        assert_eq!(new.key(), "copyparty://nas#2");
        assert_eq!(new.id(), "copyparty://nas");
        saved.set(new);
        assert_eq!(saved.list.len(), 2);
        assert_eq!(saved.with_key(old.clone()).key(), "copyparty://nas#2");

        let mut back = old.clone();
        back.replaces(&moved);
        assert_eq!(back.kept_as, "");
        saved.remove("copyparty://nas#2");
        assert_eq!(saved.list, [moved]);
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
        one.cache_files = false;
        one.read_only = true;
        connections.set(one.clone());
        connections.set(Connection::new(Protocol::Copyparty, "host"));
        connections.save(&paths).unwrap();
        let loaded = Connections::load(&paths).unwrap();
        assert_eq!(loaded, connections);
        assert_eq!(loaded.get("sftp://host"), Some(&one));
        assert_eq!(loaded.list.len(), 2);
    }
}
