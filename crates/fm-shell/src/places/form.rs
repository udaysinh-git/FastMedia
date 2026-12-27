//! What the user types about a server, and the work that follows from it.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use fm_config::{Connection, Protocol, RemoteUrl};
use fm_core::Cancel;
use fm_engine::Servers;
use fm_ui::t;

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
    pub name: String,
    pub host: String,
    pub port: String,
    pub folder: String,
    pub user: String,
    /// Empty leaves the saved one alone.
    pub password: String,
    pub key_file: String,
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
    Tested(Result<(), String>),
    /// The folder to open, and why the password is not in the key store.
    Saved(Result<(PathBuf, Option<String>), String>),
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
                Kind::Test => Answer::Tested(Err(String::new())),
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
            port,
            key_file: key_file.unwrap_or_default().into_owned(),
            name: shown.name,
            host: shown.host,
            folder: shown.folder,
            user: shown.user,
            password: String::new(),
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

    /// An address that was pasted as the host fills the other fields.
    pub fn take_address(&mut self) {
        let text = self.host.trim();
        let text = match text.split_once("://") {
            Some(("http", rest)) => format!("copyparty://{}", with_port(rest, 80)),
            Some(("https", rest)) => format!("copypartys://{}", with_port(rest, 443)),
            _ => text.to_owned(),
        };
        let Ok(url) = RemoteUrl::parse(&text) else {
            return;
        };
        let Connection {
            protocol,
            host,
            port,
            user,
            ..
        } = url.connection;
        self.is_sftp = protocol == Protocol::Sftp;
        self.https = protocol == Protocol::Copypartys;
        self.host = host;
        self.port = if port == protocol.usual_port() {
            String::new()
        } else {
            port.to_string()
        };
        if !user.is_empty() {
            self.user = user;
        }
        let folder = String::from_utf8_lossy(&url.path);
        if folder != "/" {
            self.folder = folder.into_owned();
        }
    }

    fn connection(&self) -> Result<Connection, (Field, String)> {
        let host = self.host.trim().trim_matches(['[', ']']);
        if host.is_empty() {
            return Err((Field::Host, t!("places-needs-host")));
        }
        if host.contains(['/', ' ', '@', '?', '#']) {
            return Err((Field::Host, t!("places-wrong-host")));
        }
        let mut connection = Connection::new(self.protocol(), host.to_ascii_lowercase());
        let port = self.port.trim();
        if !port.is_empty() {
            let port = port.parse().ok().filter(|port| *port > 0);
            connection.port = port.ok_or_else(|| (Field::Port, t!("places-wrong-port")))?;
        }
        connection.name = self.name.trim().to_owned();
        connection.user = self.user.trim().to_owned();
        if self.is_sftp && connection.user.is_empty() {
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
        connection.host_key = old.and_then(|old| old.host_key.clone());
        let id = connection.id();
        let is_other = self.old.as_ref().is_none_or(|old| old.id() != id);
        if is_other && saved().iter().any(|known| known.id() == id) {
            return Err((Field::Host, t!("places-known-host")));
        }
        Ok(connection)
    }

    /// `None` when a field is wrong, which the dialog then shows.
    fn checked(&mut self) -> Option<Connection> {
        self.take_address();
        self.result = None;
        match self.connection() {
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
            Answer::Tested(result.map_err(|error| {
                let text = explain(&error);
                match reason(&error) {
                    Some(reason) => format!("{text} {reason}"),
                    None => text,
                }
            }))
        });
    }

    pub fn save(&mut self, servers: Servers) {
        let Some(connection) = self.checked() else {
            return;
        };
        let password = given(&self.password);
        let old = self.old.clone();
        self.work = Work::start(Kind::Save, move |_| {
            let result = servers.save(&connection, password);
            if result.is_ok()
                && let Some(old) = old.filter(|old| old.id() != connection.id())
                && let Err(error) = servers.remove(&old)
            {
                tracing::warn!(error, "the connection from before is still there");
            }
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
        let connection = Connection {
            user: self.user.trim().to_owned(),
            ..old.clone()
        };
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
            if result.is_ok()
                && old.id() != connection.id()
                && let Err(error) = servers.remove(&old)
            {
                tracing::warn!(error, "the connection from before is still there");
            }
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

/// `host/path` with a port, when it has none.
fn with_port(rest: &str, port: u16) -> String {
    let (server, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let after = server.rsplit_once(']').map_or(server, |(_, after)| after);
    if after.contains(':') {
        rest.to_owned()
    } else {
        format!("{server}:{port}{path}")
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
