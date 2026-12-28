//! SMB 2 and 3: the shares of Windows, Samba and most network disks. The messages, their signing
//! and their encryption come from the crate `smb2`.
//!
//! The first part of a path is the share, so the root of a server is the list of its shares.

use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use fm_core::{
    Cancel, Cause, EntryFlags, MediaKind, PlaceId, VPath, Version, VfsError, VfsErrorKind, tune,
};
use fm_vfs::{Caps, Entry, Name, Remote, RemoteWrite, Stat, Tuning, Upload};
use smb2::client::Connection;
use smb2::client::stream::{open_file_reader, open_file_writer, open_file_writer_at};
use smb2::{
    ClientConfig, ErrorKind, FileAttributes, FileReader, FileTimes, RenameOptions, SmbClient, Tree,
};

use crate::access::Access;
use crate::runtime::{about, part, run};

/// Of one step of an upload.
const STEP: u64 = 1 << 20;
/// After this many bytes the server has to say that all of them are there. A later try goes on at
/// such a place.
const SURE: u64 = 16 * STEP;
/// Files that are kept open, since a player asks for many pieces of one.
const OPEN: usize = 8;
/// An open file cannot be renamed or deleted by others on some servers.
const UNUSED: Duration = Duration::from_secs(20);
const LOOK: Duration = Duration::from_secs(10);

type Slot = tokio::sync::Mutex<Option<Session>>;

pub(crate) struct Smb {
    place: PlaceId,
    access: Access,
    session: Arc<Slot>,
    files: Arc<Files>,
    /// Asking again with a wrong password can lock an account.
    rejected: AtomicBool,
}

struct Session {
    client: SmbClient,
    /// By the name of the share in small letters.
    shares: HashMap<String, Tree>,
    used: Instant,
    is_guest: bool,
}

/// What a request needs. Requests go side by side over one connection.
struct Link {
    tree: Tree,
    connection: Connection,
    /// Below the share, without a slash at either end.
    path: String,
    is_guest: bool,
}

struct OpenFile {
    path: VPath,
    file: Arc<FileReader>,
    used: Instant,
}

#[derive(Default)]
struct Files(Mutex<Vec<OpenFile>>);

impl Files {
    fn lock(&self) -> MutexGuard<'_, Vec<OpenFile>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn find(&self, path: &VPath, known: &Version) -> Option<Arc<FileReader>> {
        let mut files = self.lock();
        let at = files.iter().position(|open| open.path == *path)?;
        if !is_version(&files[at].file, known) {
            files.remove(at);
            return None;
        }
        files[at].used = Instant::now();
        Some(Arc::clone(&files[at].file))
    }

    fn put(&self, path: &VPath, file: &Arc<FileReader>) {
        let mut files = self.lock();
        files.retain(|open| open.path != *path);
        if files.len() >= OPEN {
            let oldest = files.iter().enumerate().min_by_key(|(_, open)| open.used);
            if let Some((at, _)) = oldest {
                files.remove(at);
            }
        }
        files.push(OpenFile {
            path: path.clone(),
            file: Arc::clone(file),
            used: Instant::now(),
        });
    }

    /// Something is about to change below this path.
    fn close(&self, path: &VPath) {
        let below = |open: &OpenFile| {
            let rest = open.path.as_bytes().strip_prefix(path.as_bytes());
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(b"/"))
        };
        self.lock().retain(|open| !below(open));
    }
}

/// Closes files and the connection when nobody uses them.
async fn end_when_idle(slot: Weak<Slot>, files: Weak<Files>) {
    loop {
        tokio::time::sleep(LOOK).await;
        let (Some(slot), Some(files)) = (slot.upgrade(), files.upgrade()) else {
            return;
        };
        files.lock().retain(|open| open.used.elapsed() < UNUSED);
        let limit = 60 * tune::IDLE.seconds();
        let mut session = slot.lock().await;
        let Some(now) = session.as_ref() else {
            return;
        };
        let is_open = !files.lock().is_empty();
        if !limit.is_zero() && !is_open && now.used.elapsed() >= limit {
            tracing::debug!("a connection was not used for a while and ends");
            *session = None;
            return;
        }
    }
}

fn nanoseconds(time: Option<SystemTime>) -> Option<i64> {
    let since = time?.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    i64::try_from(since.as_nanos()).ok()
}

fn is_version(file: &FileReader, known: &Version) -> bool {
    let info = file.info();
    let time = nanoseconds(info.modified.to_system_time());
    known.size.is_none_or(|size| size == info.size)
        && known.mtime_ns.is_none_or(|known| time == Some(known))
}

/// The share and what is below it. The share is empty for the root.
fn split(path: &VPath) -> Result<(String, String), VfsError> {
    let path = std::str::from_utf8(path.as_bytes()).map_err(|_| VfsErrorKind::NameNotAllowed)?;
    let path = path.trim_matches('/');
    let (share, rest) = path.split_once('/').unwrap_or((path, ""));
    Ok((share.to_owned(), rest.trim_matches('/').to_owned()))
}

fn failed(error: &smb2::Error, is_guest: bool) -> VfsError {
    let kind = match error.kind() {
        ErrorKind::AuthRequired if is_guest => VfsErrorKind::AuthNeeded,
        ErrorKind::AuthRequired | ErrorKind::GuestSessionRefused => VfsErrorKind::AuthFailed,
        ErrorKind::AccessDenied if is_guest => VfsErrorKind::AuthNeeded,
        ErrorKind::AccessDenied => VfsErrorKind::PermissionDenied,
        ErrorKind::SigningRequired if is_guest => VfsErrorKind::AuthNeeded,
        ErrorKind::NotFound => VfsErrorKind::NotFound,
        ErrorKind::AlreadyExists => VfsErrorKind::AlreadyExists,
        ErrorKind::SharingViolation => VfsErrorKind::Busy,
        ErrorKind::IsADirectory => VfsErrorKind::IsAFolder,
        ErrorKind::NotADirectory => VfsErrorKind::NotAFolder,
        ErrorKind::DiskFull => VfsErrorKind::NoSpace,
        ErrorKind::ConnectionLost | ErrorKind::SessionExpired | ErrorKind::Io => {
            VfsErrorKind::ConnectionLost
        }
        ErrorKind::TimedOut => VfsErrorKind::TimedOut,
        ErrorKind::Cancelled => VfsErrorKind::Cancelled,
        ErrorKind::InvalidName => VfsErrorKind::NameNotAllowed,
        ErrorKind::Unsupported => VfsErrorKind::Unsupported,
        ErrorKind::FileChanged => VfsErrorKind::Changed,
        ErrorKind::HostLookupFailed => {
            return Cause::NameNotFound.error(VfsErrorKind::Offline);
        }
        _ => VfsErrorKind::Protocol,
    };
    tracing::debug!(%error, ?kind, "a server for SMB refuses");
    kind.into()
}

/// Of the first contact, where more is known about the reason.
fn unreachable(error: &smb2::Error, is_guest: bool) -> VfsError {
    let cause = match error {
        smb2::Error::Io(error) => match error.kind() {
            io::ErrorKind::ConnectionRefused => Cause::Refused,
            io::ErrorKind::TimedOut => Cause::NoAnswer,
            // Something else listens on this port.
            io::ErrorKind::UnexpectedEof
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::InvalidData => Cause::NotSmb,
            _ => Cause::Unreachable,
        },
        _ => match error.kind() {
            ErrorKind::TimedOut => Cause::NoAnswer,
            // A server that only knows SMB 1 hangs up too.
            ErrorKind::ConnectionLost | ErrorKind::InvalidData | ErrorKind::TooLarge => {
                Cause::NotSmb
            }
            _ => return failed(error, is_guest),
        },
    };
    tracing::debug!(%error, "cannot reach a server for SMB");
    cause.error(VfsErrorKind::Offline)
}

fn stat_of(name: &str, is_folder: bool, size: u64, time: Option<SystemTime>, more: Marks) -> Stat {
    let mut flags = EntryFlags::empty();
    flags.set(
        EntryFlags::HIDDEN,
        name.starts_with('.') || more.attributes.is_hidden(),
    );
    flags.set(EntryFlags::SYMLINK, more.is_link);
    Stat {
        kind: if is_folder {
            MediaKind::Folder
        } else {
            MediaKind::from_name(name)
        },
        size: (!is_folder).then_some(size),
        mtime_ns: nanoseconds(time),
        flags,
    }
}

struct Marks {
    attributes: FileAttributes,
    is_link: bool,
}

const FOLDER: Stat = Stat {
    kind: MediaKind::Folder,
    size: None,
    mtime_ns: None,
    flags: EntryFlags::empty(),
};

impl Smb {
    /// The contents count more, so a server that refuses it does not matter.
    fn set_date(&self, path: &VPath, ns: i64, cancel: &Cancel) {
        let Ok(ns) = u64::try_from(ns) else {
            return;
        };
        let time = SystemTime::UNIX_EPOCH + Duration::from_nanos(ns);
        let set = self.with(path, cancel, limit(), async |link| {
            let times = FileTimes::new().set_modified(time);
            link.tree
                .set_times(&mut link.connection, &link.path, times)
                .await
        });
        if let Err(error) = set {
            tracing::debug!(%error, "the server does not take the date of a file");
        }
    }

    pub fn new(place: PlaceId, access: Access) -> Self {
        Self {
            place,
            access,
            session: Arc::default(),
            files: Arc::default(),
            rejected: AtomicBool::new(false),
        }
    }

    /// Logs in. Nobody knows which of the two ways for guests a server takes.
    async fn connect(&self) -> Result<Session, VfsError> {
        if self.rejected.load(Ordering::Relaxed) {
            return Err(VfsErrorKind::AuthFailed.into());
        }
        let connection = &self.access.connection;
        let secret = self.access.secret();
        let is_guest = connection.user.is_empty();
        if !is_guest && secret.is_none() {
            return Err(VfsErrorKind::AuthNeeded.into());
        }
        let domain = connection.options.get("domain").map_or("", String::as_str);
        // People know it as `WORK\name`.
        let (domain, user) = connection
            .user
            .split_once('\\')
            .unwrap_or((domain, &connection.user));
        let users = if is_guest {
            &["Guest", ""][..]
        } else {
            &[user]
        };
        let host = if connection.host.contains(':') {
            format!("[{}]", connection.host)
        } else {
            connection.host.clone()
        };
        let mut last = VfsErrorKind::AuthNeeded.into();
        for user in users {
            let config = ClientConfig {
                addr: format!("{host}:{}", connection.port),
                timeout: tune::CONNECT_SECONDS.seconds(),
                response_timeout: Some(tune::ANSWER_SECONDS.seconds()),
                username: (*user).to_owned(),
                password: match &secret {
                    Some(secret) if !is_guest => secret.expose().to_owned(),
                    _ => String::new(),
                },
                domain: domain.to_owned(),
                // Logins would follow the server to another one.
                dfs_enabled: false,
                ..ClientConfig::default()
            };
            match SmbClient::connect(config).await {
                Ok(client) => {
                    return Ok(Session {
                        client,
                        shares: HashMap::new(),
                        used: Instant::now(),
                        is_guest,
                    });
                }
                Err(error) => last = unreachable(&error, is_guest),
            }
            if last.kind != VfsErrorKind::AuthNeeded {
                break;
            }
        }
        if last.kind == VfsErrorKind::AuthFailed {
            self.rejected.store(true, Ordering::Relaxed);
        }
        Err(last)
    }

    /// Does something with the session, which is made when there is none.
    async fn in_session<T>(
        &self,
        work: impl AsyncFnOnce(&mut Session) -> Result<T, VfsError>,
    ) -> Result<T, VfsError> {
        let mut slot = self.session.lock().await;
        if slot
            .as_ref()
            .is_some_and(|session| session.client.is_disconnected())
        {
            *slot = None;
            self.files.lock().clear();
        }
        let session = match &mut *slot {
            Some(session) => session,
            slot => {
                let session = slot.insert(self.connect().await?);
                let idle =
                    end_when_idle(Arc::downgrade(&self.session), Arc::downgrade(&self.files));
                tokio::spawn(idle);
                session
            }
        };
        session.used = Instant::now();
        work(session).await
    }

    async fn link(&self, path: &VPath) -> Result<Link, VfsError> {
        let (share, path) = split(path)?;
        if share.is_empty() {
            return Err(VfsErrorKind::Unsupported.into());
        }
        self.in_session(async |session| {
            let is_guest = session.is_guest;
            let key = share.to_lowercase();
            let tree = match session.shares.get(&key) {
                Some(tree) => tree.clone(),
                None => {
                    let tree = session.client.connect_share(&share).await;
                    let tree = tree.map_err(|error| failed(&error, is_guest))?;
                    session.shares.insert(key, tree.clone());
                    tree
                }
            };
            let connection = session.client.connection_for(&tree);
            Ok(Link {
                connection: connection.map_err(|error| failed(&error, is_guest))?,
                tree,
                path,
                is_guest,
            })
        })
        .await
    }

    /// The next request connects again.
    async fn forget(&self) {
        *self.session.lock().await = None;
        self.files.lock().clear();
    }

    fn with<T>(
        &self,
        path: &VPath,
        cancel: &Cancel,
        limit: Duration,
        work: impl AsyncFnOnce(&mut Link) -> Result<T, smb2::Error>,
    ) -> Result<T, VfsError> {
        let done = run(cancel, limit, async {
            let mut link = self.link(path).await?;
            let is_guest = link.is_guest;
            match work(&mut link).await {
                Ok(done) => Ok(done),
                Err(error) => {
                    let is_lost = matches!(
                        error.kind(),
                        ErrorKind::ConnectionLost
                            | ErrorKind::SessionExpired
                            | ErrorKind::Io
                            | ErrorKind::TimedOut
                            | ErrorKind::SignatureInvalid
                    );
                    if is_lost {
                        self.forget().await;
                    }
                    Err(failed(&error, is_guest))
                }
            }
        });
        done.map_err(|error| about(self.place, path, error))
    }

    fn list_shares(&self, cancel: &Cancel) -> Result<Vec<Entry>, VfsError> {
        let root = VPath::remote("/");
        let shares = run(cancel, limit(), async {
            self.in_session(async |session| {
                let is_guest = session.is_guest;
                let shares = session.client.list_shares().await;
                shares.map_err(|error| failed(&error, is_guest))
            })
            .await
        });
        let shares = shares.map_err(|error| about(self.place, &root, error))?;
        let shares = shares
            .into_iter()
            .filter(|share| !share.name.ends_with('$'));
        Ok(shares
            .map(|share| Entry {
                name: Name::Text(share.name),
                stat: FOLDER,
            })
            .collect())
    }

    async fn reader(&self, path: &VPath, link: &Link) -> Result<Arc<FileReader>, smb2::Error> {
        let tree = Arc::new(link.tree.clone());
        let file = open_file_reader(tree, link.connection.clone(), &link.path).await?;
        let file = Arc::new(file);
        self.files.put(path, &file);
        Ok(file)
    }

    fn remove_folder(&self, path: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        for entry in self.list(path, cancel)? {
            let Name::Text(name) = &entry.name else {
                continue;
            };
            let below = [path.as_bytes(), b"/", name.as_bytes()].concat();
            let below = VPath::remote(below);
            let is_link = entry.stat.flags.contains(EntryFlags::SYMLINK);
            if is_link {
                self.with(&below, cancel, limit(), async |link| {
                    link.tree
                        .delete_link(&mut link.connection, &link.path)
                        .await
                })?;
            } else if entry.stat.kind == MediaKind::Folder {
                self.remove_folder(&below, cancel)?;
            } else {
                self.unlink(&below, cancel)?;
            }
        }
        self.with(path, cancel, limit(), async |link| {
            link.tree
                .delete_directory(&mut link.connection, &link.path)
                .await
        })
    }

    fn unlink(&self, path: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        self.files.close(path);
        self.with(path, cancel, limit(), async |link| {
            link.tree
                .delete_file(&mut link.connection, &link.path)
                .await
        })
    }

    /// A share itself is neither renamed nor deleted from here.
    fn below_share(&self, path: &VPath) -> Result<(), VfsError> {
        match split(path)? {
            (_, below) if below.is_empty() => {
                let error = VfsErrorKind::PermissionDenied.into();
                Err(about(self.place, path, error))
            }
            _ => Ok(()),
        }
    }

    fn move_to(
        &self,
        from: &VPath,
        to: &VPath,
        replace: bool,
        cancel: &Cancel,
    ) -> Result<(), VfsError> {
        self.below_share(from)?;
        self.below_share(to)?;
        self.files.close(from);
        self.files.close(to);
        let ((one, _), (other, to_path)) = (split(from)?, split(to)?);
        if !one.eq_ignore_ascii_case(&other) {
            return Err(about(self.place, to, VfsErrorKind::Unsupported.into()));
        }
        self.with(from, cancel, limit(), async |link| {
            let mut options = RenameOptions::new();
            options.replace_if_exists = replace;
            let connection = &mut link.connection;
            link.tree
                .rename_with(connection, &link.path, &to_path, options)
                .await
        })
    }

    /// Bytes of an earlier try that are surely there.
    fn there(&self, part: &VPath, size: u64, cancel: &Cancel) -> Result<u64, VfsError> {
        match self.stat(part, cancel) {
            Ok(stat) => {
                let there = stat.size.filter(|there| *there <= size).unwrap_or(0);
                Ok((there / SURE).saturating_sub(1) * SURE)
            }
            Err(error) if error.kind == VfsErrorKind::NotFound => Ok(0),
            Err(error) => Err(error),
        }
    }
}

/// For one whole request.
fn limit() -> Duration {
    3 * tune::ANSWER_SECONDS.seconds()
}

impl Remote for Smb {
    fn place(&self) -> PlaceId {
        self.place
    }

    fn caps(&self) -> Caps {
        Caps {
            stats_in_list: true,
            ignores_case: true,
            range_read: true,
            server_thumbs: false,
            stable_mtime: true,
        }
    }

    fn tuning(&self) -> Tuning {
        Tuning {
            reopen_cost: 256 << 10,
            max_range: 4 << 20,
        }
    }

    fn list(&self, folder: &VPath, cancel: &Cancel) -> Result<Vec<Entry>, VfsError> {
        if split(folder)?.0.is_empty() {
            return self.list_shares(cancel);
        }
        let entries = self.with(folder, cancel, 6 * limit(), async |link| {
            link.tree
                .list_directory(&mut link.connection, &link.path)
                .await
        })?;
        let entries = entries.into_iter();
        let entries = entries.filter(|entry| !matches!(&*entry.name, "" | "." | ".."));
        Ok(entries
            .filter(|entry| !entry.name.contains(['/', '\0']))
            .map(|entry| Entry {
                stat: stat_of(
                    &entry.name,
                    entry.is_directory,
                    entry.size,
                    entry.modified.to_system_time(),
                    Marks {
                        attributes: entry.attributes,
                        is_link: entry.is_link(),
                    },
                ),
                name: Name::Text(entry.name),
            })
            .collect())
    }

    fn stat(&self, path: &VPath, cancel: &Cancel) -> Result<Stat, VfsError> {
        let (share, below) = split(path)?;
        if share.is_empty() {
            return run(cancel, limit(), self.in_session(async |_| Ok(FOLDER)))
                .map_err(|error| about(self.place, path, error));
        }
        if below.is_empty() {
            // The share itself has to be there.
            return self.with(path, cancel, limit(), async |_| Ok(FOLDER));
        }
        let info = self.with(path, cancel, limit(), async |link| {
            link.tree.stat(&mut link.connection, &link.path).await
        })?;
        let name = below.rsplit('/').next().unwrap_or_default();
        Ok(stat_of(
            name,
            info.is_directory,
            info.size,
            info.modified.to_system_time(),
            Marks {
                attributes: info.attributes,
                is_link: info.is_link(),
            },
        ))
    }

    fn read(
        &self,
        path: &VPath,
        known: &Version,
        offset: u64,
        len: u32,
        cancel: &Cancel,
    ) -> Result<Bytes, VfsError> {
        let bytes = self.with(path, cancel, limit(), async |link| {
            let file = match self.files.find(path, known) {
                Some(file) => file,
                None => self.reader(path, link).await?,
            };
            if !is_version(&file, known) {
                return Ok(None);
            }
            file.read_at(offset, u64::from(len)).await.map(Some)
        })?;
        match bytes {
            Some(bytes) if bytes.len() == len as usize => Ok(bytes.into()),
            _ => {
                self.files.close(path);
                Err(about(self.place, path, VfsErrorKind::Changed.into()))
            }
        }
    }

    fn writer(&self) -> Option<&dyn RemoteWrite> {
        Some(self)
    }
}

impl RemoteWrite for Smb {
    fn make_folder(&self, path: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        self.below_share(path)?;
        self.with(path, cancel, limit(), async |link| {
            link.tree
                .create_directory(&mut link.connection, &link.path)
                .await
        })
    }

    fn rename(&self, from: &VPath, to: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        self.move_to(from, to, false, cancel)
    }

    fn remove(&self, path: &VPath, _: bool, cancel: &Cancel) -> Result<(), VfsError> {
        self.below_share(path)?;
        let stat = self.stat(path, cancel)?;
        self.files.close(path);
        if stat.kind == MediaKind::Folder {
            self.remove_folder(path, cancel)
        } else {
            self.unlink(path, cancel)
        }
    }

    fn copy(&self, from: &VPath, to: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        let ((one, _), (other, to_path)) = (split(from)?, split(to)?);
        if !one.eq_ignore_ascii_case(&other) {
            return Err(VfsErrorKind::Unsupported.into());
        }
        match self.stat(to, cancel) {
            Ok(_) => return Err(about(self.place, to, VfsErrorKind::AlreadyExists.into())),
            Err(error) if error.kind == VfsErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        // The server copies the file itself, which can take as long as its disk needs.
        self.with(from, cancel, 60 * limit(), async |link| {
            let connection = &mut link.connection;
            let copied = link
                .tree
                .server_side_copy_file(connection, &link.path, &to_path);
            copied.await.map(drop)
        })?;
        if let Some(ns) = self.stat(from, cancel)?.mtime_ns {
            self.set_date(to, ns, cancel);
        }
        Ok(())
    }

    fn upload(
        &self,
        upload: &Upload<'_>,
        cancel: &Cancel,
        sent: &mut dyn FnMut(u64),
    ) -> Result<VPath, VfsError> {
        self.below_share(upload.to)?;
        let part = part(self.place, upload);
        let mut offset = self.there(&part, upload.size, cancel)?;
        sent(offset);
        let mut file = self.with(&part, cancel, limit(), async |link| {
            let tree = Arc::new(link.tree.clone());
            let connection = link.connection.clone();
            if offset == 0 {
                open_file_writer(tree, connection, &link.path).await
            } else {
                open_file_writer_at(tree, connection, &link.path, offset).await
            }
        })?;
        let wrong = |error: &smb2::Error| about(self.place, upload.to, failed(error, false));
        let mut bytes = vec![0; STEP.min(upload.size) as usize];
        while offset < upload.size {
            let len = STEP.min(upload.size - offset) as usize;
            upload.read(offset, &mut bytes[..len], cancel)?;
            offset += len as u64;
            run(cancel, limit(), async {
                let written = file.write_chunk(&bytes[..len]).await;
                written.map_err(|error| wrong(&error))?;
                if offset.is_multiple_of(SURE) {
                    let sure = file.flush_checkpoint().await;
                    sure.map_err(|error| wrong(&error))?;
                }
                Ok(())
            })?;
            sent(offset);
        }
        run(cancel, 3 * limit(), async {
            file.finish().await.map(drop).map_err(|error| wrong(&error))
        })?;
        if let Some(ns) = upload.mtime_ns {
            // Only now, because writing changes the date.
            self.set_date(&part, ns, cancel);
        }
        if self.stat(&part, cancel)?.size != Some(upload.size) {
            // An earlier try has left more than there is now.
            self.unlink(&part, cancel)?;
            return Err(about(
                self.place,
                upload.to,
                VfsErrorKind::ConnectionLost.into(),
            ));
        }
        self.move_to(&part, upload.to, upload.replace, cancel)?;
        Ok(upload.to.clone())
    }

    fn abandon(&self, upload: &Upload<'_>) {
        let part = part(self.place, upload);
        if let Err(error) = self.unlink(&part, &Cancel::new()) {
            tracing::debug!(%error, "a part of an upload stays on the server");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_part_of_a_path_is_the_share() {
        let parts = |path: &str| split(&VPath::remote(path)).unwrap();
        assert_eq!(parts("/"), (String::new(), String::new()));
        assert_eq!(parts("/media"), ("media".into(), String::new()));
        assert_eq!(
            parts("/media/a b/c.jpg"),
            ("media".into(), "a b/c.jpg".into())
        );
    }
}
