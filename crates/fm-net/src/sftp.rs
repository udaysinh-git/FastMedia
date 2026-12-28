//! SFTP on `russh` and `russh-sftp`. One SSH connection for each place, opened by the first
//! request and opened again when it is lost.

mod write;

use fm_core::tune;
use std::borrow::Cow;
use std::env;
use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use fm_core::{
    Cancel, Cause, Challenge, EntryFlags, MediaKind, PlaceId, VPath, Version, VfsError,
    VfsErrorKind,
};
use fm_vfs::{Caps, Entry, Name, Remote, RemoteWrite, Stat, Tuning};
use russh::client::{self, AuthResult, KeyboardInteractiveAuthResponse};
use russh::keys::{
    Algorithm, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate,
    known_hosts, load_secret_key,
};
use russh_sftp::client::RawSftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{FileAttributes, OpenFlags, SftpHandle, StatusCode};
use tokio::net::TcpStream;
use tokio::runtime::Handle;
use tokio::task::JoinSet;
use tokio::time::timeout;

use crate::access::{Access, Secret};
use crate::runtime::{about, run};

/// For one whole request, with a login before it when there is no connection.
fn limit() -> Duration {
    6 * tune::ANSWER_SECONDS.seconds()
}

const ALIVE: Duration = Duration::from_secs(30);
/// Every server answers a read of this size in one piece.
const PIECE: u32 = 32 << 10;
/// Reads on their way at the same time.
const READS: usize = 64;
/// Requests for the next names of a folder. A server gives about 100 with each answer.
const PAGES: usize = 16;
/// Links that are followed at the same time.
const LINKS: usize = 32;
/// Rounds of questions that a server may ask during a login.
const QUESTIONS: usize = 5;

pub(crate) struct Sftp {
    place: PlaceId,
    access: Access,
    session: tokio::sync::Mutex<Option<Arc<Session>>>,
    /// A refused login or host key. Only the user can change that, by opening the place again.
    refused: Mutex<Option<VfsErrorKind>>,
}

struct Session {
    ssh: client::Handle<Client>,
    raw: Arc<RawSftpSession>,
}

/// Checks the host key and refuses what the user has not approved. The question comes after the
/// connection has failed, since a server does not wait for a person.
struct Client {
    host: String,
    port: u16,
    approved: Option<String>,
    challenge: Arc<Mutex<Option<VfsErrorKind>>>,
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        shown: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let key = shown.public_key();
        let problem = self.check(&key);
        let good = problem.is_none();
        *self
            .challenge
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = problem;
        Ok(good)
    }
}

impl Client {
    fn check(&self, key: &PublicKey) -> Option<VfsErrorKind> {
        let fingerprint = fingerprint(key);
        let previous = if let Some(approved) = &self.approved {
            if *approved == fingerprint {
                return None;
            }
            Some(approved.clone())
        } else {
            let known = known_keys(&self.host, self.port);
            if known.iter().any(|known| known.key_data() == key.key_data()) {
                return None;
            }
            let same_kind = |known: &&PublicKey| known.algorithm() == key.algorithm();
            known.iter().find(same_kind).map(self::fingerprint)
        };
        let changed = previous.is_some();
        let challenge = Box::new(Challenge {
            host: self.host.clone(),
            port: self.port,
            algorithm: key.algorithm().to_string(),
            fingerprint,
            previous,
            certificate: None,
        });
        Some(if changed {
            VfsErrorKind::TrustChanged(challenge)
        } else {
            VfsErrorKind::TrustNeeded(challenge)
        })
    }
}

fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

/// What the `known_hosts` file of the user says about a server.
fn known_keys(host: &str, port: u16) -> Vec<PublicKey> {
    if !tune::KNOWN_HOSTS.is_on() {
        return Vec::new();
    }
    match known_hosts::known_host_keys(host, port) {
        Ok(keys) => keys.into_iter().map(|(_, key)| key).collect(),
        Err(error) => {
            tracing::debug!(%error, "cannot read known_hosts");
            Vec::new()
        }
    }
}

/// An open file or folder. The server allows only some of them, so it is closed in any case, also
/// when a request is cancelled.
struct Open {
    raw: Arc<RawSftpSession>,
    handle: SftpHandle,
}

impl Drop for Open {
    fn drop(&mut self) {
        if let Ok(runtime) = Handle::try_current() {
            let (raw, handle) = (Arc::clone(&self.raw), self.handle.clone());
            runtime.spawn(async move {
                let _ = raw.close(handle).await;
            });
        }
    }
}

/// A connection to the port, or why there is none.
async fn reach(host: &str, port: u16) -> Result<TcpStream, VfsError> {
    let offline = |cause: Cause, error: Option<io::Error>| {
        tracing::debug!(?error, "cannot reach a server");
        cause.error(VfsErrorKind::Offline)
    };
    let connect = async {
        let found = tokio::net::lookup_host((host, port)).await;
        let found = found.map_err(|error| offline(Cause::NameNotFound, Some(error)))?;
        let found: Vec<SocketAddr> = found.collect();
        TcpStream::connect(&found[..]).await.map_err(|error| {
            let cause = match error.kind() {
                io::ErrorKind::ConnectionRefused => Cause::Refused,
                io::ErrorKind::TimedOut => Cause::NoAnswer,
                _ => Cause::Unreachable,
            };
            offline(cause, Some(error))
        })
    };
    let late = |_| offline(Cause::NoAnswer, None);
    timeout(tune::CONNECT_SECONDS.seconds(), connect)
        .await
        .map_err(late)?
}

fn ssh_error(error: russh::Error) -> VfsError {
    VfsError {
        source: Some(error.into()),
        ..VfsErrorKind::ConnectionLost.into()
    }
}

fn sftp_error(error: SftpError) -> VfsError {
    let kind = match &error {
        SftpError::Status(status) => match status.status_code {
            StatusCode::NoSuchFile => VfsErrorKind::NotFound,
            StatusCode::PermissionDenied => VfsErrorKind::PermissionDenied,
            StatusCode::OpUnsupported => VfsErrorKind::Unsupported,
            StatusCode::NoConnection | StatusCode::ConnectionLost => VfsErrorKind::ConnectionLost,
            StatusCode::BadMessage => VfsErrorKind::Protocol,
            _ => VfsErrorKind::Other,
        },
        SftpError::Timeout => VfsErrorKind::TimedOut,
        SftpError::UnexpectedPacket => VfsErrorKind::Protocol,
        SftpError::Limited(_) => VfsErrorKind::Busy,
        _ => VfsErrorKind::ConnectionLost,
    };
    VfsError {
        source: Some(error.into()),
        ..kind.into()
    }
}

/// `/~` at the start stands for the home folder, as in the addresses of other programs.
fn on_server(path: &VPath) -> Vec<u8> {
    match path.as_bytes() {
        b"/~" => b".".to_vec(),
        path => path.strip_prefix(b"/~/").unwrap_or(path).to_vec(),
    }
}

fn describe(name: &[u8], about: &FileAttributes) -> Stat {
    let mut flags = EntryFlags::empty();
    flags.set(EntryFlags::HIDDEN, name.starts_with(b"."));
    let kind = if about.is_dir() {
        MediaKind::Folder
    } else if about.is_regular() || about.permissions.is_none() {
        MediaKind::from_name(&String::from_utf8_lossy(name))
    } else {
        MediaKind::Other
    };
    Stat {
        kind,
        size: about.size.filter(|_| kind != MediaKind::Folder),
        mtime_ns: about.mtime.map(|mtime| i64::from(mtime) * 1_000_000_000),
        flags,
    }
}

impl Sftp {
    pub fn new(place: PlaceId, access: Access) -> Self {
        Self {
            place,
            access,
            session: tokio::sync::Mutex::new(None),
            refused: Mutex::new(None),
        }
    }

    /// Runs `work` with a connection. One that is lost is replaced by the next request.
    fn with<T>(
        &self,
        path: &VPath,
        cancel: &Cancel,
        work: impl AsyncFnOnce(Arc<RawSftpSession>) -> Result<T, VfsError>,
    ) -> Result<T, VfsError> {
        let result = run(cancel, limit(), async {
            let session = self.session().await?;
            let result = work(Arc::clone(&session.raw)).await;
            if let Err(error) = &result
                && matches!(
                    error.kind,
                    VfsErrorKind::ConnectionLost | VfsErrorKind::TimedOut
                )
            {
                let mut place = self.session.lock().await;
                // Another request may have replaced it already.
                if place.as_ref().is_some_and(|now| Arc::ptr_eq(now, &session)) {
                    *place = None;
                }
            }
            result
        });
        result.map_err(|error| about(self.place, path, error))
    }

    async fn session(&self) -> Result<Arc<Session>, VfsError> {
        let mut place = self.session.lock().await;
        if let Some(session) = place.as_ref().filter(|session| !session.ssh.is_closed()) {
            return Ok(Arc::clone(session));
        }
        *place = None;
        let refused = self.refused.lock();
        if let Some(kind) = refused.unwrap_or_else(PoisonError::into_inner).clone() {
            return Err(kind.into());
        }
        let result = match self.connect().await {
            Err(VfsError {
                kind: VfsErrorKind::TrustNeeded(challenge) | VfsErrorKind::TrustChanged(challenge),
                ..
            }) if self.approves(&challenge).await => self.connect().await,
            result => result,
        };
        match result {
            Ok(session) => {
                let session = Arc::new(session);
                *place = Some(Arc::clone(&session));
                Ok(session)
            }
            Err(error) => {
                if error.kind.retry() == fm_core::Retry::AfterUser {
                    let refused = self.refused.lock();
                    *refused.unwrap_or_else(PoisonError::into_inner) = Some(error.kind.clone());
                }
                Err(error)
            }
        }
    }

    async fn approves(&self, challenge: &Challenge) -> bool {
        // Blocks this worker, and the other one goes on. The caller has a thread of its own.
        tokio::task::block_in_place(|| self.access.approve(challenge))
    }

    async fn connect(&self) -> Result<Session, VfsError> {
        let connection = &self.access.connection;
        let (host, port) = (connection.host.clone(), connection.port);
        let approved = self.access.fingerprint();
        let mut config = client::Config::default();
        // Asks for the kind of key that the user knows already.
        if approved.is_none() {
            let known = known_keys(&host, port);
            let mut order: Vec<Algorithm> = config.preferred.key.to_vec();
            let is_known = |a: &Algorithm| {
                let mut known = known.iter().map(PublicKey::algorithm);
                known.any(|k| k == *a || k.is_rsa() && matches!(a, Algorithm::Rsa { .. }))
            };
            order.sort_by_key(|algorithm| !is_known(algorithm));
            config.preferred.key = Cow::Owned(order);
        }
        config.nodelay = true;
        config.keepalive_interval = Some(ALIVE);
        let challenge = Arc::new(Mutex::new(None));
        let client = Client {
            host: host.clone(),
            port,
            approved,
            challenge: Arc::clone(&challenge),
        };
        let stream = reach(&host, port).await?;
        let _ = stream.set_nodelay(true);
        let ssh = client::connect_stream(Arc::new(config), stream, client);
        let ssh = timeout(tune::ANSWER_SECONDS.seconds(), ssh)
            .await
            .map_err(|_| VfsErrorKind::TimedOut)?;
        let problem = challenge
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(problem) = problem {
            return Err(problem.into());
        }
        // The other side has not even shown a key.
        let mut ssh = ssh.map_err(|error| {
            tracing::debug!(%error, "no SSH handshake");
            Cause::NotSsh.error(VfsErrorKind::Protocol)
        })?;
        self.login(&mut ssh).await?;
        let channel = ssh.channel_open_session().await.map_err(ssh_error)?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(ssh_error)?;
        let raw = RawSftpSession::new(channel.into_stream());
        raw.init().await.map_err(sftp_error)?;
        Ok(Session {
            ssh,
            raw: Arc::new(raw),
        })
    }

    /// Keys first, then the password.
    async fn login(&self, ssh: &mut client::Handle<Client>) -> Result<(), VfsError> {
        let connection = &self.access.connection;
        if connection
            .key_file
            .as_ref()
            .is_some_and(|key| !key.is_file())
        {
            return Err(Cause::KeyFile.error(VfsErrorKind::NotFound));
        }
        let user = if connection.user.is_empty() {
            ["USER", "USERNAME", "LOGNAME"]
                .iter()
                .find_map(|name| env::var(name).ok())
                .unwrap_or_default()
        } else {
            connection.user.clone()
        };
        let secret = tokio::task::block_in_place(|| self.access.secret());
        let late = |_| VfsError::from(VfsErrorKind::TimedOut);
        for key in self.keys(secret.as_ref()) {
            let hash = if key.algorithm().is_rsa() {
                ssh.best_supported_rsa_hash()
                    .await
                    .map_err(ssh_error)?
                    .flatten()
            } else {
                None
            };
            let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
            let answer = timeout(
                tune::ANSWER_SECONDS.seconds(),
                ssh.authenticate_publickey(user.clone(), key),
            );
            if let AuthResult::Success = answer.await.map_err(late)?.map_err(ssh_error)? {
                return Ok(());
            }
        }
        let Some(secret) = secret else {
            return Err(VfsErrorKind::AuthNeeded.into());
        };
        let password = secret.expose();
        let answer = timeout(
            tune::ANSWER_SECONDS.seconds(),
            ssh.authenticate_password(user.clone(), password),
        );
        if let AuthResult::Success = answer.await.map_err(late)?.map_err(ssh_error)? {
            return Ok(());
        }
        // Some servers take a password only as the answer to a question.
        let answer = ssh.authenticate_keyboard_interactive_start(user, None);
        let mut answer = timeout(tune::ANSWER_SECONDS.seconds(), answer)
            .await
            .map_err(late)?
            .map_err(|_| VfsErrorKind::AuthFailed)?;
        for _ in 0..QUESTIONS {
            let KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } = answer else {
                break;
            };
            let hidden = |prompt: &client::Prompt| {
                let answer = if prompt.echo { "" } else { password };
                answer.to_owned()
            };
            let answers = prompts.iter().map(hidden).collect();
            let next = ssh.authenticate_keyboard_interactive_respond(answers);
            answer = timeout(tune::ANSWER_SECONDS.seconds(), next)
                .await
                .map_err(late)?
                .map_err(|_| VfsErrorKind::AuthFailed)?;
        }
        match answer {
            KeyboardInteractiveAuthResponse::Success => Ok(()),
            _ => Err(VfsErrorKind::AuthFailed.into()),
        }
    }

    /// The key file of the connection, or the usual ones that open without a passphrase.
    fn keys(&self, secret: Option<&Secret>) -> Vec<PrivateKey> {
        let load = |file: PathBuf, passphrase: Option<&str>| {
            let key = load_secret_key(&file, passphrase);
            key.inspect_err(|error| tracing::warn!(%error, "cannot use {}", file.display()))
                .ok()
        };
        if let Some(file) = &self.access.connection.key_file {
            // A key without a passphrase does not care about one.
            let key = load(file.clone(), secret.map(Secret::expose));
            return key.into_iter().collect();
        }
        let Some(folder) = env::home_dir().map(|home| home.join(".ssh")) else {
            return Vec::new();
        };
        ["id_ed25519", "id_ecdsa", "id_rsa"]
            .iter()
            .map(|name| folder.join(name))
            .filter(|file| file.is_file())
            .filter_map(|file| load(file, None))
            .collect()
    }
}

/// The entries of a folder, with what its links lead to.
async fn entries(
    raw: Arc<RawSftpSession>,
    folder: Vec<u8>,
    most_pages: usize,
) -> Result<Vec<Entry>, VfsError> {
    let handle = raw.opendir(folder.clone()).await.map_err(sftp_error)?;
    let open = Open {
        raw: Arc::clone(&raw),
        handle: handle.handle,
    };
    let mut entries = Vec::new();
    let mut links = Vec::new();
    let mut pages = JoinSet::new();
    let mut is_done = false;
    let ask = |pages: &mut JoinSet<_>| {
        let (raw, handle) = (Arc::clone(&raw), open.handle.clone());
        pages.spawn(async move { raw.readdir(handle).await });
    };
    ask(&mut pages);
    while let Some(page) = pages.join_next().await {
        let files = match page.map_err(lost_task)? {
            Ok(page) => page.files,
            Err(SftpError::Status(status)) if status.status_code == StatusCode::Eof => {
                is_done = true;
                continue;
            }
            // Servers that end a folder in their own way may do so only for the requests that
            // come after the last name.
            Err(_) if is_done => continue,
            Err(error) => return Err(sftp_error(error)),
        };
        // Most folders end with the second answer. A long one is asked for in larger and larger
        // steps.
        while !is_done && pages.len() < most_pages.min(entries.len() / 25 + 2) {
            ask(&mut pages);
        }
        for file in files {
            let name = file.filename.as_bytes();
            if matches!(name, b"" | b"." | b"..") || name.contains(&b'/') {
                continue;
            }
            if file.attrs.is_symlink() {
                links.push((entries.len(), name.to_vec()));
            }
            entries.push(Entry {
                name: Name::from(name),
                stat: describe(name, &file.attrs),
            });
        }
    }
    drop(open);
    let mut links = links.into_iter();
    let mut asked = JoinSet::new();
    loop {
        while asked.len() < LINKS
            && let Some((index, name)) = links.next()
        {
            let raw = Arc::clone(&raw);
            let mut path = folder.clone();
            if !path.ends_with(b"/") {
                path.push(b'/');
            }
            path.extend_from_slice(&name);
            asked.spawn(async move { (index, name, raw.stat(path).await) });
        }
        let Some(answer) = asked.join_next().await else {
            break;
        };
        let (index, name, target) = answer.map_err(lost_task)?;
        let entry: &mut Entry = &mut entries[index];
        // A link that leads nowhere has neither size nor date.
        let nowhere = Stat {
            size: None,
            mtime_ns: None,
            ..entry.stat
        };
        entry.stat = target.map_or(nowhere, |target| describe(&name, &target.attrs));
        entry.stat.flags |= EntryFlags::SYMLINK;
    }
    Ok(entries)
}

fn lost_task(error: tokio::task::JoinError) -> VfsError {
    VfsError {
        source: Some(error.into()),
        ..VfsErrorKind::Other.into()
    }
}

/// One piece of a file. A short answer is asked for the rest.
async fn piece(
    raw: Arc<RawSftpSession>,
    handle: SftpHandle,
    offset: u64,
    len: u32,
) -> Result<Vec<u8>, VfsError> {
    let mut bytes = Vec::with_capacity(len as usize);
    while bytes.len() < len as usize {
        let at = offset + bytes.len() as u64;
        let left = len - bytes.len() as u32;
        match raw.read(handle.clone(), at, left).await {
            Ok(answer) if answer.data.is_empty() => break,
            Ok(answer) => bytes.extend_from_slice(&answer.data),
            Err(SftpError::Status(status)) if status.status_code == StatusCode::Eof => break,
            Err(error) => return Err(sftp_error(error)),
        }
    }
    bytes.truncate(len as usize);
    Ok(bytes)
}

/// Many reads at once, since each waits for the way to the server and back.
async fn range(
    raw: Arc<RawSftpSession>,
    path: Vec<u8>,
    known: &Version,
    offset: u64,
    len: u32,
) -> Result<Bytes, VfsError> {
    let handle = raw.open(path, OpenFlags::READ, FileAttributes::empty());
    let open = Open {
        raw: Arc::clone(&raw),
        handle: handle.await.map_err(sftp_error)?.handle,
    };
    // Asked together with the bytes, which are thrown away when the file is another one.
    let mut about = JoinSet::new();
    let (session, handle) = (Arc::clone(&raw), open.handle.clone());
    about.spawn(async move { session.fstat(handle).await });
    let mut starts = (0..len).step_by(PIECE as usize);
    let mut asked = JoinSet::new();
    let mut whole = BytesMut::zeroed(len as usize);
    loop {
        while asked.len() < READS
            && let Some(start) = starts.next()
        {
            let len = PIECE.min(len - start);
            let read = piece(
                Arc::clone(&raw),
                open.handle.clone(),
                offset + u64::from(start),
                len,
            );
            asked.spawn(async move { (start, len, read.await) });
        }
        let Some(answer) = asked.join_next().await else {
            break;
        };
        if let Some(about) = about.join_next().await {
            let about = about.map_err(lost_task)?.map_err(sftp_error)?;
            let now = describe(b"", &about.attrs);
            if now.kind == MediaKind::Folder {
                return Err(VfsErrorKind::IsAFolder.into());
            }
            if now.size != known.size || now.mtime_ns != known.mtime_ns {
                return Err(VfsErrorKind::Changed.into());
            }
        }
        let (start, len, bytes) = answer.map_err(lost_task)?;
        let bytes = bytes?;
        if bytes.len() != len as usize {
            return Err(VfsErrorKind::Changed.into());
        }
        whole[start as usize..][..bytes.len()].copy_from_slice(&bytes);
    }
    Ok(whole.freeze())
}

impl Remote for Sftp {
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

    fn tuning(&self) -> Tuning {
        Tuning {
            reopen_cost: 4 << 20,
            max_range: 4 << 20,
        }
    }

    fn list(&self, folder: &VPath, cancel: &Cancel) -> Result<Vec<Entry>, VfsError> {
        self.with(folder, cancel, async |raw| {
            match entries(Arc::clone(&raw), on_server(folder), PAGES).await {
                // Perhaps a server that takes one request at a time.
                Err(error)
                    if matches!(error.kind, VfsErrorKind::Other | VfsErrorKind::Protocol) =>
                {
                    tracing::debug!(%error, "a folder is read again in single steps");
                    entries(raw, on_server(folder), 1).await
                }
                result => result,
            }
        })
    }

    fn stat(&self, path: &VPath, cancel: &Cancel) -> Result<Stat, VfsError> {
        self.with(path, cancel, async |raw| {
            let about = raw.stat(on_server(path)).await.map_err(sftp_error)?;
            let name = path.as_bytes().rsplit(|byte| *byte == b'/').next();
            Ok(describe(name.unwrap_or_default(), &about.attrs))
        })
    }

    fn read(
        &self,
        path: &VPath,
        known: &Version,
        offset: u64,
        len: u32,
        cancel: &Cancel,
    ) -> Result<Bytes, VfsError> {
        self.with(path, cancel, async |raw| {
            range(raw, on_server(path), known, offset, len).await
        })
    }

    fn writer(&self) -> Option<&dyn RemoteWrite> {
        Some(self)
    }
}
