//! WebDAV: a file server over HTTP that lists its folders as XML.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use fm_config::{Protocol, percent_decode};
use fm_core::{
    Cancel, Cause, EntryFlags, MediaKind, PlaceId, VPath, Version, VfsError, VfsErrorKind, tune,
};
use fm_vfs::{Caps, Entry, Name, Remote, RemoteWrite, Stat, Tuning, Upload};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue, RETRY_AFTER, WWW_AUTHENTICATE};
use reqwest::{Method, RequestBuilder, Response, StatusCode};

use crate::access::{Access, Secret};
use crate::digest::Digest;
use crate::http::{Http, body, failed, number, random_name, ranged, seconds};
use crate::runtime::{about, part, run};
use crate::sending;
use crate::tls::Trusted;
use crate::xml::{self, Node};

/// What the listing has to say about each file.
const ASK: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
    <propfind xmlns=\"DAV:\"><prop><resourcetype/><getcontentlength/><getlastmodified/></prop>\
    </propfind>";
/// The largest listing, about 200,000 files.
const LISTING: usize = 128 << 20;
const PAGE: usize = 64 << 10;

/// For one whole request.
fn limit() -> Duration {
    6 * tune::ANSWER_SECONDS.seconds()
}

pub(crate) struct Dav {
    place: PlaceId,
    access: Access,
    session: OnceLock<Result<Session, VfsErrorKind>>,
    /// Asking again with a wrong password can lock an account.
    rejected: AtomicBool,
}

struct Session {
    http: Http,
    trusted: Option<Arc<Trusted>>,
    secret: Option<Secret>,
    state: Mutex<State>,
}

#[derive(Clone, Default)]
struct State {
    login: Login,
    /// What stands before every path. Nextcloud has its files below the user.
    base: String,
    /// The server has taken the login before.
    is_in: bool,
}

#[derive(Clone, Default)]
enum Login {
    /// Nobody has asked the server yet.
    #[default]
    Unknown,
    Basic,
    Digest(Digest),
}

fn parent(path: &VPath) -> VPath {
    let bytes = path.as_bytes();
    match bytes.iter().rposition(|byte| *byte == b'/') {
        Some(end) if end > 0 => VPath::remote(&bytes[..end]),
        _ => VPath::remote("/"),
    }
}

fn method(name: &'static str) -> Method {
    // All of them are plain capital letters.
    Method::from_bytes(name.as_bytes()).unwrap_or(Method::GET)
}

impl Dav {
    pub fn new(place: PlaceId, access: Access) -> Self {
        Self {
            place,
            access,
            session: OnceLock::new(),
            rejected: AtomicBool::new(false),
        }
    }

    fn session(&self) -> Result<&Session, VfsError> {
        let session = self.session.get_or_init(|| {
            let connection = &self.access.connection;
            let trusted = (connection.protocol == Protocol::Webdavs).then(|| {
                let approved = self.access.fingerprint();
                Trusted::new(&connection.host, connection.port, approved)
            });
            Ok(Session {
                http: Http::new(connection, trusted.clone())?,
                trusted,
                secret: self.access.secret(),
                state: Mutex::default(),
            })
        });
        session.as_ref().map_err(|kind| kind.clone().into())
    }

    /// Runs `work`, and asks the user about the certificate when that is all it needs.
    fn with<T>(
        &self,
        path: &VPath,
        cancel: &Cancel,
        work: impl Fn(&Session) -> Result<T, VfsError>,
    ) -> Result<T, VfsError> {
        let session = self.session();
        let result = session.and_then(|session| match &session.trusted {
            Some(trusted) => trusted.with(&self.access, cancel, || work(session)),
            None => work(session),
        });
        result.map_err(|error| about(self.place, path, error))
    }

    /// The path as the server wants it.
    fn on_server(&self, session: &Session, path: &VPath) -> String {
        let connection = &self.access.connection;
        let mut url = connection.url(path.as_bytes());
        let path = url.split_off(connection.id().len());
        format!("{}{path}", session.state().base)
    }

    fn folder_on_server(&self, session: &Session, folder: &VPath) -> String {
        let mut path = self.on_server(session, folder);
        if !path.ends_with('/') {
            path.push('/');
        }
        path
    }

    /// Sends one request with the login that the server wants, and turns a refusal into an error.
    async fn send(
        &self,
        session: &Session,
        name: &'static str,
        path: &str,
        fill: impl Fn(RequestBuilder) -> RequestBuilder,
    ) -> Result<Response, VfsError> {
        if matches!(session.state().login, Login::Unknown) && session.secret.is_some() {
            self.meet(session, path).await?;
        }
        self.request(session, name, path, &fill, true).await
    }

    /// Learns how to log in, before anything secret goes out. A server without a question gets the
    /// login the usual way, since it may show more to an account.
    async fn meet(&self, session: &Session, path: &str) -> Result<(), VfsError> {
        let request = session.http.request(method("PROPFIND"), path);
        let request = request
            .header("Depth", "0")
            .header(CONTENT_TYPE, "application/xml")
            .body(ASK);
        let reply = session.http.send(request).await?;
        session.state().login = question(&reply).unwrap_or(Login::Basic);
        Ok(())
    }

    async fn request(
        &self,
        session: &Session,
        name: &'static str,
        path: &str,
        fill: &impl Fn(RequestBuilder) -> RequestBuilder,
        may_repeat: bool,
    ) -> Result<Response, VfsError> {
        if self.rejected.load(Ordering::Relaxed) {
            return Err(VfsErrorKind::AuthFailed.into());
        }
        let mut is_new = false;
        loop {
            let mut request = fill(session.http.patient(method(name), path));
            if let Some(secret) = &session.secret {
                let user = &self.access.connection.user;
                let digest = match &mut session.state().login {
                    Login::Digest(digest) => {
                        let own = random_name()?;
                        Some(digest.answer(user, secret.expose(), name, path, &own))
                    }
                    _ => None,
                };
                request = match digest {
                    Some(answer) => {
                        let mut answer =
                            HeaderValue::from_str(&answer).map_err(|_| VfsErrorKind::AuthFailed)?;
                        answer.set_sensitive(true);
                        request.header(AUTHORIZATION, answer)
                    }
                    None => request.basic_auth(user, Some(secret.expose())),
                };
            }
            let reply = session.http.send(request).await?;
            if reply.status() != StatusCode::UNAUTHORIZED {
                session.state().is_in |= session.secret.is_some();
                return refused(reply, session).await;
            }
            if session.secret.is_none() {
                return Err(VfsErrorKind::AuthNeeded.into());
            }
            // The question of a digest gets old after a while. Then one more answer is right.
            let next = question(&reply).filter(|next| matches!(next, Login::Digest(_)));
            if !is_new && let Some(next) = next {
                session.state().login = next;
                if !may_repeat {
                    return Err(VfsErrorKind::ConnectionLost.into());
                }
                is_new = true;
                continue;
            }
            // The login was right before, so this is about the file.
            if session.state().is_in {
                return Err(VfsErrorKind::PermissionDenied.into());
            }
            self.rejected.store(true, Ordering::Relaxed);
            return Err(VfsErrorKind::AuthFailed.into());
        }
    }

    async fn find(
        &self,
        session: &Session,
        path: &str,
        depth: &'static str,
    ) -> Result<Vec<(Vec<u8>, Stat)>, VfsError> {
        let reply = self
            .send(session, "PROPFIND", path, |request| {
                request
                    .header("Depth", depth)
                    .header(CONTENT_TYPE, "application/xml")
                    .body(ASK)
                    .timeout(limit())
            })
            .await?;
        if reply.status() != StatusCode::MULTI_STATUS {
            return Err(Cause::NotWebdav.error(VfsErrorKind::Protocol));
        }
        let text = body(reply, 0, LISTING).await?;
        let root = std::str::from_utf8(&text).ok().and_then(xml::parse);
        let root = root.filter(|root| root.name == "multistatus");
        let root = root.ok_or_else(|| Cause::NotWebdav.error(VfsErrorKind::Protocol))?;
        Ok(root.all("response").filter_map(answer).collect())
    }

    /// Lists a folder, and looks where Nextcloud has its files when the root is no WebDAV.
    async fn list_at(
        &self,
        session: &Session,
        folder: &VPath,
        depth: &'static str,
    ) -> Result<Vec<(Vec<u8>, Stat)>, VfsError> {
        let path = self.folder_on_server(session, folder);
        let error = match self.find(session, &path, depth).await {
            Err(error) => error,
            found => return found,
        };
        let is_other = matches!(
            error.kind,
            VfsErrorKind::NotFound | VfsErrorKind::Protocol | VfsErrorKind::ServerError(405)
        );
        let user = &self.access.connection.user;
        if !is_other || user.is_empty() || !session.state().base.is_empty() {
            return Err(error);
        }
        let connection = &self.access.connection;
        let base = connection.url(format!("/remote.php/dav/files/{user}").as_bytes());
        let base = base[connection.id().len()..].to_owned();
        if self.find(session, &format!("{base}/"), "0").await.is_err() {
            return Err(error);
        }
        session.state().base = base;
        let path = self.folder_on_server(session, folder);
        self.find(session, &path, depth).await
    }

    /// A request without anything to send.
    fn order(
        &self,
        name: &'static str,
        path: &VPath,
        to: Option<(&VPath, bool)>,
        cancel: &Cancel,
    ) -> Result<(), VfsError> {
        self.with(path, cancel, |session| {
            // The server may have many files to go through.
            run(cancel, 10 * limit(), async {
                let at = self.on_server(session, path);
                let to = to.map(|(to, replace)| {
                    let to = session.http.url(&self.on_server(session, to));
                    (to, if replace { "T" } else { "F" })
                });
                let fill = |request: RequestBuilder| match &to {
                    Some((to, replace)) => request
                        .header("Destination", to)
                        .header("Overwrite", *replace),
                    None => request,
                };
                self.send(session, name, &at, fill).await.map(drop)
            })
        })
    }
}

impl Session {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// How the server wants to be asked. A digest is better than an open password.
fn question(reply: &Response) -> Option<Login> {
    let asks = reply.headers().get_all(WWW_AUTHENTICATE).iter();
    let asks: Vec<&str> = asks.filter_map(|ask| ask.to_str().ok()).collect();
    if let Some(digest) = asks.iter().find_map(|ask| Digest::read(ask)) {
        return Some(Login::Digest(digest));
    }
    let is_basic = |ask: &&str| ask.to_ascii_lowercase().starts_with("basic");
    asks.iter().any(is_basic).then_some(Login::Basic)
}

async fn refused(reply: Response, session: &Session) -> Result<Response, VfsError> {
    let status = reply.status();
    if status.is_success() {
        return Ok(reply);
    }
    Err(match status {
        StatusCode::FORBIDDEN if session.secret.is_none() => VfsErrorKind::AuthNeeded.into(),
        StatusCode::FORBIDDEN => VfsErrorKind::PermissionDenied.into(),
        // The second is the answer when a folder on the way is missing.
        StatusCode::NOT_FOUND | StatusCode::CONFLICT => VfsErrorKind::NotFound.into(),
        StatusCode::RANGE_NOT_SATISFIABLE => VfsErrorKind::Changed.into(),
        StatusCode::PRECONDITION_FAILED => VfsErrorKind::AlreadyExists.into(),
        StatusCode::INSUFFICIENT_STORAGE => VfsErrorKind::NoSpace.into(),
        StatusCode::LOCKED => VfsErrorKind::Busy.into(),
        // The address of a folder without a slash at the end.
        _ if status.is_redirection() => VfsErrorKind::IsAFolder.into(),
        StatusCode::TOO_MANY_REQUESTS => VfsErrorKind::RateLimited {
            retry_after: number(reply.headers().get(RETRY_AFTER)).map(Duration::from_secs),
        }
        .into(),
        _ => {
            let page = body(reply, 0, PAGE).await.unwrap_or_default();
            let page = String::from_utf8_lossy(&page);
            if page.contains("exists") {
                return Err(VfsErrorKind::AlreadyExists.into());
            }
            tracing::debug!(%status, page = %page.chars().take(300).collect::<String>(), "refused");
            VfsErrorKind::ServerError(status.as_u16()).into()
        }
    })
}

/// The path of an entry without a slash at its end, and what it is.
fn answer(response: &Node) -> Option<(Vec<u8>, Stat)> {
    let href = response.text_of("href")?;
    // Some servers send whole addresses.
    let path = match href.split_once("://") {
        Some((_, rest)) => &rest[rest.find('/')?..],
        None => href,
    };
    let mut path = percent_decode(path);
    while path.last() == Some(&b'/') {
        path.pop();
    }
    // A property that the server does not have comes in a part of its own.
    let good = response.all("propstat").filter(|part| {
        let status = part.text_of("status");
        status.is_none_or(|status| status.split(' ').nth(1) == Some("200"))
    });
    let props: Vec<&Node> = good.filter_map(|part| part.child("prop")).collect();
    let text = |name: &str| props.iter().find_map(|prop| prop.text_of(name));
    let is_folder = props.iter().any(|prop| {
        let kind = prop.child("resourcetype");
        kind.is_some_and(|kind| kind.child("collection").is_some())
    });
    let name = path.rsplit(|byte| *byte == b'/').next().unwrap_or_default();
    let mut flags = EntryFlags::empty();
    flags.set(EntryFlags::HIDDEN, name.starts_with(b"."));
    let stat = Stat {
        kind: if is_folder {
            MediaKind::Folder
        } else {
            MediaKind::from_name(&String::from_utf8_lossy(name))
        },
        size: text("getcontentlength")
            .and_then(|size| size.parse().ok())
            .filter(|_| !is_folder),
        mtime_ns: text("getlastmodified")
            .and_then(seconds)
            .and_then(|seconds| seconds.checked_mul(1_000_000_000)),
        flags,
    };
    Some((path, stat))
}

impl Remote for Dav {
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
            reopen_cost: 512 << 10,
            max_range: 4 << 20,
        }
    }

    fn list(&self, folder: &VPath, cancel: &Cancel) -> Result<Vec<Entry>, VfsError> {
        self.with(folder, cancel, |session| {
            run(cancel, limit(), async {
                let found = self.list_at(session, folder, "1").await?;
                let own = percent_decode(&self.on_server(session, folder));
                let own = own.strip_suffix(b"/").unwrap_or(&own);
                let mut entries = Vec::with_capacity(found.len());
                for (path, stat) in found {
                    if path == own {
                        if stat.kind != MediaKind::Folder {
                            return Err(VfsErrorKind::NotAFolder.into());
                        }
                        continue;
                    }
                    let name = path.rsplit(|byte| *byte == b'/').next().unwrap_or_default();
                    if matches!(name, b"" | b"." | b"..") || name.contains(&0) {
                        continue;
                    }
                    entries.push(Entry {
                        name: Name::from(name),
                        stat,
                    });
                }
                Ok(entries)
            })
        })
    }

    fn stat(&self, path: &VPath, cancel: &Cancel) -> Result<Stat, VfsError> {
        self.with(path, cancel, |session| {
            run(cancel, limit(), async {
                let at = self.on_server(session, path);
                let found = match self.find(session, &at, "0").await {
                    Err(error) if error.kind == VfsErrorKind::IsAFolder => {
                        self.find(session, &format!("{at}/"), "0").await?
                    }
                    found => found?,
                };
                let found = found.into_iter().next();
                found
                    .map(|(_, stat)| stat)
                    .ok_or_else(|| VfsError::from(VfsErrorKind::NotFound))
            })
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
        self.with(path, cancel, |session| {
            run(cancel, limit(), async {
                let at = self.on_server(session, path);
                let range = format!("bytes={offset}-{}", offset + u64::from(len) - 1);
                let fill = |request: RequestBuilder| {
                    request
                        .header(reqwest::header::RANGE, &range)
                        .timeout(limit())
                };
                let reply = self.send(session, "GET", &at, fill).await?;
                ranged(reply, known, offset, len as usize).await
            })
        })
    }

    fn writer(&self) -> Option<&dyn RemoteWrite> {
        Some(self)
    }
}

impl RemoteWrite for Dav {
    fn make_folder(&self, path: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        self.order("MKCOL", path, None, cancel).map_err(|error| {
            // The answer to a name that is taken.
            if error.kind == VfsErrorKind::ServerError(405) {
                about(self.place, path, VfsErrorKind::AlreadyExists.into())
            } else {
                error
            }
        })
    }

    fn rename(&self, from: &VPath, to: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        self.order("MOVE", from, Some((to, false)), cancel)
    }

    fn remove(&self, path: &VPath, _: bool, cancel: &Cancel) -> Result<(), VfsError> {
        self.order("DELETE", path, None, cancel)
    }

    fn copy(&self, from: &VPath, to: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        self.order("COPY", from, Some((to, false)), cancel)
    }

    /// Goes up under another name first. The protocol has no way to go on with a file, so after a
    /// break it starts again.
    fn upload(
        &self,
        upload: &Upload<'_>,
        cancel: &Cancel,
        sent: &mut dyn FnMut(u64),
    ) -> Result<VPath, VfsError> {
        let part = part(self.place, upload);
        sent(0);
        // Logs in and looks at the certificate, because the file can be sent only once.
        self.stat(&parent(upload.to), cancel)?;
        let mtime = upload.mtime_ns.map(|time| time.div_euclid(1_000_000_000));
        let done = self.session().and_then(|session| {
            let at = self.on_server(session, &part);
            sending::send(upload, cancel, sent, |body| async move {
                let body = Mutex::new(Some(body));
                let fill = |request: RequestBuilder| {
                    let request = match mtime {
                        // Of ownCloud, and others know it too.
                        Some(mtime) => request.header("X-OC-Mtime", mtime.to_string()),
                        None => request,
                    };
                    let body = body.lock().unwrap_or_else(PoisonError::into_inner).take();
                    request.body(body.unwrap_or_default())
                };
                let reply = self.request(session, "PUT", &at, &fill, false).await?;
                reply.bytes().await.map_err(failed).map(drop)
            })
        });
        done.map_err(|error| about(self.place, upload.to, error))?;
        if self.stat(&part, cancel)?.size != Some(upload.size) {
            tracing::warn!("the server has another size for an upload");
            return Err(about(
                self.place,
                upload.to,
                VfsErrorKind::ConnectionLost.into(),
            ));
        }
        self.order("MOVE", &part, Some((upload.to, upload.replace)), cancel)?;
        Ok(upload.to.clone())
    }

    fn abandon(&self, upload: &Upload<'_>) {
        let part = part(self.place, upload);
        if let Err(error) = self.order("DELETE", &part, None, &Cancel::new()) {
            tracing::debug!(%error, "a part of an upload stays on the server");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_an_entry() {
        let text = "<d:multistatus xmlns:d=\"DAV:\"><d:response>\
            <d:href>https://nas/a%20b/c%26.jpg</d:href><d:propstat><d:prop><d:resourcetype/>\
            <d:getcontentlength>12</d:getcontentlength>\
            <d:getlastmodified>Sun, 06 Nov 1994 08:49:37 GMT</d:getlastmodified></d:prop>\
            <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>\
            <d:response><d:href>/a%20b/sub/</d:href><d:propstat><d:prop><d:resourcetype>\
            <d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status>\
            </d:propstat><d:propstat><d:prop><d:getcontentlength/></d:prop>\
            <d:status>HTTP/1.1 404 Not Found</d:status></d:propstat></d:response></d:multistatus>";
        let root = xml::parse(text).unwrap();
        let all: Vec<_> = root.all("response").filter_map(answer).collect();
        assert_eq!(all[0].0, b"/a b/c&.jpg");
        assert_eq!(all[0].1.size, Some(12));
        assert_eq!(all[0].1.mtime_ns, Some(784_111_777_000_000_000));
        assert_eq!(all[1].0, b"/a b/sub");
        assert_eq!((all[1].1.kind, all[1].1.size), (MediaKind::Folder, None));
    }
}
