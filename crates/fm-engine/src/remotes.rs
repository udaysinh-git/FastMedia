//! The servers of the engine. Nothing in here runs before the first address of a server.

#[cfg(feature = "net")]
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
#[cfg(feature = "net")]
use std::sync::{Mutex, MutexGuard, PoisonError};

use fm_config::{Connection, RemoteUrl};
#[cfg(feature = "net")]
use fm_config::{Paths, Protocol, Settings};
#[cfg(feature = "net")]
use fm_core::Cause;
use fm_core::{
    ByteSource, Cancel, Challenge, FormatId, Location, MediaKind, PlaceId, Trust, VfsError,
};
use fm_core::{VPath, VfsErrorKind};
#[cfg(feature = "net")]
use fm_net::{Net, SaveError, Secret};
#[cfg(feature = "net")]
use fm_vfs::{ListOpts, RemoteStorage};
use fm_vfs::{Places, Storage};

/// Shows the fingerprint of a server to the user and waits for the answer. Called on a worker
/// thread.
pub type AskTrust = Arc<dyn Fn(&Challenge) -> Trust + Send + Sync>;

/// A password for the server on the command line, where others could read it.
#[cfg(feature = "net")]
const PASSWORD: &str = "FASTMEDIA_PASSWORD";
/// The fingerprint that its host key must have, as `ssh-keygen -l` prints it.
#[cfg(feature = "net")]
const HOST_KEY: &str = "FASTMEDIA_HOST_KEY";

/// Whether a text is the address of a server, such as `sftp://user@host/path`.
pub fn is_remote_url(text: &str) -> bool {
    RemoteUrl::is_one(text)
}

/// Whether an address leads to a file for the viewer and not to a folder. Only its name counts, so
/// this asks nobody. A slash at the end always means a folder.
pub fn is_remote_file(text: &str) -> bool {
    RemoteUrl::parse(text).is_ok_and(|url| {
        // Somebody names this one file, so `ts` is a film here.
        let format = FormatId::from_name(&String::from_utf8_lossy(&url.path));
        let kind = format.map_or(MediaKind::Other, FormatId::kind);
        let is_shown = matches!(
            kind,
            MediaKind::Image
                | MediaKind::Video
                | MediaKind::Audio
                | MediaKind::Model
                | MediaKind::Splat
        );
        !url.is_folder && is_shown
    })
}

#[derive(Default)]
pub(crate) struct Remotes {
    places: Places,
    data_dir: OnceLock<Option<PathBuf>>,
    #[cfg(feature = "net")]
    net: OnceLock<Arc<Net>>,
    #[cfg(feature = "net")]
    open: Mutex<HashMap<PlaceId, Open>>,
    #[cfg(feature = "net")]
    ask: OnceLock<AskTrust>,
}

#[cfg(feature = "net")]
struct Open {
    connection: Connection,
    storage: Arc<RemoteStorage>,
}

impl Remotes {
    /// Counts until the first server is opened.
    pub fn set_data_dir(&self, folder: Option<PathBuf>) {
        // Only the first one can count.
        let _ = self.data_dir.set(folder);
    }

    pub fn storage(&self, place: PlaceId) -> Result<Arc<dyn Storage>, VfsError> {
        self.places.get(place)
    }
}

#[cfg(feature = "net")]
impl Remotes {
    pub fn net(&self) -> &Arc<Net> {
        self.net.get_or_init(|| {
            let folder = self.data_dir.get().cloned().flatten();
            let mut paths = Paths::resolve(folder);
            let (settings, _) = Settings::load(&paths);
            paths.cache = settings.cache_folder(&paths);
            let net = Net::new(paths);
            if let Some(ask) = self.ask.get() {
                net.set_trust_prompt(Arc::clone(ask));
            }
            Arc::new(net)
        })
    }

    fn open(&self) -> MutexGuard<'_, HashMap<PlaceId, Open>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn storage_of(&self, location: &Location) -> Option<Arc<RemoteStorage>> {
        let open = self.open();
        Some(Arc::clone(&open.get(&location.place)?.storage))
    }

    /// Gives an open place another session with the server. The first request connects.
    fn renew(&self, connection: &Connection) {
        let place = Net::place(connection);
        let mut open = self.open();
        let Some(open) = open.get_mut(&place) else {
            return;
        };
        match self.net().open(connection) {
            Ok(storage) => {
                open.storage = Arc::new(storage);
                open.connection = connection.clone();
                self.places
                    .add(Arc::clone(&open.storage) as Arc<dyn Storage>);
            }
            Err(error) => tracing::warn!(%error, "a place cannot be opened again"),
        }
    }

    /// Makes the place of an address and says where in it the address leads. Reads the saved
    /// connections, and leaves the network to the first request.
    pub fn resolve(&self, url: &str) -> Result<Location, VfsError> {
        let error = |source: fm_core::BoxError| VfsError {
            source: Some(source),
            ..VfsErrorKind::NameNotAllowed.into()
        };
        let unread = |wrong: String| {
            tracing::warn!(wrong, "cannot read the saved servers");
            Cause::SavedServers.error(VfsErrorKind::Other)
        };
        let url = RemoteUrl::parse(url).map_err(|wrong| error(wrong.into()))?;
        let net = self.net();
        let saved = net.connections().map_err(unread)?;
        let known = saved.get(&url.connection.id()).cloned();
        let mut connection = known.unwrap_or_else(|| saved.with_key(url.connection));
        let environment = |name| std::env::var(name).ok().filter(|text| !text.is_empty());
        if let Some(password) = environment(PASSWORD) {
            net.set_password(&connection, Some(Secret::new(password)));
        }
        if connection.host_key.is_none() && connection.protocol == Protocol::Sftp {
            connection.host_key = environment(HOST_KEY);
        }
        let place = Net::place(&connection);
        let location = Location {
            place,
            path: VPath::remote(url.path),
            member: None,
        };
        // The place holds a session with the server, which the next folder can use too.
        let mut open = self.open();
        let known = open.get(&place);
        let is_same = |open: &Open| {
            let open = &open.connection;
            open.id() == connection.id() && open.key_file == connection.key_file
        };
        if known.is_some_and(is_same) {
            return Ok(location);
        }
        let storage = Arc::new(net.open(&connection)?);
        self.places.add(Arc::clone(&storage) as Arc<dyn Storage>);
        let new = Open {
            connection,
            storage,
        };
        open.insert(place, new);
        Ok(location)
    }
}

/// The saved servers and what is open on them. A clone means the same servers and can go to any
/// thread, which most of these methods need: they read files, wait for the key store or connect.
/// Without the `net` feature there are none.
#[derive(Clone)]
#[cfg_attr(not(feature = "net"), expect(dead_code))]
pub struct Servers(pub(crate) Arc<Remotes>);

#[cfg(feature = "net")]
impl Servers {
    /// Who decides about unknown and changed host keys. Only the first one counts. Touches nothing.
    pub fn set_trust_prompt(&self, ask: AskTrust) {
        if self.0.ask.set(Arc::clone(&ask)).is_ok()
            && let Some(net) = self.0.net.get()
        {
            net.set_trust_prompt(ask);
        }
    }

    /// In the order of the sidebar. The error is a line for the user.
    pub fn list(&self) -> Result<Vec<Connection>, String> {
        Ok(self.0.net().connections()?.list)
    }

    /// Saves a connection, and the password in the key store of the system. `None` leaves an
    /// earlier password alone. When the key store refuses, the answer is its reason, and the
    /// password counts until the program ends.
    pub fn save(
        &self,
        connection: &Connection,
        password: Option<String>,
    ) -> Result<Option<String>, String> {
        let net = self.0.net();
        let connection = &net.with_key(connection);
        let secret = password.map(Secret::new);
        let saved = net.save(connection, secret.as_ref());
        self.0.renew(connection);
        match saved {
            Ok(()) => {
                if secret.is_some() {
                    net.set_password(connection, None);
                }
                Ok(None)
            }
            Err(SaveError::KeyStore(reason)) => {
                net.set_password(connection, secret);
                Ok(Some(reason))
            }
            Err(error @ SaveError::File(_)) => Err(error.to_string()),
        }
    }

    /// Forgets a connection and its password.
    pub fn remove(&self, connection: &Connection) -> Result<(), String> {
        self.close(connection);
        match self.0.net().remove(connection) {
            // Without a key store there was no password in it.
            Err(SaveError::KeyStore(reason)) => {
                tracing::debug!(reason, "no password is removed");
                Ok(())
            }
            result => result.map_err(|error| error.to_string()),
        }
    }

    /// Bytes of opened files that this computer keeps of a server. Reads the disk.
    pub fn kept(&self, connection: &Connection) -> u64 {
        self.0.net().kept(connection)
    }

    /// Removes these files. The error is a line for the log.
    pub fn forget_files(&self, connection: &Connection) -> Result<(), String> {
        let forgotten = self.0.net().forget_files(connection);
        forgotten.map_err(|error| error.to_string())
    }

    /// For this session only. An open place logs in with it again.
    pub fn set_password(&self, connection: &Connection, password: String) {
        let secret = Secret::new(password);
        self.0.net().set_password(connection, Some(secret));
        self.0.renew(connection);
    }

    /// Connects and lists the folder of the connection, without saving anything. Without a
    /// password the known one is taken.
    pub fn test(
        &self,
        connection: &Connection,
        password: Option<String>,
        cancel: &Cancel,
    ) -> Result<(), VfsError> {
        let folder = first_folder(connection);
        let secret = password.map(Secret::new);
        let net = self.0.net();
        net.test(&net.with_key(connection), secret, &folder, cancel)
    }

    /// The next request connects again, which it does not after a refused login or host key.
    pub fn renew(&self, connection: &Connection) {
        self.0.renew(connection);
    }

    /// Ends the session with the server as soon as nobody reads from it any more.
    pub fn close(&self, connection: &Connection) {
        let place = Net::place(connection);
        self.0.open().remove(&place);
        self.0.places.remove(place);
    }

    /// The address of something in the place of an earlier `Command::OpenUrl`. `None` for local
    /// files. Never blocks.
    pub fn url(&self, location: &Location) -> Option<String> {
        let open = self.0.open();
        let connection = &open.get(&location.place)?.connection;
        Some(connection.url(location.path.as_bytes()))
    }

    /// Whether something about the files of this place may stay on this computer. Never blocks.
    pub fn may_keep(&self, location: &Location) -> bool {
        let open = self.0.open();
        let place = open.get(&location.place);
        place.is_some_and(|place| place.connection.cache_files)
    }

    /// Bytes that are there and all bytes, for a file that is being fetched. Never blocks.
    pub fn fetching(&self, location: &Location) -> Option<(u64, u64)> {
        self.0.storage_of(location)?.fetching(&location.path)
    }

    /// Whether the last request to an open place did not reach the server. Never blocks.
    pub fn is_offline(&self, connection: &Connection) -> bool {
        let open = self.0.open();
        let place = open.get(&Net::place(connection));
        place.is_some_and(|place| place.storage.is_offline())
    }

    /// When the server has told last what is in a folder. Never blocks.
    pub fn checked(&self, folder: &Location) -> Option<std::time::SystemTime> {
        self.0.storage_of(folder)?.checked(&folder.path)
    }

    /// Asks an open place whether it is there again, with one small request. `Unsupported` when
    /// the place was closed. Blocks.
    pub fn probe(&self, connection: &Connection, cancel: &Cancel) -> Result<(), VfsError> {
        let place = Net::place(connection);
        let storage = self
            .0
            .open()
            .get(&place)
            .map(|open| Arc::clone(&open.storage));
        let storage = storage.ok_or(VfsErrorKind::Unsupported)?;
        storage.probe(&first_folder(connection), cancel)
    }

    /// The names of the files and folders in a folder of the same place. Blocks.
    pub fn names(
        &self,
        location: &Location,
        folder: &VPath,
        cancel: &Cancel,
    ) -> Result<Vec<String>, VfsError> {
        let storage = self.0.storage_of(location);
        let storage = storage.ok_or(VfsErrorKind::Offline)?;
        let mut names = Vec::new();
        storage.list(folder, ListOpts::default(), cancel, &mut |page| {
            let page = page.entries.iter();
            names.extend(page.map(|entry| entry.name.display().into_owned()));
            Ok(())
        })?;
        Ok(names)
    }

    /// All bytes of a file, which may be kept on this computer. Blocks.
    pub fn read_whole(
        &self,
        location: &Location,
        max_bytes: u64,
        cancel: &Cancel,
    ) -> Result<Vec<u8>, VfsError> {
        const PIECE: usize = 1 << 20;
        let storage = self.0.storage_of(location);
        let storage = storage.ok_or(VfsErrorKind::Offline)?;
        let file = storage.open(&location.path, max_bytes, cancel)?;
        if let Some(bytes) = file.whole() {
            return Ok(bytes.to_vec());
        }
        let mut bytes = Vec::new();
        loop {
            let there = bytes.len();
            bytes.resize(there + PIECE, 0);
            let count = file.read_at(there as u64, &mut bytes[there..], cancel)?;
            bytes.truncate(there + count);
            if count == 0 {
                return Ok(bytes);
            }
        }
    }

    /// For readers that jump, like a video player. Blocks.
    pub fn read(
        &self,
        location: &Location,
        cancel: &Cancel,
    ) -> Result<Arc<dyn ByteSource>, VfsError> {
        let storage = self.0.storage_of(location);
        let storage = storage.ok_or(VfsErrorKind::Offline)?;
        storage.open_ranged(&location.path, None, cancel)
    }
}

/// The folder that opens first in a place.
#[cfg_attr(not(feature = "net"), allow(dead_code))]
fn first_folder(connection: &Connection) -> VPath {
    let folder = connection.folder.trim_matches('/');
    VPath::remote(format!("/{folder}").into_bytes())
}

#[cfg(not(feature = "net"))]
#[allow(clippy::unused_self)]
impl Servers {
    pub fn set_trust_prompt(&self, _: AskTrust) {}

    pub fn list(&self) -> Result<Vec<Connection>, String> {
        Ok(Vec::new())
    }

    pub fn save(&self, _: &Connection, _: Option<String>) -> Result<Option<String>, String> {
        Err("this build knows no servers".into())
    }

    pub fn remove(&self, _: &Connection) -> Result<(), String> {
        Err("this build knows no servers".into())
    }

    pub fn kept(&self, _: &Connection) -> u64 {
        0
    }

    pub fn forget_files(&self, _: &Connection) -> Result<(), String> {
        Ok(())
    }

    pub fn set_password(&self, _: &Connection, _: String) {}

    pub fn test(&self, _: &Connection, _: Option<String>, _: &Cancel) -> Result<(), VfsError> {
        Err(VfsErrorKind::Unsupported.into())
    }

    pub fn renew(&self, _: &Connection) {}

    pub fn close(&self, _: &Connection) {}

    pub fn url(&self, _: &Location) -> Option<String> {
        None
    }

    pub fn may_keep(&self, _: &Location) -> bool {
        false
    }

    pub fn fetching(&self, _: &Location) -> Option<(u64, u64)> {
        None
    }

    pub fn is_offline(&self, _: &Connection) -> bool {
        false
    }

    pub fn checked(&self, _: &Location) -> Option<std::time::SystemTime> {
        None
    }

    pub fn probe(&self, _: &Connection, _: &Cancel) -> Result<(), VfsError> {
        Err(VfsErrorKind::Unsupported.into())
    }

    pub fn read_whole(&self, _: &Location, _: u64, _: &Cancel) -> Result<Vec<u8>, VfsError> {
        Err(VfsErrorKind::Unsupported.into())
    }

    pub fn names(&self, _: &Location, _: &VPath, _: &Cancel) -> Result<Vec<String>, VfsError> {
        Err(VfsErrorKind::Unsupported.into())
    }

    pub fn read(&self, _: &Location, _: &Cancel) -> Result<Arc<dyn ByteSource>, VfsError> {
        Err(VfsErrorKind::Unsupported.into())
    }
}
