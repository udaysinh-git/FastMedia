//! What the user types about a server, and the work that follows from it.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, OnceLock};

use fm_config::{Connection, PasteError, Pasted, Protocol, RemoteUrl};
use fm_core::{Cancel, Cause};
use fm_engine::Servers;
use fm_ui::t;

use super::pick::PickedFile;
use super::{explain, first_folder, folder_url, list_servers, reason, saved, wake};
use crate::args::remote_url;
use crate::startup::spawn;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Field {
    Host,
    Port,
    Folder,
    User,
    Password,
    KeyFile,
}

/// The dialog that adds a server or changes one.
pub(super) struct Form {
    /// The connection as it is saved.
    pub old: Option<Connection>,
    pub is_sftp: bool,
    pub https: bool,
    /// Nothing on the server is changed from here.
    pub read_only: bool,
    pub name: String,
    pub host: String,
    pub port: String,
    pub folder: String,
    pub user: String,
    /// Empty leaves the saved one alone.
    pub password: String,
    pub key_file: String,
    /// From the dialog of the system.
    pub picked: PickedFile,
    pub error: Option<(Field, String)>,
    /// What the last test or an attempt to save has said.
    pub result: Option<Result<String, String>>,
    pub work: Option<Work>,
    /// The first field has not got the focus yet.
    pub is_new: bool,
}

pub(super) struct Work {
    pub kind: Kind,
    inbox: Receiver<Answer>,
    pub cancel: Cancel,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Kind {
    Test,
    Save,
}

pub(super) enum Answer {
    Tested(Result<(), Failure>),
    /// The folder to open, and why the password is not in the key store.
    Saved(Result<(PathBuf, Option<String>), String>),
}

#[derive(Default)]
pub(super) struct Failure {
    pub text: String,
    pub cause: Option<Cause>,
}

impl Work {
    fn start(kind: Kind, run: impl FnOnce(&Cancel) -> Answer + Send + 'static) -> Option<Self> {
        let (answer, inbox) = channel();
        let cancel = Cancel::new();
        let token = cancel.clone();
        let started = spawn("servers", move || {
            // Nobody listens any more when the dialog was closed.
            let _ = answer.send(run(&token));
            wake();
        });
        if let Err(error) = started {
            tracing::error!(%error, "cannot work on a connection");
            return None;
        }
        Some(Self {
            kind,
            inbox,
            cancel,
        })
    }

    fn take(&self) -> Option<Answer> {
        match self.inbox.try_recv() {
            Ok(answer) => Some(answer),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(match self.kind {
                Kind::Test => Answer::Tested(Err(Failure::default())),
                Kind::Save => Answer::Saved(Err(String::new())),
            }),
        }
    }
}

/// The answer of the worker, once.
pub(super) fn finished(work: &mut Option<Work>) -> Option<Answer> {
    let answer = work.as_ref()?.take()?;
    *work = None;
    Some(answer)
}

fn given(password: &str) -> Option<String> {
    (!password.is_empty()).then(|| password.to_owned())
}

impl Form {
    pub fn new(old: Option<Connection>) -> Self {
        let shown = old
            .clone()
            .unwrap_or_else(|| Connection::new(Protocol::Copyparty, ""));
        let port = if shown.port == shown.protocol.usual_port() {
            String::new()
        } else {
            shown.port.to_string()
        };
        let key_file = shown.key_file.as_deref().map(Path::to_string_lossy);
        Self {
            is_sftp: shown.protocol == Protocol::Sftp,
            https: shown.protocol == Protocol::Copypartys,
            read_only: shown.read_only,
            port,
            key_file: key_file.unwrap_or_default().into_owned(),
            name: shown.name,
            host: shown.host,
            folder: shown.folder,
            user: shown.user,
            password: String::new(),
            picked: PickedFile::default(),
            old,
            error: None,
            result: None,
            work: None,
            is_new: true,
        }
    }

    pub fn protocol(&self) -> Protocol {
        match (self.is_sftp, self.https) {
            (true, _) => Protocol::Sftp,
            (false, true) => Protocol::Copypartys,
            (false, false) => Protocol::Copyparty,
        }
    }

    /// An address in the field for the host fills the other fields.
    pub fn take_address(&mut self) -> Result<(), (Field, String)> {
        let one = Pasted::parse(&self.host).map_err(|error| match error {
            PasteError::Empty => (Field::Host, t!("places-needs-host")),
            PasteError::Host => (Field::Host, t!("places-wrong-host")),
            PasteError::Port => (Field::Host, t!("places-wrong-address-port")),
            PasteError::Protocol => (Field::Host, t!("places-wrong-protocol")),
        })?;
        if let Some(protocol) = one.protocol {
            self.is_sftp = protocol == Protocol::Sftp;
            self.https = protocol == Protocol::Copypartys;
        } else if one.port == Some(443) && !self.is_sftp {
            self.https = true;
        }
        if let Some(port) = one.port {
            self.set_port(port);
        }
        // The browser opens the folder of a file.
        let mut folder = one.folder;
        if !one.is_folder && fm_engine::is_remote_file(&format!("copyparty://host/{folder}")) {
            folder.truncate(folder.rfind('/').unwrap_or(0));
        }
        self.host = one.host;
        for (new, to) in [
            (one.user, &mut self.user),
            (one.password, &mut self.password),
            (folder, &mut self.folder),
        ] {
            if !new.is_empty() {
                *to = new;
            }
        }
        Ok(())
    }

    fn set_port(&mut self, port: u16) {
        self.port = if port == self.protocol().usual_port() {
            String::new()
        } else {
            port.to_string()
        };
    }

    /// The server has said that it wants HTTPS.
    pub fn use_https(&mut self, port: u16) {
        self.https = true;
        self.set_port(port);
    }

    fn connection(&self) -> Result<Connection, (Field, String)> {
        let host = self.host.trim();
        let mut connection = Connection::new(self.protocol(), host.to_ascii_lowercase());
        let port = self.port.trim();
        if !port.is_empty() {
            let port = port.parse().ok().filter(|port| *port > 0);
            connection.port = port.ok_or_else(|| (Field::Port, t!("places-wrong-port")))?;
        }
        connection.name = self.name.trim().to_owned();
        connection.user = self.user.trim().to_owned();
        if self.is_sftp && connection.user.is_empty() && !fm_engine::ssh_user(host) {
            return Err((Field::User, t!("places-needs-user")));
        }
        connection.folder = self.folder.trim().trim_matches('/').to_owned();
        let key_file = self.key_file.trim();
        if self.is_sftp && !key_file.is_empty() {
            connection.key_file = Some(from_home(key_file));
        }
        let is_same_server = |old: &&Connection| {
            old.protocol == connection.protocol
                && (&old.host, old.port) == (&connection.host, connection.port)
        };
        let old = self.old.as_ref().filter(is_same_server);
        if let Some(old) = &self.old {
            connection.cache_files = old.cache_files;
        }
        connection.read_only = self.read_only;
        connection.approve(old.and_then(|old| old.approved().cloned()));
        if let Some(old) = &self.old {
            connection.replaces(old);
        }
        let id = connection.id();
        let is_other = self.old.as_ref().is_none_or(|old| old.id() != id);
        if is_other && saved().iter().any(|known| known.id() == id) {
            return Err((Field::Host, t!("places-known-host")));
        }
        Ok(connection)
    }

    /// `None` when a field is wrong, which the dialog then shows.
    fn checked(&mut self) -> Option<Connection> {
        self.result = None;
        match self.take_address().and_then(|()| self.connection()) {
            Ok(connection) => {
                self.error = None;
                Some(connection)
            }
            Err(error) => {
                self.error = Some(error);
                None
            }
        }
    }

    pub fn test(&mut self, servers: Servers) {
        let Some(connection) = self.checked() else {
            return;
        };
        let password = given(&self.password);
        self.work = Work::start(Kind::Test, move |cancel| {
            let result = servers.test(&connection, password, cancel);
            Answer::Tested(result.map_err(|error| Failure {
                text: match reason(&error) {
                    Some(reason) => format!("{} {reason}", explain(&error)),
                    None => explain(&error),
                },
                cause: Cause::of(&error).cloned(),
            }))
        });
    }

    pub fn save(&mut self, servers: Servers) {
        let Some(connection) = self.checked() else {
            return;
        };
        let password = given(&self.password);
        self.work = Work::start(Kind::Save, move |_| {
            let result = servers.save(&connection, password);
            list_servers(&servers);
            Answer::Saved(result.map(|refused| (first_folder(&connection), refused)))
        });
    }

    #[cfg(feature = "automation")]
    pub fn fill(&mut self, field: &str, text: &str) -> bool {
        let to = match field {
            "type" => {
                self.is_sftp = text == "sftp";
                return true;
            }
            "read_only" => {
                self.read_only = text == "true";
                return true;
            }
            "name" => &mut self.name,
            "host" => &mut self.host,
            "port" => &mut self.port,
            "folder" => &mut self.folder,
            "user" => &mut self.user,
            "password" => &mut self.password,
            "key" => &mut self.key_file,
            _ => return false,
        };
        text.clone_into(to);
        true
    }

    #[cfg(feature = "automation")]
    pub fn tested(&self) -> Option<&'static str> {
        self.result.as_ref().map(|result| match result {
            Ok(_) => "works",
            Err(_) => "failed",
        })
    }
}

/// The question whether to forget a server.
pub(super) struct Removal {
    pub connection: Connection,
    /// Bytes of its files on this computer. Not set until the disk has answered.
    kept: Arc<OnceLock<u64>>,
    pub with_files: bool,
}

impl Removal {
    pub fn new(connection: Connection, servers: Servers) -> Self {
        let kept: Arc<OnceLock<u64>> = Arc::default();
        let (to, of) = (Arc::clone(&kept), connection.clone());
        let started = spawn("servers", move || {
            // Only this thread sets it.
            let _ = to.set(servers.kept(&of));
            wake();
        });
        if let Err(error) = started {
            tracing::error!(%error, "cannot count the files of a server");
        }
        Self {
            connection,
            kept,
            with_files: true,
        }
    }

    pub fn kept(&self) -> u64 {
        self.kept.get().copied().unwrap_or_default()
    }
}

/// The dialog that asks for a password when a server has refused the last one.
pub(super) struct Login {
    pub connection: Connection,
    /// Of the server, decoded.
    path: Vec<u8>,
    pub user: String,
    pub password: String,
    pub remember: bool,
    pub error: Option<String>,
    pub work: Option<Work>,
    pub is_new: bool,
}

impl Login {
    pub fn new(connection: Connection, folder: &Path) -> Self {
        let url = remote_url(folder).and_then(|url| RemoteUrl::parse(url).ok());
        Self {
            path: url.map(|url| url.path).unwrap_or_default(),
            user: connection.user.clone(),
            password: String::new(),
            remember: true,
            error: None,
            work: None,
            is_new: true,
            connection,
        }
    }

    /// A copyparty server asks for a name only when it was started with `--usernames`.
    pub fn asks_for_user(&self) -> bool {
        self.connection.protocol == Protocol::Sftp || !self.connection.user.is_empty()
    }

    pub fn save(&mut self, servers: Servers) {
        let old = self.connection.clone();
        let mut connection = Connection {
            user: self.user.trim().to_owned(),
            ..old.clone()
        };
        connection.replaces(&old);
        if old.protocol == Protocol::Sftp && connection.user.is_empty() {
            self.error = Some(t!("places-needs-user"));
            return;
        }
        let (password, path) = (self.password.clone(), self.path.clone());
        let remember = self.remember;
        self.work = Work::start(Kind::Save, move |_| {
            let folder = folder_url(&connection, &path);
            if !remember {
                servers.set_password(&connection, password);
                return Answer::Saved(Ok((folder, None)));
            }
            let result = servers.save(&connection, Some(password));
            list_servers(&servers);
            Answer::Saved(result.map(|refused| (folder, refused)))
        });
    }

    #[cfg(feature = "automation")]
    pub fn fill(&mut self, field: &str, text: &str) -> bool {
        match field {
            "user" => text.clone_into(&mut self.user),
            "password" => text.clone_into(&mut self.password),
            _ => return false,
        }
        true
    }
}

/// `~` is the home folder, as in a terminal.
fn from_home(file: &str) -> PathBuf {
    let rest = file.strip_prefix("~/").or_else(|| file.strip_prefix("~\\"));
    match rest.zip(std::env::home_dir()) {
        Some((rest, home)) => home.join(rest),
        None => file.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(host: &str) -> Form {
        Form {
            host: host.into(),
            ..Form::new(None)
        }
    }

    #[test]
    fn a_pasted_address_fills_the_form() {
        let mut one = form("https://nas.local/Photos%201/");
        let connection = one.checked().unwrap();
        assert_eq!(connection.protocol, Protocol::Copypartys);
        assert_eq!((&*connection.host, connection.port), ("nas.local", 443));
        assert_eq!(connection.folder, "Photos 1");
        let mut one = form("sftp://me@nas");
        let connection = one.checked().unwrap();
        assert_eq!((&*connection.user, connection.port), ("me", 22));
        assert!(one.is_sftp && one.port.is_empty());
        let mut one = form(" http://u:p@nas:3923/a/b.jpg ");
        let connection = one.checked().unwrap();
        assert_eq!(connection.id(), "copyparty://u@nas");
        assert_eq!((&*connection.folder, &*one.password), ("a", "p"));
        assert_eq!((&*one.host, &*one.port), ("nas", ""));
        let mut one = form("[::1]:8080");
        let connection = one.checked().unwrap();
        assert_eq!((&*connection.host, connection.port), ("::1", 8080));
        // The field keeps the address without brackets, which is read again.
        assert_eq!(one.checked().unwrap(), connection);
        let mut one = form("nas:3923");
        one.https = true;
        assert_eq!(one.checked().unwrap().id(), "copypartys://nas");
    }

    #[test]
    fn an_edited_connection_keeps_its_key() {
        let old = Connection::new(Protocol::Copyparty, "nas");
        let mut form = Form::new(Some(old.clone()));
        form.use_https(8443);
        let new = form.checked().unwrap();
        assert_eq!(new.id(), "copypartys://nas:8443");
        assert_eq!(new.key(), old.key());
    }

    #[test]
    fn a_wrong_field_is_named() {
        let wrong = |change: fn(&mut Form)| {
            let mut form = form("nas");
            change(&mut form);
            assert!(form.checked().is_none());
            form.error.map(|(field, _)| field)
        };
        assert_eq!(wrong(|form| form.host.clear()), Some(Field::Host));
        assert_eq!(wrong(|form| form.host = "a b".into()), Some(Field::Host));
        assert_eq!(wrong(|form| form.port = "x".into()), Some(Field::Port));
        assert_eq!(wrong(|form| form.port = "0".into()), Some(Field::Port));
        assert_eq!(wrong(|form| form.is_sftp = true), Some(Field::User));
        assert_eq!(wrong(|form| form.host = "nas:x".into()), Some(Field::Host));
        assert_eq!(
            wrong(|form| form.host = "smb://nas".into()),
            Some(Field::Host)
        );
    }

    #[test]
    fn a_changed_connection_keeps_its_host_key() {
        let mut old = Connection::new(Protocol::Sftp, "nas");
        old.user = "me".into();
        old.host_key = Some("SHA256:abc".into());
        let mut form = Form::new(Some(old.clone()));
        form.user = "you".into();
        assert_eq!(form.checked().unwrap().host_key, old.host_key);
        form.port = "2222".into();
        assert_eq!(form.checked().unwrap().host_key, None);
    }
}
