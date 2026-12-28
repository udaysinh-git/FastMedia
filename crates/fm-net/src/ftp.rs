//! FTP, and FTPS with TLS for the commands and the data.
//!
//! A connection does one thing at a time, so a place has several. A film goes over one of them from
//! the place where it was asked for to its end, since each new start costs several round trips.

mod line;
mod listing;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::{Bytes, BytesMut};
use fm_config::Protocol;
use fm_core::{
    Cancel, Cause, EntryFlags, MediaKind, PlaceId, VPath, Version, VfsError, VfsErrorKind, tune,
};
use fm_vfs::{Caps, Entry, Name, Remote, RemoteWrite, Stat, Tuning, Upload};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Semaphore, SemaphorePermit};

use self::line::{Line, Open, Tls};
use crate::access::Access;
use crate::runtime::{about, part, run};
use crate::tls::Trusted;
use fm_core::clock;

/// Many servers take only a few connections from one address.
const LINES: usize = 4;
/// A server may have ended a connection that nobody has used for this long.
const DOUBTFUL: Duration = Duration::from_secs(10);
/// A film that was paused for longer starts again.
const PAUSED: Duration = Duration::from_secs(60);
const LOOK: Duration = Duration::from_secs(10);
/// Reading over a gap of this size is faster than a new start.
const GAP: u64 = 1 << 20;
const STEP: usize = 256 << 10;
/// Links of a folder that are followed. Each costs a round trip.
const LINKS: usize = 50;
/// For FTPS without the question for it.
const DIRECT: u16 = 990;

fn limit() -> Duration {
    6 * tune::ANSWER_SECONDS.seconds()
}

pub(crate) struct Ftp {
    place: PlaceId,
    access: Access,
    tls: OnceLock<Option<Tls>>,
    room: Semaphore,
    idle: Arc<Mutex<Vec<Line>>>,
    /// What the server can do, from its first answer.
    skills: OnceLock<Skills>,
    rejected: AtomicBool,
}

#[derive(Clone, Copy, Debug, Default)]
struct Skills {
    /// Listings for programs.
    facts: bool,
    /// Can set the date of a file.
    dates: bool,
    utf8: bool,
}

/// A connection that is in use. Without [`Ftp::give_back`] it ends.
struct Used<'a> {
    line: Line,
    _room: SemaphorePermit<'a>,
}

fn lock(idle: &Mutex<Vec<Line>>) -> MutexGuard<'_, Vec<Line>> {
    idle.lock().unwrap_or_else(PoisonError::into_inner)
}

async fn end_when_idle(idle: Weak<Mutex<Vec<Line>>>) {
    loop {
        tokio::time::sleep(LOOK).await;
        let Some(idle) = idle.upgrade() else {
            return;
        };
        let limit = 60 * tune::IDLE.seconds();
        let mut lines = lock(&idle);
        lines.retain(|line| {
            let unused = line.used.elapsed();
            (limit.is_zero() || unused < limit) && !(line.open.is_some() && unused > PAUSED)
        });
    }
}

impl Ftp {
    pub fn new(place: PlaceId, access: Access) -> Self {
        Self {
            place,
            access,
            tls: OnceLock::new(),
            room: Semaphore::new(LINES),
            idle: Arc::default(),
            skills: OnceLock::new(),
            rejected: AtomicBool::new(false),
        }
    }

    fn tls(&self) -> Option<&Tls> {
        let connection = &self.access.connection;
        let make = || {
            if connection.protocol != Protocol::Ftps {
                return None;
            }
            let approved = self.access.fingerprint();
            let trusted = Trusted::new(&connection.host, connection.port, approved);
            // A session of this version can be used for any number of connections.
            let config = trusted.config_with(&[&rustls::version::TLS12]);
            let config = config.inspect_err(|error| tracing::error!(%error, "cannot set up TLS"));
            Some(Tls {
                trusted,
                config: Arc::new(config.ok()?),
            })
        };
        self.tls.get_or_init(make).as_ref()
    }

    fn skills(&self) -> Skills {
        self.skills.get().copied().unwrap_or_default()
    }

    async fn login(&self) -> Result<Line, VfsError> {
        if self.rejected.load(Ordering::Relaxed) {
            return Err(VfsErrorKind::AuthFailed.into());
        }
        let connection = &self.access.connection;
        let secret = self.access.secret();
        let is_guest = connection.user.is_empty();
        if !is_guest && secret.is_none() {
            return Err(VfsErrorKind::AuthNeeded.into());
        }
        let tls = self.tls().cloned();
        if connection.protocol == Protocol::Ftps && tls.is_none() {
            return Err(VfsErrorKind::Other.into());
        }
        let (host, port) = (&*connection.host, connection.port);
        let line = Line::new(host, port, tls, port == DIRECT);
        let wait = tune::ANSWER_SECONDS.seconds();
        let line = tokio::time::timeout(wait, line).await;
        // A server that waits for TLS or for a question about a web page says nothing.
        let mut line = line.map_err(|_| Cause::NotFtp.error(VfsErrorKind::Protocol))??;
        let (user, password) = if is_guest {
            ("anonymous", "guest@")
        } else {
            let secret = secret.as_ref().map_or("", |secret| secret.expose());
            (&*connection.user, secret)
        };
        let mut reply = line.ask("USER", user.as_bytes()).await?;
        if reply.code == 331 {
            reply = line.ask("PASS", password.as_bytes()).await?;
        }
        if !reply.is_good() {
            let text = reply.text.to_ascii_lowercase();
            let is_open = connection.protocol == Protocol::Ftp;
            if is_open
                && ["tls", "ssl", "encrypt", "secure"]
                    .iter()
                    .any(|w| text.contains(w))
            {
                return Err(Cause::Said(reply.text).error(VfsErrorKind::Protocol));
            }
            let is_full =
                reply.code == 421 || text.contains("too many") || text.contains("maximum");
            return Err(match reply.code {
                _ if is_full => VfsErrorKind::Busy.into(),
                530 | 332 | 430 if is_guest => VfsErrorKind::AuthNeeded.into(),
                530 | 332 | 430 => {
                    self.rejected.store(true, Ordering::Relaxed);
                    VfsErrorKind::AuthFailed.into()
                }
                _ => reply.error(),
            });
        }
        if line.is_secure() {
            line.order("PBSZ", b"0").await?;
            line.order("PROT", b"P").await?;
        }
        if self.skills.get().is_none() {
            let features = line.ask("FEAT", b"").await?;
            let has = |name: &str| {
                let mut lines = features.text.lines();
                lines.any(|line| {
                    let line = line.trim().get(..name.len());
                    line.is_some_and(|line| line.eq_ignore_ascii_case(name))
                })
            };
            let is_first = self.skills.set(Skills {
                facts: has("MLST") || has("MLSD"),
                dates: has("MFMT"),
                utf8: has("UTF8"),
            });
            if is_first.is_ok() {
                tokio::spawn(end_when_idle(Arc::downgrade(&self.idle)));
            }
        }
        if self.skills().utf8 {
            line.ask("OPTS UTF8 ON", b"").await?;
        }
        line.order("TYPE", b"I").await?;
        Ok(line)
    }

    /// A connection of the pool, best the one that `is_best` chooses, or a new one.
    async fn line(&self, is_best: impl Fn(&Line) -> bool) -> Result<Used<'_>, VfsError> {
        loop {
            let room = self.room.acquire().await;
            let room = room.map_err(|_| VfsErrorKind::Other)?;
            let found = {
                let mut idle = lock(&self.idle);
                let free = |line: &Line| line.open.is_none();
                let at = idle
                    .iter()
                    .position(&is_best)
                    .or_else(|| idle.iter().position(free))
                    // Better than to stop a film that goes on.
                    .filter(|_| !idle.is_empty())
                    .or_else(|| (idle.len() >= LINES).then_some(0));
                at.map(|at| idle.remove(at))
            };
            if let Some(mut line) = found {
                if is_best(&line) {
                    return Ok(Used { line, _room: room });
                }
                let is_fresh = line.used.elapsed() < DOUBTFUL;
                let is_there = async {
                    line.close().await?;
                    if !is_fresh {
                        line.order("NOOP", b"").await?;
                    }
                    Ok::<_, VfsError>(())
                };
                match is_there.await {
                    Ok(()) => return Ok(Used { line, _room: room }),
                    Err(error) => tracing::debug!(%error, "a connection has ended"),
                }
            }
            match self.login().await {
                Ok(line) => return Ok(Used { line, _room: room }),
                // The server takes fewer connections than wanted.
                Err(error) if error.kind == VfsErrorKind::Busy => {
                    // The last one of a film that nobody reads makes room.
                    let was_there = lock(&self.idle).pop().is_some();
                    if !was_there && self.room.available_permits() + 1 >= LINES {
                        return Err(error);
                    }
                    if !was_there {
                        room.forget();
                    }
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn give_back(&self, used: Used<'_>) {
        let mut line = used.line;
        line.used = Instant::now();
        lock(&self.idle).push(line);
    }

    /// Runs `work` with a connection, which stays when the server has answered as it should.
    fn with<T>(
        &self,
        path: &VPath,
        cancel: &Cancel,
        limit: Duration,
        is_best: impl Fn(&Line) -> bool,
        work: impl AsyncFn(&mut Line) -> Result<T, VfsError>,
    ) -> Result<T, VfsError> {
        let once = || {
            run(cancel, limit, async {
                let mut used = self.line(&is_best).await?;
                let done = work(&mut used.line).await;
                let is_fine = match &done {
                    Ok(_) => true,
                    Err(error) => !matches!(
                        error.kind,
                        VfsErrorKind::ConnectionLost
                            | VfsErrorKind::TimedOut
                            | VfsErrorKind::Protocol
                            | VfsErrorKind::Offline
                            | VfsErrorKind::Busy
                    ),
                };
                if is_fine {
                    self.give_back(used);
                }
                done
            })
        };
        let result = match self.tls() {
            Some(tls) => tls.trusted.with(&self.access, cancel, once),
            None => once(),
        };
        result.map_err(|error| about(self.place, path, error))
    }

    fn simple<T>(
        &self,
        path: &VPath,
        cancel: &Cancel,
        work: impl AsyncFn(&mut Line) -> Result<T, VfsError>,
    ) -> Result<T, VfsError> {
        self.with(path, cancel, limit(), |line| line.open.is_none(), work)
    }

    async fn look(&self, line: &mut Line, path: &VPath) -> Result<Stat, VfsError> {
        let bytes = path.as_bytes();
        let name = bytes.rsplit(|byte| *byte == b'/').next();
        let name = name.unwrap_or_default();
        let mut stat = FOLDER;
        stat.flags.set(EntryFlags::HIDDEN, name.starts_with(b"."));
        if name.is_empty() {
            return Ok(stat);
        }
        let size = line.ask("SIZE", bytes).await?;
        if size.is_good() {
            let date = line.ask("MDTM", bytes).await?;
            let date = date.is_good().then(|| listing::date(date.text.trim()));
            stat.kind = MediaKind::from_name(&String::from_utf8_lossy(name));
            stat.size = size.text.trim().parse().ok();
            stat.mtime_ns = date
                .flatten()
                .and_then(|date| date.checked_mul(1_000_000_000));
            return Ok(stat);
        }
        if line.ask("CWD", bytes).await?.is_good() {
            return Ok(stat);
        }
        // The reason is about a file, and it can also be that this server has no `SIZE`.
        let error = size.error();
        Err(match error.kind {
            VfsErrorKind::PermissionDenied => error,
            _ => VfsErrorKind::NotFound.into(),
        })
    }

    async fn entries(&self, line: &mut Line, folder: &VPath) -> Result<Vec<Entry>, VfsError> {
        let bytes = folder.as_bytes();
        let moved = line.ask("CWD", bytes).await?;
        if !moved.is_good() {
            let is_file = line.ask("SIZE", bytes).await?.is_good();
            let error = moved.error();
            return Err(match error.kind {
                _ if is_file => VfsErrorKind::NotAFolder.into(),
                VfsErrorKind::PermissionDenied => error,
                _ => VfsErrorKind::NotFound.into(),
            });
        }
        let has_facts = self.skills().facts;
        let text = if has_facts {
            read_all(line, "MLSD").await?
        } else {
            // With the hidden files, where the server knows how.
            match read_all(line, "LIST -a").await {
                Ok(text) if !text.is_empty() => text,
                Err(error) if error.kind == VfsErrorKind::ConnectionLost => return Err(error),
                _ => read_all(line, "LIST").await?,
            }
        };
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.map_or(0, |now| now.as_secs() as i64);
        let mut entries = Vec::new();
        let mut links = 0;
        for row in text[..].split(|byte| *byte == b'\n') {
            let row = row.strip_suffix(b"\r").unwrap_or(row);
            let listed = if has_facts {
                listing::facts(row)
            } else {
                listing::line(row, now)
            };
            let Some(mut listed) = listed else {
                continue;
            };
            if listed.is_link {
                links += 1;
                if links <= LINKS
                    && line
                        .ask("CWD", &below(folder, &listed.name))
                        .await?
                        .is_good()
                {
                    listed.stat = FOLDER;
                }
                listed.stat.flags |= EntryFlags::SYMLINK;
            }
            entries.extend(listing::entry(listed));
        }
        Ok(entries)
    }

    /// Starts a file at `offset`, after a look whether it is the one that is meant.
    async fn start(
        &self,
        line: &mut Line,
        path: &VPath,
        known: &Version,
        offset: u64,
    ) -> Result<(), VfsError> {
        line.close().await?;
        let bytes = path.as_bytes();
        let size = line.ask("SIZE", bytes).await?;
        let size = if size.is_good() {
            size.text.trim().parse().ok()
        } else if matches!(size.code, 500 | 502) {
            known.size
        } else {
            return Err(size.error());
        };
        if known.size.zip(size).is_some_and(|(old, new)| old != new) {
            return Err(VfsErrorKind::Changed.into());
        }
        // A listing for people has no seconds and another time zone.
        if self.skills().facts
            && let Some(old) = known.mtime_ns
        {
            let date = line.ask("MDTM", bytes).await?;
            let date = date.is_good().then(|| listing::date(date.text.trim()));
            let is_other = |date: i64| date != old.div_euclid(1_000_000_000);
            if date.flatten().is_some_and(is_other) {
                return Err(VfsErrorKind::Changed.into());
            }
        }
        let stream = line.transfer("RETR", bytes, offset).await?;
        line.open = Some(Open {
            path: path.clone(),
            at: offset,
            size: size.unwrap_or(u64::MAX),
            stream,
        });
        Ok(())
    }

    fn remove_folder(&self, path: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        for entry in self.list(path, cancel)? {
            let name = match &entry.name {
                Name::Text(name) => name.as_bytes(),
                Name::Bytes(name) => name,
                Name::Native(_) => continue,
            };
            let at = VPath::remote(below(path, name));
            let is_link = entry.stat.flags.contains(EntryFlags::SYMLINK);
            if entry.stat.kind == MediaKind::Folder && !is_link {
                self.remove_folder(&at, cancel)?;
            } else {
                self.order("DELE", &at, cancel)?;
            }
        }
        self.simple(path, cancel, async |line| {
            // Some servers do not remove the folder they are in.
            line.ask("CWD", b"/").await?;
            line.order("RMD", path.as_bytes()).await.map(drop)
        })
    }

    fn order(&self, command: &str, path: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        self.simple(path, cancel, async |line| {
            line.order(command, path.as_bytes()).await.map(drop)
        })
    }

    async fn is_free(&self, line: &mut Line, path: &VPath) -> Result<(), VfsError> {
        match self.look(line, path).await {
            Ok(_) => Err(VfsErrorKind::AlreadyExists.into()),
            Err(error) if error.kind == VfsErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// Sends the file from `offset` on. Ends with the answer of the server to the whole.
    fn send(
        &self,
        upload: &Upload<'_>,
        part: &VPath,
        offset: u64,
        cancel: &Cancel,
        sent: &mut dyn FnMut(u64),
    ) -> Result<(), VfsError> {
        let error = |error| about(self.place, upload.to, error);
        let free = |line: &Line| line.open.is_none();
        let (command, mut at) = (if offset > 0 { "APPE" } else { "STOR" }, offset);
        // The connection is held for the whole file, so it does not go through `with`.
        let begun = run(cancel, limit(), async {
            let mut used = self.line(free).await?;
            let stream = used.line.transfer(command, part.as_bytes(), 0).await?;
            Ok((used, stream))
        });
        let (mut used, mut stream) = begun.map_err(error)?;
        let mut bytes = vec![0; (STEP as u64).min(upload.size - offset) as usize];
        while at < upload.size {
            let len = (STEP as u64).min(upload.size - at) as usize;
            upload.read(at, &mut bytes[..len], cancel)?;
            let written = run(cancel, limit(), async {
                let written = stream.write_all(&bytes[..len]).await;
                written.map_err(|_| VfsErrorKind::ConnectionLost.into())
            });
            if let Err(broken) = written {
                // The server says why on the first connection.
                let wait = tune::CONNECT_SECONDS.seconds();
                let reply = run(cancel, wait, used.line.reply());
                let reply = reply.ok().filter(|reply| !reply.is_good());
                return Err(error(reply.map_or(broken, |reply| reply.error())));
            }
            at += len as u64;
            sent(at);
        }
        run(cancel, 3 * limit(), async {
            let ended = async {
                stream.flush().await?;
                stream.shutdown().await
            };
            ended.await.map_err(|_| VfsErrorKind::ConnectionLost)?;
            drop(stream);
            let reply = used.line.reply().await?;
            if !reply.is_good() {
                return Err(reply.error());
            }
            self.give_back(used);
            Ok(())
        })
        .map_err(error)
    }
}

const FOLDER: Stat = Stat {
    kind: MediaKind::Folder,
    size: None,
    mtime_ns: None,
    flags: EntryFlags::empty(),
};

fn below(folder: &VPath, name: &[u8]) -> Vec<u8> {
    let folder = folder.as_bytes();
    let folder = folder.strip_suffix(b"/").unwrap_or(folder);
    [folder, b"/", name].concat()
}

async fn read_all(line: &mut Line, command: &str) -> Result<BytesMut, VfsError> {
    const LARGEST: usize = 64 << 20;
    let mut stream = line.transfer(command, b"", 0).await?;
    let mut text = BytesMut::new();
    // Some end a secure connection without saying so.
    while let Ok(count) = stream.read_buf(&mut text).await {
        if count == 0 {
            break;
        }
        if text.len() > LARGEST {
            return Err(VfsErrorKind::Protocol.into());
        }
    }
    drop(stream);
    let reply = line.reply().await?;
    if reply.is_good() {
        Ok(text)
    } else {
        Err(reply.error())
    }
}

impl Remote for Ftp {
    fn place(&self) -> PlaceId {
        self.place
    }

    fn caps(&self) -> Caps {
        Caps {
            stats_in_list: true,
            ignores_case: false,
            range_read: true,
            server_thumbs: false,
            stable_mtime: true,
        }
    }

    /// Each start costs four round trips and a connection.
    fn tuning(&self) -> Tuning {
        Tuning {
            reopen_cost: 4 << 20,
            max_range: 16 << 20,
        }
    }

    fn list(&self, folder: &VPath, cancel: &Cancel) -> Result<Vec<Entry>, VfsError> {
        self.simple(folder, cancel, async |line| {
            self.entries(line, folder).await
        })
    }

    fn stat(&self, path: &VPath, cancel: &Cancel) -> Result<Stat, VfsError> {
        self.simple(path, cancel, async |line| self.look(line, path).await)
    }

    fn read(
        &self,
        path: &VPath,
        known: &Version,
        offset: u64,
        len: u32,
        cancel: &Cancel,
    ) -> Result<Bytes, VfsError> {
        let goes_on = |line: &Line| {
            line.open.as_ref().is_some_and(|open| {
                open.path == *path
                    && (open.at..=open.at + GAP).contains(&offset)
                    && known.size.is_none_or(|size| size == open.size)
            })
        };
        self.with(path, cancel, limit(), goes_on, async |line| {
            if !goes_on(line) {
                self.start(line, path, known, offset).await?;
            }
            let Some(open) = &mut line.open else {
                return Err(VfsErrorKind::Other.into());
            };
            let skip = (offset - open.at) as usize;
            let mut bytes = BytesMut::with_capacity(skip + len as usize);
            let all = skip + len as usize;
            while bytes.len() < all {
                let left = (all - bytes.len()) as u64;
                let count = (&mut open.stream).take(left).read_buf(&mut bytes).await;
                let count = count.map_err(|_| VfsErrorKind::ConnectionLost)?;
                if count == 0 {
                    // The file has become shorter.
                    return Err(VfsErrorKind::ConnectionLost.into());
                }
            }
            open.at += all as u64;
            if open.at >= open.size {
                line.close().await?;
            }
            Ok(bytes.split_off(skip).freeze())
        })
    }

    fn writer(&self) -> Option<&dyn RemoteWrite> {
        Some(self)
    }
}

impl RemoteWrite for Ftp {
    fn make_folder(&self, path: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        self.simple(path, cancel, async |line| {
            self.is_free(line, path).await?;
            line.order("MKD", path.as_bytes()).await.map(drop)
        })
    }

    fn rename(&self, from: &VPath, to: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        self.simple(from, cancel, async |line| {
            // Many servers would replace it.
            self.is_free(line, to).await?;
            rename(line, from, to).await
        })
    }

    fn remove(&self, path: &VPath, is_folder: bool, cancel: &Cancel) -> Result<(), VfsError> {
        if !is_folder {
            return self.order("DELE", path, cancel);
        }
        // A link to a folder goes alone.
        let gone = self.simple(path, cancel, async |line| {
            line.ask("CWD", b"/").await?;
            Ok(line.ask("DELE", path.as_bytes()).await?.is_good())
        })?;
        if gone {
            return Ok(());
        }
        self.remove_folder(path, cancel)
    }

    fn upload(
        &self,
        upload: &Upload<'_>,
        cancel: &Cancel,
        sent: &mut dyn FnMut(u64),
    ) -> Result<VPath, VfsError> {
        let part = part(self.place, upload);
        let there = match self.stat(&part, cancel) {
            Ok(stat) => stat.size.filter(|there| *there <= upload.size).unwrap_or(0),
            Err(error) if error.kind == VfsErrorKind::NotFound => 0,
            Err(error) => return Err(error),
        };
        sent(there);
        match self.send(upload, &part, there, cancel, sent) {
            // Not every server lets a file go on.
            Err(error)
                if there > 0
                    && !matches!(
                        error.kind,
                        VfsErrorKind::Cancelled
                            | VfsErrorKind::ConnectionLost
                            | VfsErrorKind::Offline
                            | VfsErrorKind::TimedOut
                            | VfsErrorKind::NoSpace
                    ) =>
            {
                tracing::debug!(%error, "an upload begins again");
                self.order("DELE", &part, cancel)?;
                sent(0);
                self.send(upload, &part, 0, cancel, sent)?;
            }
            done => done?,
        }
        self.simple(upload.to, cancel, async |line| {
            let size = line.ask("SIZE", part.as_bytes()).await?;
            let size = size.is_good().then(|| size.text.trim().parse::<u64>().ok());
            if size.flatten().is_some_and(|size| size != upload.size) {
                line.ask("DELE", part.as_bytes()).await?;
                return Err(VfsErrorKind::ConnectionLost.into());
            }
            if let Some(time) = upload.mtime_ns {
                let [year, month, day, hour, minute, second] =
                    clock::parts(time.div_euclid(1_000_000_000));
                let mut rest =
                    format!("{year:04}{month:02}{day:02}{hour:02}{minute:02}{second:02} ")
                        .into_bytes();
                rest.extend_from_slice(part.as_bytes());
                // vsftpd takes a date with the other command.
                let command = if self.skills().dates { "MFMT" } else { "MDTM" };
                let set = line.ask(command, &rest).await?;
                if !set.is_good() {
                    tracing::debug!(code = set.code, "the server keeps no date of a file");
                }
            }
            if !upload.replace {
                self.is_free(line, upload.to).await?;
                return rename(line, &part, upload.to).await;
            }
            if rename(line, &part, upload.to).await.is_err() {
                line.order("DELE", upload.to.as_bytes()).await?;
                rename(line, &part, upload.to).await?;
            }
            Ok(())
        })?;
        Ok(upload.to.clone())
    }

    fn abandon(&self, upload: &Upload<'_>) {
        let part = part(self.place, upload);
        if let Err(error) = self.order("DELE", &part, &Cancel::new()) {
            tracing::debug!(%error, "a part of an upload stays on the server");
        }
    }
}

async fn rename(line: &mut Line, from: &VPath, to: &VPath) -> Result<(), VfsError> {
    let reply = line.ask("RNFR", from.as_bytes()).await?;
    if reply.code != 350 {
        return Err(reply.error());
    }
    line.order("RNTO", to.as_bytes()).await.map(drop)
}
