//! SFTP on `russh` and `russh-sftp`. One SSH connection for each place, opened by the first
//! request and opened again when it is lost.

mod config;
mod write;

pub use config::user_of;

use fm_core::tune;
use std::borrow::Cow;
use std::env;
use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use bytes::{Bytes, BytesMut};
use fm_config::{Connection, Protocol};
use fm_core::{
    Cancel, Cause, Challenge, EntryFlags, MediaKind, PlaceId, VPath, Version, VfsError,
    VfsErrorKind,
};
use fm_vfs::{Caps, Entry, Name, Remote, RemoteWrite, Stat, Tuning};
use russh::Disconnect;
use russh::client::{self, AuthResult, KeyboardInteractiveAuthResponse};
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::{
    Algorithm, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate,
    known_hosts, load_secret_key,
};
use russh_sftp::client::RawSftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{FileAttributes, OpenFlags, SftpHandle, StatusCode};
use tokio::io::{AsyncRead, AsyncWrite};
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
/// Keys that are tried. Many servers hang up after six failed logins, and the password is one.
const KEYS: usize = 4;
/// Servers on the way to another one.
const JUMPS: usize = 4;
/// Between two looks whether anybody still uses a connection, at most.
const LOOK: Duration = Duration::from_secs(20);

pub(crate) struct Sftp {
    place: PlaceId,
    access: Arc<Access>,
    session: Slot,
    /// A refused login or host key. Only the user can change that, by opening the place again.
    refused: Mutex<Option<VfsErrorKind>>,
    /// The server whose key nobody has approved: this one, or one on the way to it.
    unknown: Mutex<Option<Arc<Access>>>,
    /// Held while the user is asked, so that several requests ask once.
    asks: Mutex<()>,
}

type Slot = Arc<tokio::sync::Mutex<Option<Arc<Session>>>>;

struct Session {
    ssh: client::Handle<Client>,
    raw: Arc<RawSftpSession>,
    /// The connections that this one goes through.
    jumps: Vec<client::Handle<Client>>,
    used: Mutex<Instant>,
}

impl Session {
    fn use_it(&self) {
        *self.used.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
    }

    async fn end(&self) {
        for ssh in [&self.ssh].into_iter().chain(&self.jumps) {
            // The server may be gone already.
            let _ = ssh.disconnect(Disconnect::ByApplication, "", "en").await;
        }
    }
}

/// Ends a connection that nobody has used for a while. The next request opens another one.
async fn end_when_idle(slot: Weak<tokio::sync::Mutex<Option<Arc<Session>>>>) {
    loop {
        let limit = 60 * tune::IDLE.seconds();
        tokio::time::sleep((limit / 4).clamp(Duration::from_secs(1), LOOK)).await;
        let Some(slot) = slot.upgrade() else {
            return;
        };
        let mut place = slot.lock().await;
        let Some(session) = place.as_ref() else {
            return;
        };
        let used = *session.used.lock().unwrap_or_else(PoisonError::into_inner);
        // Whoever works with it holds it too.
        let is_idle = Arc::strong_count(session) == 1 && used.elapsed() >= limit;
        if limit.is_zero() || !is_idle {
            continue;
        }
        if let Some(session) = place.take() {
            tracing::debug!("a connection was not used for a while and ends");
            session.end().await;
        }
        return;
    }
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
            access: Arc::new(access),
            session: Slot::default(),
            refused: Mutex::new(None),
            unknown: Mutex::new(None),
            asks: Mutex::new(()),
        }
    }

    /// A connection. The time in which the user looks at a key does not count.
    fn connected(&self, cancel: &Cancel) -> Result<Arc<Session>, VfsError> {
        // A way over several servers can have a question for each of them.
        let mut left = 2 * JUMPS;
        loop {
            let error = match run(cancel, limit(), self.session()) {
                Err(error) if left > 0 => error,
                result => return result,
            };
            left -= 1;
            let (VfsErrorKind::TrustNeeded(challenge) | VfsErrorKind::TrustChanged(challenge)) =
                &error.kind
            else {
                return Err(error);
            };
            let _one = self.asks.lock();
            if self.refusal().is_some() {
                return Err(error);
            }
            let access = {
                let unknown = self.unknown.lock().unwrap_or_else(PoisonError::into_inner);
                unknown.clone().unwrap_or_else(|| Arc::clone(&self.access))
            };
            // Another request may have asked in the meantime.
            let is_known = access.fingerprint().as_ref() == Some(&challenge.fingerprint);
            if !is_known && !access.approve(challenge) {
                self.refuse(error.kind.clone());
                return Err(error);
            }
        }
    }

    fn refusal(&self) -> Option<VfsErrorKind> {
        let refused = self.refused.lock();
        refused.unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn refuse(&self, kind: VfsErrorKind) {
        let refused = self.refused.lock();
        *refused.unwrap_or_else(PoisonError::into_inner) = Some(kind);
    }

    /// Runs `work` with a connection. One that is lost is replaced by the next request.
    fn with<T>(
        &self,
        path: &VPath,
        cancel: &Cancel,
        work: impl AsyncFnOnce(Arc<RawSftpSession>) -> Result<T, VfsError>,
    ) -> Result<T, VfsError> {
        let session = self.connected(cancel);
        let session = session.map_err(|error| about(self.place, path, error))?;
        let result = run(cancel, limit(), async {
            session.use_it();
            let result = work(Arc::clone(&session.raw)).await;
            session.use_it();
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
        if let Some(kind) = self.refusal() {
            return Err(kind.into());
        }
        match self.connect().await {
            Ok(session) => {
                let session = Arc::new(session);
                *place = Some(Arc::clone(&session));
                tokio::spawn(end_when_idle(Arc::downgrade(&self.session)));
                Ok(session)
            }
            Err(error) => {
                let asks = matches!(
                    error.kind,
                    VfsErrorKind::TrustNeeded(_) | VfsErrorKind::TrustChanged(_)
                );
                if !asks && error.kind.retry() == fm_core::Retry::AfterUser {
                    self.refuse(error.kind.clone());
                }
                Err(error)
            }
        }
    }

    /// The servers on the way, and this one at the end.
    fn way(&self) -> Vec<Hop> {
        let connection = &self.access.connection;
        let about = config::find(&connection.host);
        let jumps = about.jumps.iter().take(JUMPS).map(|text| {
            let (user, host, port) = config::jump(text);
            let mut jump = config::find(&host);
            // The way to a server on the way is not followed.
            jump.user = user.or(jump.user);
            jump.port = port.or(jump.port);
            let name = jump.name.clone().unwrap_or(host);
            let mut connection = Connection::new(Protocol::Sftp, name);
            connection.port = jump.port.unwrap_or(connection.port);
            connection.user = jump.user.clone().unwrap_or_default();
            let access = Access {
                connection,
                secret: None,
                keeper: Arc::clone(&self.access.keeper),
                // It is no place of its own.
                is_trial: true,
            };
            Hop::new(Arc::new(access), jump)
        });
        let mut way: Vec<Hop> = jumps.collect();
        way.push(Hop::new(Arc::clone(&self.access), about));
        way
    }

    async fn connect(&self) -> Result<Session, VfsError> {
        // Reads a few small files.
        let way = tokio::task::block_in_place(|| self.way());
        let mut open: Vec<client::Handle<Client>> = Vec::new();
        for hop in &way {
            let ssh = match open.last() {
                None => {
                    let stream = reach(&hop.host, hop.port).await?;
                    let _ = stream.set_nodelay(true);
                    hop.shake_hands(stream).await
                }
                Some(last) => {
                    let port = u32::from(hop.port);
                    let way = last.channel_open_direct_tcpip(&*hop.host, port, "127.0.0.1", 0);
                    let channel = timeout(tune::CONNECT_SECONDS.seconds(), way).await;
                    let channel =
                        channel.map_err(|_| Cause::NoAnswer.error(VfsErrorKind::Offline))?;
                    let channel = channel.map_err(|error| {
                        tracing::debug!(%error, "a server on the way does not reach the next one");
                        Cause::Unreachable.error(VfsErrorKind::Offline)
                    })?;
                    hop.shake_hands(channel.into_stream()).await
                }
            };
            let mut ssh = ssh.inspect_err(|_| {
                let unknown = self.unknown.lock();
                *unknown.unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&hop.access));
            })?;
            hop.login(&mut ssh).await?;
            open.push(ssh);
        }
        let ssh = open.pop().ok_or(VfsErrorKind::Other)?;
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
            jumps: open,
            used: Mutex::new(Instant::now()),
        })
    }
}

/// One server of the way.
struct Hop {
    access: Arc<Access>,
    host: String,
    port: u16,
    user: String,
    /// Of the configuration, for when the connection names none.
    keys: Vec<PathBuf>,
}

impl Hop {
    fn new(access: Arc<Access>, about: config::Host) -> Self {
        let connection = &access.connection;
        let port = match about.port {
            Some(port) if connection.port == Protocol::Sftp.usual_port() => port,
            _ => connection.port,
        };
        let user = Some(connection.user.clone()).filter(|user| !user.is_empty());
        let own = || {
            let mut names = ["USER", "USERNAME", "LOGNAME"].iter();
            names.find_map(|name| env::var(name).ok())
        };
        let user = user.or(about.user).or_else(own).unwrap_or_default();
        Self {
            host: about.name.unwrap_or_else(|| connection.host.clone()),
            port,
            user,
            keys: about.keys,
            access,
        }
    }

    async fn shake_hands(
        &self,
        stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    ) -> Result<client::Handle<Client>, VfsError> {
        let (host, port) = (self.host.clone(), self.port);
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
        ssh.map_err(|error| {
            tracing::debug!(%error, "no SSH handshake");
            Cause::NotSsh.error(VfsErrorKind::Protocol)
        })
    }

    /// The keys that the agent of the user holds. `None` without an agent.
    async fn agent(&self) -> Option<(Agent, Vec<PublicKey>)> {
        if !tune::SSH_AGENT.is_on() {
            return None;
        }
        let connect = async {
            #[cfg(unix)]
            let mut agent = AgentClient::connect_env().await?.dynamic();
            #[cfg(windows)]
            let mut agent = match AgentClient::connect_named_pipe(PIPE).await {
                Ok(agent) => agent.dynamic(),
                Err(_) => AgentClient::connect_pageant().await?.dynamic(),
            };
            let keys = agent.request_identities().await?;
            Ok::<_, russh::keys::Error>((agent, keys))
        };
        match timeout(tune::ANSWER_SECONDS.seconds(), connect).await {
            Ok(Ok((agent, keys))) => {
                let keys = keys.into_iter().filter_map(|key| match key {
                    AgentIdentity::PublicKey { key, .. } => Some(key),
                    AgentIdentity::Certificate { .. } => None,
                });
                Some((agent, keys.collect()))
            }
            Ok(Err(error)) => {
                tracing::debug!(%error, "no agent with keys");
                None
            }
            Err(_) => None,
        }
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
        let user = self.user.clone();
        let secret = tokio::task::block_in_place(|| self.access.secret());
        let late = |_| VfsError::from(VfsErrorKind::TimedOut);
        let mut tried: Vec<PublicKey> = Vec::new();
        // A key that the user has named comes before those of the agent.
        let mut keys = self.keys(secret.as_ref());
        let is_named = connection.key_file.is_some();
        for step in [is_named, !is_named] {
            if !step {
                let Some((mut agent, held)) = self.agent().await else {
                    continue;
                };
                for key in held {
                    if tried.len() >= KEYS {
                        break;
                    }
                    if tried.iter().any(|old| old.key_data() == key.key_data()) {
                        continue;
                    }
                    let hash = rsa_hash(ssh, key.algorithm()).await?;
                    tried.push(key.clone());
                    // The agent may ask its user, who gets as much time as the whole login.
                    let answer =
                        ssh.authenticate_publickey_with(user.clone(), key, hash, &mut agent);
                    match answer.await {
                        Ok(AuthResult::Success) => return Ok(()),
                        Ok(_) => {}
                        Err(error) => tracing::debug!(%error, "the agent does not sign"),
                    }
                }
                continue;
            }
            for key in std::mem::take(&mut keys) {
                let public = key.public_key().clone();
                if tried.len() >= KEYS
                    || tried.iter().any(|old| old.key_data() == public.key_data())
                {
                    continue;
                }
                tried.push(public);
                let hash = rsa_hash(ssh, key.algorithm()).await?;
                let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
                let answer = timeout(
                    tune::ANSWER_SECONDS.seconds(),
                    ssh.authenticate_publickey(user.clone(), key),
                );
                if let AuthResult::Success = answer.await.map_err(late)?.map_err(ssh_error)? {
                    return Ok(());
                }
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
        let named = self.keys.iter().filter(|file| file.is_file());
        let named: Vec<PrivateKey> = named.filter_map(|file| load(file.clone(), None)).collect();
        if !named.is_empty() {
            return named;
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

type Agent = AgentClient<Box<dyn AgentStream + Send + Unpin>>;

/// Of the agent that comes with Windows.
#[cfg(windows)]
const PIPE: &str = r"\\.\pipe\openssh-ssh-agent";

async fn rsa_hash(
    ssh: &client::Handle<Client>,
    algorithm: Algorithm,
) -> Result<Option<HashAlg>, VfsError> {
    if !algorithm.is_rsa() {
        return Ok(None);
    }
    let best = ssh.best_supported_rsa_hash().await.map_err(ssh_error)?;
    Ok(best.flatten())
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
