//! The servers of the engine. Nothing in here runs before the first address of a server.

#[cfg(feature = "net")]
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
#[cfg(feature = "net")]
use std::sync::{Mutex, MutexGuard, PoisonError};

use fm_config::{Connection, RemoteUrl};
#[cfg(feature = "net")]
use fm_config::{KeptPlace, KeptTransfer, Paths, Protocol, Settings, Transfers};
#[cfg(feature = "net")]
use fm_core::Cause;
use fm_core::{
    ByteSource, Cancel, Challenge, FormatId, Location, MediaKind, PlaceId, Trust, VfsError,
};
use fm_core::{VPath, VfsErrorKind};
#[cfg(feature = "net")]
use fm_net::{Net, SaveError, Secret};
#[cfg(feature = "net")]
use fm_vfs::ListOpts;
use fm_vfs::{LocalStorage, NewShare, Places, RemoteStorage, Share, Storage, is_in_local_archive};

use crate::FileOp;
#[cfg(feature = "net")]
use crate::Transfer;
use crate::ops::Handed;

/// Shows the fingerprint of a server to the user and waits for the answer. Called on a worker
/// thread.
pub type AskTrust = Arc<dyn Fn(&Challenge) -> Trust + Send + Sync>;

/// A password for the server on the command line, where others could read it.
#[cfg(feature = "net")]
const PASSWORD: &str = "FASTMEDIA_PASSWORD";
/// The fingerprint that its host key must have, as `ssh-keygen -l` prints it.
#[cfg(feature = "net")]
const HOST_KEY: &str = "FASTMEDIA_HOST_KEY";

#[cfg(feature = "net")]
pub use fm_net::{Finder, Found as FoundServer};

/// Without a protocol there is nobody to look for.
#[cfg(not(feature = "net"))]
pub struct Finder;

#[cfg(not(feature = "net"))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FoundServer {
    pub name: String,
    pub protocol: fm_config::Protocol,
    pub host: String,
    pub port: u16,
    pub folder: String,
}

/// Whether the SSH configuration of the user has a user name for this host. Reads the disk.
pub fn ssh_user(host: &str) -> bool {
    #[cfg(feature = "sftp")]
    return fm_net::user_of(host).is_some();
    #[cfg(not(feature = "sftp"))]
    {
        let _ = host;
        false
    }
}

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
    /// Held while `transfers.toml` is read and written.
    #[cfg(feature = "net")]
    transfers: Mutex<()>,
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

#[cfg(not(feature = "net"))]
#[allow(clippy::unused_self)]
impl Remotes {
    pub fn resolve(&self, _: &str) -> Result<Location, VfsError> {
        Err(VfsErrorKind::Unsupported.into())
    }

    pub fn storage_of(&self, _: &Location) -> Option<Arc<RemoteStorage>> {
        None
    }

    pub fn keep_transfer(&self, _: &FileOp) -> bool {
        false
    }

    pub fn drop_transfer(&self, _: &FileOp) {}

    pub fn handed(&self) -> Option<Handed> {
        None
    }

    pub fn end(&self) {}

    pub fn may_keep(&self, _: &Location) -> bool {
        true
    }
}

#[cfg(feature = "net")]
impl Remotes {
    fn kept_place(&self, at: &Location) -> Option<KeptPlace> {
        if let Some(path) = at.path.as_local().filter(|_| at.place == PlaceId::LOCAL) {
            return Some(KeptPlace::Path(path.to_owned()));
        }
        let open = self.open();
        let connection = &open.get(&at.place)?.connection;
        Some(KeptPlace::Url(connection.url(at.path.as_bytes())))
    }

    fn kept(&self, op: &FileOp) -> Option<KeptTransfer> {
        let FileOp::Transfer { items, to, how } = op else {
            return None;
        };
        let items = items.iter().map(|item| self.kept_place(item));
        Some(KeptTransfer {
            is_move: *how == Transfer::Move,
            to: self.kept_place(to)?,
            items: items.collect::<Option<_>>()?,
        })
    }

    fn change_transfers<T>(&self, change: impl FnOnce(&mut Transfers) -> (bool, T)) -> Option<T> {
        let _held = self.transfers.lock();
        let paths = Paths::resolve(self.data_dir.get().cloned().flatten());
        let failed = |error: String| tracing::warn!(error, "cannot keep the list of transfers");
        let mut all = Transfers::load(&paths).map_err(failed).ok()?;
        let (is_new, answer) = change(&mut all);
        if is_new {
            let saved = all.save(&paths).map_err(|error| error.to_string());
            saved.map_err(failed).ok()?;
        }
        Some(answer)
    }

    /// Writes down what goes on. True when it was there already, from a run before.
    pub fn keep_transfer(&self, op: &FileOp) -> bool {
        let Some(new) = self.kept(op) else {
            return false;
        };
        let known = self.change_transfers(|all| {
            let is_known = all.list.contains(&new);
            if !is_known {
                all.list.push(new);
            }
            (!is_known, is_known)
        });
        known.unwrap_or(false)
    }

    pub fn drop_transfer(&self, op: &FileOp) {
        if let Some(old) = self.kept(op) {
            self.change_transfers(|all| {
                all.list.retain(|known| *known != old);
                (true, ())
            });
        }
    }

    pub fn storage_of(&self, location: &Location) -> Option<Arc<RemoteStorage>> {
        let open = self.open();
        Some(Arc::clone(&open.get(&location.place)?.storage))
    }

    /// Where the files for other programs are.
    pub fn handed(&self) -> Option<Handed> {
        Some(Handed(self.net().cache_folder().join("handed")))
    }

    /// The program ends. Touches nothing when no place was open.
    pub fn end(&self) {
        if self.net.get().is_some()
            && let Some(handed) = self.handed()
        {
            handed.end();
        }
    }

    /// Whether something about the files of a place may stay on this computer.
    pub fn may_keep(&self, location: &Location) -> bool {
        let open = self.open();
        let place = open.get(&location.place);
        place.is_some_and(|place| place.connection.cache_files)
    }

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

    /// Gives an open place another session with the server. The first request connects.
    fn renew(&self, connection: &Connection) {
        let place = Net::place(connection);
        let mut open = self.open();
        let Some(open) = open.get_mut(&place) else {
            return;
        };
        if connection.read_only {
            open.storage.refuse_changes();
        }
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

    /// Moves a saved connection up or down in the list. Writes to the disk.
    pub fn shift(&self, connection: &Connection, up: bool) -> Result<(), String> {
        self.0.net().shift(connection, up)
    }

    /// Looks for servers in the network until the answer is dropped.
    pub fn find(
        &self,
        listen: bool,
        tell: impl Fn(Vec<FoundServer>) + Send + 'static,
    ) -> std::io::Result<Finder> {
        Finder::start(listen, tell)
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
        let handed = self.0.handed();
        let handed = handed.map_or(0, |handed| handed.size_of(Net::place(connection)));
        self.0.net().kept(connection) + handed
    }

    /// Removes these files. The error is a line for the log.
    pub fn forget_files(&self, connection: &Connection) -> Result<(), String> {
        if let Some(handed) = self.0.handed() {
            let forgotten = handed.forget(Net::place(connection));
            forgotten.map_err(|error| error.to_string())?;
        }
        let forgotten = self.0.net().forget_files(connection);
        forgotten.map_err(|error| error.to_string())
    }

    /// Bytes of the folders of a server that stay on this computer. Reads the disk.
    pub fn kept_offline(&self, connection: &Connection) -> u64 {
        let place = Net::place(connection);
        self.0.net().offline().size_of(place)
    }

    /// These folders. Reads the disk.
    pub fn offline_folders(&self, connection: &Connection) -> Vec<Location> {
        let place = Net::place(connection);
        let folders = self.0.net().offline().folders(place).into_iter();
        let folders = folders.map(|path| Location {
            place,
            path,
            member: None,
        });
        folders.collect()
    }

    /// Removes a folder that [`FileOp::KeepOffline`] has brought. Writes to the disk.
    pub fn drop_offline(&self, folder: &Location) -> Result<(), String> {
        let removed = self.0.net().offline().remove(folder.place, &folder.path);
        removed.map_err(|error| error.to_string())
    }

    /// Removes all of a server.
    pub fn forget_offline(&self, connection: &Connection) -> Result<(), String> {
        let forgotten = self.0.net().offline().forget(Net::place(connection));
        forgotten.map_err(|error| error.to_string())
    }

    /// Whether this folder or one above it stays on this computer. Never blocks.
    pub fn is_offline_folder(&self, folder: &Location) -> bool {
        let storage = self.0.storage_of(folder);
        storage.is_some_and(|storage| storage.is_kept(&folder.path))
    }

    /// Whether a file of a server is on this computer. Never blocks.
    pub fn is_here(&self, file: &Location) -> bool {
        let storage = self.0.storage_of(file);
        storage.is_some_and(|storage| storage.is_here(&file.path))
    }

    /// Forgets the approved host key or certificate, and asks for it again. Writes to the disk.
    pub fn distrust(&self, connection: &Connection) -> Result<(), String> {
        self.0.net().distrust(connection)?;
        let mut connection = connection.clone();
        connection.approve(None);
        self.0.renew(&connection);
        Ok(())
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
    ) -> Result<Vec<String>, VfsError> {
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

    /// The place of an address on a server that is open. Never blocks.
    pub fn at(&self, url: &str) -> Option<Location> {
        let url = RemoteUrl::parse(url).ok()?;
        let id = url.connection.id();
        let open = self.0.open();
        let (place, _) = open.iter().find(|(_, open)| open.connection.id() == id)?;
        Some(Location {
            place: *place,
            path: VPath::remote(url.path),
            member: None,
        })
    }

    /// The size of a file on a server and when it was changed, in seconds since 1970. Waits for
    /// the server.
    pub fn about(&self, file: &Location) -> Option<(Option<u64>, Option<i64>)> {
        let storage = self.0.storage_of(file)?;
        let stat = storage.stat(&file.path, &Cancel::new()).ok()?;
        let changed = stat.mtime_ns.map(|ns| ns.div_euclid(1_000_000_000));
        Some((stat.size, changed))
    }

    /// Links to files on a server for people without an account. The three wait for it.
    pub fn share(&self, at: &Location, new: &NewShare<'_>) -> Result<Share, VfsError> {
        self.writable(at)?.share(new, &Cancel::new())
    }

    pub fn shares(&self, at: &Location) -> Result<Vec<Share>, VfsError> {
        self.writable(at)?.shares(&Cancel::new())
    }

    pub fn unshare(&self, at: &Location, key: &str) -> Result<(), VfsError> {
        self.writable(at)?.unshare(key, &Cancel::new())
    }

    fn writable(&self, at: &Location) -> Result<Arc<RemoteStorage>, VfsError> {
        let storage = self.0.storage_of(at);
        storage.ok_or_else(|| VfsErrorKind::Unsupported.into())
    }

    /// Whether this server can make links. Never blocks.
    pub fn can_share(&self, at: &Location) -> bool {
        let open = self.0.open();
        let protocol = open.get(&at.place).map(|open| open.connection.protocol);
        matches!(protocol, Some(Protocol::Copyparty | Protocol::Copypartys))
    }

    /// Whether the user wants nothing changed in this place. Never blocks.
    pub fn is_read_only(&self, location: &Location) -> bool {
        let storage = self.0.storage_of(location);
        storage.map_or_else(
            || is_in_local_archive(&location.path, false),
            |storage| storage.is_read_only() || storage.is_in_archive(&location.path, false),
        )
    }

    /// The same for what is in a folder, which can be an archive that opens as one.
    pub fn is_folder_read_only(&self, folder: &Location) -> bool {
        let storage = self.0.storage_of(folder);
        storage.map_or_else(
            || is_in_local_archive(&folder.path, true),
            |storage| storage.is_read_only() || storage.is_in_archive(&folder.path, true),
        )
    }

    /// The transfers that were paused or cut off by the end of the program. They go on when they
    /// are sent as [`crate::Command::File`]. Reads the disk.
    pub fn unfinished(&self) -> Vec<FileOp> {
        let all = self.0.change_transfers(|all| (false, all.list.clone()));
        let place = |place: &KeptPlace| match place {
            KeptPlace::Path(path) => Some(Location {
                place: PlaceId::LOCAL,
                path: VPath::local(path.clone()),
                member: None,
            }),
            KeptPlace::Url(url) => self.0.resolve(url).ok(),
        };
        let all = all.unwrap_or_default().into_iter();
        let ops = all.filter_map(|kept| {
            Some(FileOp::Transfer {
                items: kept.items.iter().map(place).collect::<Option<_>>()?,
                to: place(&kept.to)?,
                how: if kept.is_move {
                    Transfer::Move
                } else {
                    Transfer::Copy
                },
            })
        });
        ops.collect()
    }

    /// Nobody wants to go on with this one. Writes to the disk.
    pub fn forget_transfer(&self, op: &FileOp) {
        self.0.drop_transfer(op);
        let Some(KeptTransfer { to, .. }) = self.0.kept(op) else {
            return;
        };
        let others = self.0.change_transfers(|all| {
            let others = all.list.iter().any(|known| known.to == to);
            (false, others)
        });
        if let (KeptPlace::Path(folder), Some(false)) = (&to, others) {
            crate::ops::remove_parts(folder);
        }
    }

    /// Whether something about the files of this place may stay on this computer. Never blocks.
    pub fn may_keep(&self, location: &Location) -> bool {
        self.0.may_keep(location)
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
        let storage = self.storage(location)?;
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

    /// Also for a file in an archive on this computer, which no other program can open.
    fn storage(&self, location: &Location) -> Result<Arc<dyn Storage>, VfsError> {
        if location.place == PlaceId::LOCAL {
            return Ok(Arc::new(LocalStorage));
        }
        let storage = self.0.storage_of(location);
        Ok(storage.ok_or(VfsErrorKind::Offline)?)
    }

    /// For readers that jump, like a video player. Blocks.
    pub fn read(
        &self,
        location: &Location,
        cancel: &Cancel,
    ) -> Result<Arc<dyn ByteSource>, VfsError> {
        let storage = self.storage(location)?;
        storage.open_ranged(&location.path, None, cancel)
    }
}

/// The folder that opens first in a place.
pub(crate) fn first_folder(connection: &Connection) -> VPath {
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

    pub fn shift(&self, _: &Connection, _: bool) -> Result<(), String> {
        Err("this build knows no servers".into())
    }

    pub fn find(
        &self,
        _: bool,
        _: impl Fn(Vec<FoundServer>) + Send + 'static,
    ) -> std::io::Result<Finder> {
        Err(std::io::ErrorKind::Unsupported.into())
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

    pub fn kept_offline(&self, _: &Connection) -> u64 {
        0
    }

    pub fn offline_folders(&self, _: &Connection) -> Vec<Location> {
        Vec::new()
    }

    pub fn drop_offline(&self, _: &Location) -> Result<(), String> {
        Ok(())
    }

    pub fn forget_offline(&self, _: &Connection) -> Result<(), String> {
        Ok(())
    }

    pub fn is_offline_folder(&self, _: &Location) -> bool {
        false
    }

    pub fn is_here(&self, _: &Location) -> bool {
        false
    }

    pub fn distrust(&self, _: &Connection) -> Result<(), String> {
        Ok(())
    }

    pub fn set_password(&self, _: &Connection, _: String) {}

    pub fn test(
        &self,
        _: &Connection,
        _: Option<String>,
        _: &Cancel,
    ) -> Result<Vec<String>, VfsError> {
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

    pub fn at(&self, _: &str) -> Option<Location> {
        None
    }

    pub fn about(&self, _: &Location) -> Option<(Option<u64>, Option<i64>)> {
        None
    }

    pub fn share(&self, _: &Location, _: &NewShare<'_>) -> Result<Share, VfsError> {
        Err(VfsErrorKind::Unsupported.into())
    }

    pub fn shares(&self, _: &Location) -> Result<Vec<Share>, VfsError> {
        Err(VfsErrorKind::Unsupported.into())
    }

    pub fn unshare(&self, _: &Location, _: &str) -> Result<(), VfsError> {
        Err(VfsErrorKind::Unsupported.into())
    }

    pub fn can_share(&self, _: &Location) -> bool {
        false
    }

    pub fn is_read_only(&self, location: &Location) -> bool {
        is_in_local_archive(&location.path, false)
    }

    pub fn is_folder_read_only(&self, folder: &Location) -> bool {
        is_in_local_archive(&folder.path, true)
    }

    pub fn unfinished(&self) -> Vec<FileOp> {
        Vec::new()
    }

    pub fn forget_transfer(&self, _: &FileOp) {}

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

    pub fn read(
        &self,
        location: &Location,
        cancel: &Cancel,
    ) -> Result<Arc<dyn ByteSource>, VfsError> {
        LocalStorage.open(&location.path, u64::MAX, cancel)
    }
}
