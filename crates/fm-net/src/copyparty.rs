//! Our client for copyparty, checked against its `docs/devnotes.md` and version 1.20.

mod share;
mod thumbs;
mod write;
mod zip;

use fm_core::tune;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use fm_config::{Protocol, percent_decode};
use fm_core::{
    Cancel, Cause, EntryFlags, MediaKind, PlaceId, VPath, Version, VfsError, VfsErrorKind,
};
use fm_vfs::{Caps, Entry, Name, Remote, RemoteWrite, Stat, Tuning};
use reqwest::header::{
    CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, DATE, HeaderMap, HeaderValue, LAST_MODIFIED,
    RANGE, RETRY_AFTER, SET_COOKIE,
};
use reqwest::{Method, RequestBuilder, Response, StatusCode};
use serde::Deserialize;

use crate::access::{Access, Secret};
use crate::http::{Http, body, failed};
use crate::runtime::{about, run};
use crate::tls::Trusted;

/// For one whole request.
fn limit() -> Duration {
    6 * tune::ANSWER_SECONDS.seconds()
}

/// Of a page that says why a request was refused.
const PAGE: usize = 64 << 10;

pub(crate) struct Copyparty {
    place: PlaceId,
    access: Access,
    session: OnceLock<Result<Session, VfsErrorKind>>,
    /// copyparty bans an address after a few wrong passwords, so it is asked only once.
    rejected: AtomicBool,
    learned: thumbs::Learned,
    hashed: Mutex<Option<write::Hashed>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Session {
    http: Http,
    /// Set for HTTPS.
    trusted: Option<Arc<Trusted>>,
    login: Option<Login>,
}

enum Login {
    /// In a header of copyparty, ready to send.
    Password(HeaderValue),
    /// As HTTP Basic. The server takes both, or only the password when it was started without
    /// `--usernames`. In its own header the pair would be a wrong password then.
    User(String, Secret),
}

#[derive(Deserialize)]
struct Listing {
    #[serde(default)]
    dirs: Vec<Item>,
    #[serde(default)]
    files: Vec<Item>,
    perms: Option<Vec<String>>,
    acct: Option<String>,
}

#[derive(Deserialize)]
struct Item {
    href: String,
    #[serde(default)]
    sz: serde_json::Value,
    #[serde(default)]
    ts: serde_json::Value,
}

impl Copyparty {
    pub fn new(place: PlaceId, access: Access) -> Self {
        Self {
            place,
            access,
            session: OnceLock::new(),
            rejected: AtomicBool::new(false),
            learned: thumbs::Learned::default(),
            hashed: Mutex::default(),
        }
    }

    fn session(&self) -> Result<&Session, VfsError> {
        let session = self.session.get_or_init(|| {
            let connection = &self.access.connection;
            let trusted = (connection.protocol == Protocol::Copypartys).then(|| {
                let approved = self.access.fingerprint();
                Trusted::new(&connection.host, connection.port, approved)
            });
            let http = Http::new(connection, trusted.clone())?;
            let login = match self.access.secret() {
                Some(secret) if connection.user.is_empty() => {
                    let mut value = HeaderValue::from_bytes(secret.expose().as_bytes())
                        .map_err(|_| VfsErrorKind::AuthFailed)?;
                    value.set_sensitive(true);
                    Some(Login::Password(value))
                }
                Some(secret) => Some(Login::User(connection.user.clone(), secret)),
                None => None,
            };
            Ok(Session {
                http,
                trusted,
                login,
            })
        });
        session.as_ref().map_err(|kind| kind.clone().into())
    }

    /// The path as the server wants it.
    fn on_server(&self, path: &VPath) -> String {
        let connection = &self.access.connection;
        let mut url = connection.url(path.as_bytes());
        url.split_off(connection.id().len())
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

    /// Sends one request and turns every refusal into an error.
    async fn send(
        &self,
        session: &Session,
        method: Method,
        path: &str,
        range: Option<String>,
    ) -> Result<Response, VfsError> {
        let mut request = session.http.request(method, path);
        if let Some(range) = range {
            request = request.header(RANGE, range);
        }
        self.answer(session, request).await
    }

    /// Adds the login to a request and sends it.
    async fn answer(
        &self,
        session: &Session,
        mut request: RequestBuilder,
    ) -> Result<Response, VfsError> {
        if self.rejected.load(Ordering::Relaxed) {
            return Err(VfsErrorKind::AuthFailed.into());
        }
        match &session.login {
            Some(Login::Password(password)) => request = request.header("pw", password.clone()),
            Some(Login::User(user, secret)) => {
                request = request.basic_auth(user, Some(secret.expose()));
            }
            None => {}
        }
        let reply = session.http.send(request).await?;
        // It clears its cookie with the value `x` when the password is wrong.
        let cookies = reply.headers().get_all(SET_COOKIE).iter();
        let wrong = |cookie: &HeaderValue| {
            let cookie = cookie.as_bytes();
            cookie.starts_with(b"cppwd=x;") || cookie.starts_with(b"cppws=x;")
        };
        let status = reply.status();
        let has_login = session.login.is_some();
        if has_login && (cookies.into_iter().any(wrong) || status == 401) {
            self.rejected.store(true, Ordering::Relaxed);
            return Err(VfsErrorKind::AuthFailed.into());
        }
        if status.is_success() {
            return Ok(reply);
        }
        Err(match status {
            StatusCode::UNAUTHORIZED => VfsErrorKind::AuthNeeded.into(),
            StatusCode::FORBIDDEN => {
                // Only the short answer to a banned address comes without a date.
                let is_short = reply.headers().get(DATE).is_none();
                if is_short || says(reply, &["thank you for playing"]).await {
                    Cause::Banned.error(VfsErrorKind::PermissionDenied)
                } else if has_login {
                    VfsErrorKind::PermissionDenied.into()
                } else {
                    VfsErrorKind::AuthNeeded.into()
                }
            }
            StatusCode::NOT_FOUND => VfsErrorKind::NotFound.into(),
            StatusCode::RANGE_NOT_SATISFIABLE => VfsErrorKind::Changed.into(),
            // The address of a folder without a slash at the end.
            _ if status.is_redirection() => VfsErrorKind::IsAFolder.into(),
            StatusCode::TOO_MANY_REQUESTS => VfsErrorKind::RateLimited {
                retry_after: number(reply.headers().get(RETRY_AFTER)).map(Duration::from_secs),
            }
            .into(),
            _ => {
                let page = body(reply, 0, PAGE).await.unwrap_or_default();
                let page = String::from_utf8_lossy(&page);
                let has = |text: &&str| page.contains(*text);
                // nginx, Apache and Go say this on a port for HTTPS.
                let wants_https = ["HTTPS port", "SSL-enabled", "HTTPS server"];
                if status == StatusCode::BAD_REQUEST
                    && self.access.connection.protocol == Protocol::Copyparty
                    && wants_https.iter().any(has)
                {
                    let port = self.access.connection.port;
                    return Err(Cause::NeedsHttps { port }.error(VfsErrorKind::Protocol));
                }
                let kind = VfsErrorKind::ServerError(status.as_u16());
                match refusal(&page) {
                    Some(text) if text.contains("exists") => VfsErrorKind::AlreadyExists.into(),
                    Some(text) => Cause::Said(text).error(kind),
                    None => kind.into(),
                }
            }
        })
    }

    async fn listing(&self, session: &Session, folder: &VPath) -> Result<Vec<Entry>, VfsError> {
        let mut path = self.on_server(folder);
        if !path.ends_with('/') {
            path.push('/');
        }
        path.push_str("?ls&dots");
        let is_root = folder.as_bytes().iter().all(|byte| *byte == b'/');
        let stranger = || Cause::NotCopyparty.error(VfsErrorKind::Protocol);
        let reply = match self.send(session, Method::GET, &path, None).await {
            // copyparty always has something to say about its root.
            Err(error) if error.kind == VfsErrorKind::NotFound && is_root => {
                return Err(stranger());
            }
            Err(error)
                if error.kind == VfsErrorKind::PermissionDenied && Cause::of(&error).is_none() =>
            {
                return Err(self.closed(session));
            }
            reply => reply?,
        };
        let kind = reply.headers().get(CONTENT_TYPE).map(HeaderValue::as_bytes);
        if !kind.is_some_and(|kind| kind.starts_with(b"application/json")) {
            if !kind.is_some_and(|kind| kind.starts_with(b"text/html")) {
                // The answer for a file is the file.
                return Err(VfsErrorKind::NotAFolder.into());
            }
            // Before 1.20 an account without rights in this folder got the start page.
            return Err(if says(reply, &["copyparty", "/.cpr/"]).await {
                self.closed(session)
            } else {
                stranger()
            });
        }
        let text = reply.bytes().await.map_err(failed)?;
        let listing = serde_json::from_slice::<Listing>(&text).map_err(|error| {
            tracing::debug!(%error, "the answer is no listing");
            stranger()
        })?;
        self.entries(session, listing)
    }

    /// The error for a folder in which this account may read nothing.
    fn closed(&self, session: &Session) -> VfsError {
        if session.login.is_some() {
            Cause::NothingToRead.error(VfsErrorKind::PermissionDenied)
        } else {
            VfsErrorKind::AuthNeeded.into()
        }
    }

    fn entries(&self, session: &Session, listing: Listing) -> Result<Vec<Entry>, VfsError> {
        if session.login.is_some() && listing.acct.as_deref() == Some("*") {
            self.rejected.store(true, Ordering::Relaxed);
            return Err(VfsErrorKind::AuthFailed.into());
        }
        let Some(perms) = &listing.perms else {
            return Err(Cause::NotCopyparty.error(VfsErrorKind::Protocol));
        };
        // An account without rights in this folder sees the way to the folders below that it may
        // read.
        if perms.is_empty() && listing.dirs.is_empty() {
            return Err(self.closed(session));
        }
        let folders = listing.dirs.iter().filter_map(|item| entry(item, true));
        let files = listing.files.iter().filter_map(|item| entry(item, false));
        Ok(folders.chain(files).collect())
    }
}

/// What a page of copyparty says about a request that it does not want: `<pre>`, a line, and then
/// the address.
fn refusal(page: &str) -> Option<String> {
    const LONGEST: usize = 200;
    let text = page.split_once("<pre>")?.1;
    let text = text.split("</pre>").next()?.split("URL: ").next()?;
    let text = text.lines().next()?.trim();
    let text = text
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&amp;", "&");
    (!text.is_empty()).then(|| text.chars().take(LONGEST).collect())
}

/// Whether the page of an answer has one of the texts in it.
async fn says(reply: Response, texts: &[&str]) -> bool {
    let page = body(reply, 0, PAGE).await.unwrap_or_default();
    let page = String::from_utf8_lossy(&page);
    texts.iter().any(|text| page.contains(text))
}

/// The names come percent encoded, with a slash behind folders and sometimes with a file key.
fn entry(item: &Item, folder: bool) -> Option<Entry> {
    let href = item.href.split('?').next().unwrap_or_default();
    let name = percent_decode(href.strip_suffix('/').unwrap_or(href));
    if matches!(&name[..], b"" | b"." | b"..") || name.contains(&b'/') || name.contains(&0) {
        return None;
    }
    let mut flags = EntryFlags::empty();
    flags.set(EntryFlags::HIDDEN, name.starts_with(b"."));
    let whole = |value: &serde_json::Value| value.as_f64().map(|value| value.floor() as i64);
    let kind = if folder {
        MediaKind::Folder
    } else {
        MediaKind::from_name(&String::from_utf8_lossy(&name))
    };
    Some(Entry {
        name: Name::from(&name[..]),
        stat: Stat {
            kind,
            size: whole(&item.sz)
                .filter(|_| !folder)
                .and_then(|size| u64::try_from(size).ok()),
            mtime_ns: whole(&item.ts).and_then(|seconds| seconds.checked_mul(1_000_000_000)),
            flags,
        },
    })
}

fn number(value: Option<&HeaderValue>) -> Option<u64> {
    value?.to_str().ok()?.trim().parse().ok()
}

/// Seconds since 1970 of `Sun, 06 Nov 1994 08:49:37 GMT`, the form that HTTP servers send.
fn seconds(date: &str) -> Option<i64> {
    const MONTHS: &str = "JanFebMarAprMayJunJulAugSepOctNovDec";
    let mut parts = date.split_once(", ")?.1.split([' ', ':']);
    let mut next = || parts.next();
    let day: i64 = next()?.parse().ok()?;
    let month = next().filter(|month| month.len() == 3)?;
    let month = MONTHS.find(month).filter(|at| at % 3 == 0)? as i64 / 3 + 1;
    let year: i64 = next()?.parse().ok()?;
    let (hour, minute, second) = (next()?, next()?, next()?);
    let clock = |part: &str| part.parse::<i64>().ok();
    // The days of a year that begins in March, so that the leap day is the last one.
    let (year, month) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let days = 365 * year + year.div_euclid(4) - year.div_euclid(100)
        + year.div_euclid(400)
        + (153 * month + 2) / 5
        + day
        - 719_469;
    Some(((days * 24 + clock(hour)?) * 60 + clock(minute)?) * 60 + clock(second)?)
}

fn modified(headers: &HeaderMap) -> Option<i64> {
    let date = headers.get(LAST_MODIFIED)?.to_str().ok()?;
    seconds(date)?.checked_mul(1_000_000_000)
}

impl Remote for Copyparty {
    fn place(&self) -> PlaceId {
        self.place
    }

    fn caps(&self) -> Caps {
        Caps {
            stats_in_list: true,
            ignores_case: false,
            range_read: true,
            server_thumbs: true,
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
        self.learned.look_again();
        self.with(folder, cancel, |session| {
            run(cancel, limit(), self.listing(session, folder))
        })
    }

    fn stat(&self, path: &VPath, cancel: &Cancel) -> Result<Stat, VfsError> {
        let folder = Stat {
            kind: MediaKind::Folder,
            size: None,
            mtime_ns: None,
            flags: EntryFlags::empty(),
        };
        self.with(path, cancel, |session| {
            let at = self.on_server(path);
            run(cancel, limit(), async {
                let reply = match self.send(session, Method::HEAD, &at, None).await {
                    Err(error) if error.kind == VfsErrorKind::IsAFolder => return Ok(folder),
                    reply => reply?,
                };
                let Some(mtime_ns) = modified(reply.headers()) else {
                    return Ok(folder);
                };
                Ok(Stat {
                    kind: MediaKind::from_name(&path.to_string_lossy()),
                    size: number(reply.headers().get(CONTENT_LENGTH)),
                    mtime_ns: Some(mtime_ns),
                    flags: EntryFlags::empty(),
                })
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
            let at = self.on_server(path);
            let range = format!("bytes={offset}-{}", offset + u64::from(len) - 1);
            run(cancel, limit(), async {
                let reply = self.send(session, Method::GET, &at, Some(range)).await?;
                let headers = reply.headers();
                let date = modified(headers);
                let part = reply.status() == StatusCode::PARTIAL_CONTENT;
                let total = if part {
                    let range = headers.get(CONTENT_RANGE).and_then(|r| r.to_str().ok());
                    range.and_then(|range| range.rsplit_once('/')?.1.parse().ok())
                } else {
                    number(headers.get(CONTENT_LENGTH))
                };
                if date.is_none() && !part {
                    return Err(VfsErrorKind::IsAFolder.into());
                }
                let differs = |new, old| matches!((new, old), (Some(new), Some(old)) if new != old);
                if known.size.zip(total).is_some_and(|(old, new)| old != new)
                    || differs(date, known.mtime_ns)
                {
                    return Err(VfsErrorKind::Changed.into());
                }
                // A server that ignores ranges sends the whole file.
                let skip = if part { 0 } else { offset };
                body(reply, skip, len as usize).await
            })
        })
    }

    fn thumbnail(
        &self,
        path: &VPath,
        kind: MediaKind,
        edge: u32,
        cancel: &Cancel,
    ) -> Result<Bytes, VfsError> {
        self.thumb(path, kind, edge, cancel)
    }

    fn thumbnails(
        &self,
        folder: &VPath,
        names: &[Name],
        edge: u32,
        cancel: &Cancel,
        each: &mut dyn FnMut(usize, Bytes),
    ) -> Result<(), VfsError> {
        self.many_thumbs(folder, names, edge, cancel, each)
    }

    fn writer(&self) -> Option<&dyn RemoteWrite> {
        Some(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_is_read_from_its_page() {
        let page = "<html><pre>mv: cannot move &quot;a&quot;\r\nURL: /b?move=c</pre>";
        assert_eq!(refusal(page).as_deref(), Some("mv: cannot move \"a\""));
        assert_eq!(refusal("<h1>no</h1>"), None);
    }

    #[test]
    fn dates_of_http_are_read() {
        assert_eq!(seconds("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
        assert_eq!(seconds("Sun, 06 Nov 1994 08:49:37 GMT"), Some(784_111_777));
        assert_eq!(
            seconds("Thu, 29 Feb 2024 23:59:59 GMT"),
            Some(1_709_251_199)
        );
        assert_eq!(seconds("yesterday"), None);
    }

    #[test]
    fn a_listing_is_read() {
        let text = r#"{"dirs":[{"href":"b%20c/","sz":0,"ts":5}],
            "files":[{"href":"%FF.jpg?k=abc","sz":12,"ts":7},{"href":".a.png","sz":1,"ts":1},
                     {"href":"..","sz":1,"ts":1}],
            "perms":["read"],"acct":"me","more":1}"#;
        let listing: Listing = serde_json::from_str(text).unwrap();
        let folder = entry(&listing.dirs[0], true).unwrap();
        assert_eq!(folder.name, Name::Text("b c".into()));
        assert_eq!(
            (folder.stat.kind, folder.stat.size),
            (MediaKind::Folder, None)
        );
        let file = entry(&listing.files[0], false).unwrap();
        assert_eq!(file.name, Name::Bytes(b"\xff.jpg".to_vec()));
        assert_eq!(file.stat.size, Some(12));
        assert_eq!(file.stat.mtime_ns, Some(7_000_000_000));
        let hidden = entry(&listing.files[1], false).unwrap();
        assert!(hidden.stat.flags.contains(EntryFlags::HIDDEN));
        assert_eq!(entry(&listing.files[2], false), None);
    }
}
