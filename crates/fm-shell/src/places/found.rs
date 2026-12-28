//! Servers that announce themselves in the network, and addresses that a person types.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use fm_config::{Connection, Pasted, Protocol};
use fm_core::tune;
use fm_engine::{Finder, FoundServer, Servers};

use super::{folder_url, saved, shared, wake};

/// The one that looks, and whether it also listens.
static FINDER: Mutex<Option<(Finder, bool)>> = Mutex::new(None);

/// Windows asks the user about the firewall when a program listens. That question comes only when
/// the user wants to add a server, and never at the start.
const LISTENS_AT_ONCE: bool = !cfg!(windows);

/// Looks for servers in the network from now on, unless the user wants none. Never blocks.
pub(super) fn look(servers: &Servers, is_wanted: bool) {
    let mut finder = FINDER.lock().unwrap_or_else(PoisonError::into_inner);
    if !tune::FIND_SERVERS.is_on() {
        *finder = None;
        shared().found = Arc::default();
        return;
    }
    let listen = is_wanted || LISTENS_AT_ONCE;
    if finder
        .as_ref()
        .is_some_and(|(_, listens)| *listens || !listen)
    {
        return;
    }
    let started = servers.find(listen, |found| {
        shared().found = found.into();
        wake();
    });
    match started {
        Ok(new) => *finder = Some((new, listen)),
        Err(error) => tracing::debug!(%error, "cannot look for servers in the network"),
    }
}

/// Those that are not in the list of the user yet.
pub(crate) fn found() -> Vec<FoundServer> {
    let saved = saved();
    let found = Arc::clone(&shared().found);
    let is_new = |one: &&FoundServer| {
        let same = |known: &Connection| known.port == one.port && known.host == one.host;
        // The same one can be saved under its other name.
        let named = |known: &Connection| known.port == one.port && known.name == one.name;
        !saved.iter().any(|known| same(known) || named(known))
    };
    found.iter().filter(is_new).cloned().collect()
}

/// What the field for the host understands.
pub(crate) fn address_of(one: &FoundServer) -> String {
    let mut connection = Connection::new(one.protocol, &*one.host);
    connection.port = one.port;
    connection.url(format!("/{}/", one.folder).as_bytes())
}

/// Where a typed text leads to.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Typed {
    /// On a saved server.
    Open(PathBuf),
    /// Nobody has saved this server.
    Unknown(String),
}

/// `nas/photos` with the name or host of a saved server, and addresses as a browser has them. Paths
/// of this computer and words are `None`.
pub(crate) fn typed(text: &str) -> Option<Typed> {
    typed_among(text, &saved())
}

fn typed_among(text: &str, saved: &[Connection]) -> Option<Typed> {
    let text = text.trim();
    let is_drive = text.as_bytes().get(1) == Some(&b':');
    if text.starts_with(['/', '\\', '~', '.']) || is_drive {
        return None;
    }
    if !text.contains("://") {
        let (first, rest) = text.split_once('/').unwrap_or((text, ""));
        let first = first.trim();
        let named = |known: &&Connection| {
            known.to_string().eq_ignore_ascii_case(first) || known.host.eq_ignore_ascii_case(first)
        };
        if let Some(known) = saved.iter().find(named) {
            return Some(Typed::Open(open(known, rest)));
        }
    }
    let one = Pasted::parse(text).ok()?;
    if one.protocol.is_none() && (one.port.is_none() || text.contains(char::is_whitespace)) {
        return None;
    }
    let is_it = |known: &&Connection| {
        let speaks = match one.protocol {
            None => true,
            Some(Protocol::Copypartys) if one.is_web => {
                matches!(
                    known.protocol,
                    Protocol::Copypartys | Protocol::Webdavs | Protocol::S3s
                )
            }
            Some(Protocol::Copyparty) if one.is_web => known.protocol.is_open(),
            Some(protocol) => known.protocol == protocol,
        };
        speaks
            && known.host == one.host
            && one.port.is_none_or(|port| port == known.port)
            && (one.user.is_empty() || one.user == known.user)
    };
    Some(match saved.iter().find(is_it) {
        Some(known) if one.folder.is_empty() => Typed::Open(super::first_folder(known)),
        Some(known) => Typed::Open(open(known, &one.folder)),
        None => Typed::Unknown(text.to_owned()),
    })
}

/// A file stays without a slash, so that the viewer takes it.
fn open(known: &Connection, path: &str) -> PathBuf {
    if path.trim_matches('/').is_empty() {
        return super::first_folder(known);
    }
    let folder = folder_url(known, path.as_bytes());
    let text = folder.to_string_lossy();
    let file = text.trim_end_matches('/');
    if !path.ends_with('/') && fm_engine::is_remote_file(file) {
        return file.into();
    }
    folder
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_address_finds_a_saved_server() {
        let mut nas = Connection::new(Protocol::Copyparty, "10.0.0.5");
        nas.name = "NAS".into();
        nas.folder = "photos".into();
        let saved = [nas, Connection::new(Protocol::Sftp, "box")];
        let typed = |text: &str| typed_among(text, &saved);
        let open = |url: &str| Some(Typed::Open(url.into()));
        assert_eq!(typed("nas"), open("copyparty://10.0.0.5/photos/"));
        assert_eq!(
            typed("nas/a b/2024"),
            open("copyparty://10.0.0.5/a%20b/2024/")
        );
        assert_eq!(typed("nas/a.jpg"), open("copyparty://10.0.0.5/a.jpg"));
        assert_eq!(
            typed("http://10.0.0.5:3923/music/"),
            open("copyparty://10.0.0.5/music/")
        );
        assert_eq!(typed("sftp://box/home"), open("sftp://box/home/"));
        let other = "http://10.0.0.6:3923/music/";
        assert_eq!(typed(other), Some(Typed::Unknown(other.into())));
        assert_eq!(
            typed("10.0.0.6:3923"),
            Some(Typed::Unknown("10.0.0.6:3923".into()))
        );
        for text in [
            "",
            "holiday",
            "/home/me",
            "C:\\a",
            "~/a",
            "my holiday/b",
            "./a",
        ] {
            assert_eq!(typed(text), None, "{text}");
        }
    }
}
