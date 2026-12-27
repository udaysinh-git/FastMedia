//! Our client for copyparty, checked against its `docs/devnotes.md` and version 1.20.

use std::error::Error;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use fm_config::{Protocol, percent_decode};
use fm_core::{Cancel, EntryFlags, MediaKind, PlaceId, VPath, Version, VfsError, VfsErrorKind};
use fm_vfs::{Caps, Entry, Name, Remote, Stat, Tuning};
use reqwest::header::{
    CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, HeaderMap, HeaderValue, LAST_MODIFIED, RANGE,
    RETRY_AFTER, SET_COOKIE,
};
use reqwest::redirect::Policy;
use reqwest::{Client, Method, Response, StatusCode};
use serde::Deserialize;

use crate::access::Access;
use crate::runtime::{about, run};

const CONNECT: Duration = Duration::from_secs(10);
/// Without a single byte.
const SILENCE: Duration = Duration::from_secs(20);
/// For one whole request.
const LIMIT: Duration = Duration::from_secs(120);
/// A server without Pillow or a cached thumbnail can take long. The file itself is the other way.
const THUMB: Duration = Duration::from_secs(20);
/// Of a thumbnail.
const MOST: usize = 32 << 20;

pub(crate) struct Copyparty {
    place: PlaceId,
    access: Access,
    client: OnceLock<Result<Http, VfsErrorKind>>,
    /// copyparty bans an address after a few wrong passwords, so it is asked only once.
    rejected: AtomicBool,
}

struct Http {
    client: Client,
    has_password: bool,
}

#[derive(Deserialize)]
struct Listing {
    #[serde(default)]
    dirs: Vec<Item>,
    #[serde(default)]
    files: Vec<Item>,
    #[serde(default)]
    perms: Vec<String>,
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
            client: OnceLock::new(),
            rejected: AtomicBool::new(false),
        }
    }

    fn http(&self) -> Result<&Http, VfsError> {
        let http = self.client.get_or_init(|| {
            let secret = self.access.secret();
            let mut headers = HeaderMap::new();
            if let Some(secret) = &secret {
                let user = &self.access.connection.user;
                let text = if user.is_empty() {
                    secret.expose().to_owned()
                } else {
                    format!("{user}:{}", secret.expose())
                };
                let mut value = HeaderValue::from_bytes(text.as_bytes())
                    .map_err(|_| VfsErrorKind::AuthFailed)?;
                value.set_sensitive(true);
                headers.insert("pw", value);
            }
            let client = Client::builder()
                .default_headers(headers)
                .user_agent("FastMedia")
                .connect_timeout(CONNECT)
                .read_timeout(SILENCE)
                // The password must not follow to another server.
                .redirect(Policy::none())
                .tcp_nodelay(true)
                .build()
                .map_err(|error| {
                    tracing::error!(%error, "cannot set up HTTP");
                    VfsErrorKind::Other
                })?;
            Ok(Http {
                client,
                has_password: secret.is_some(),
            })
        });
        http.as_ref().map_err(|kind| kind.clone().into())
    }

    fn url(&self, path: &VPath, query: &str) -> String {
        let connection = &self.access.connection;
        let url = connection.url(path.as_bytes());
        let scheme = if connection.protocol == Protocol::Copypartys {
            "https"
        } else {
            "http"
        };
        let rest = url.split_once("://").map_or("", |(_, rest)| rest);
        // The user is in the password header.
        let (server, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let server = server.rsplit_once('@').map_or(server, |(_, server)| server);
        let port = if connection.port == connection.protocol.usual_port() {
            format!(":{}", connection.port)
        } else {
            String::new()
        };
        format!("{scheme}://{server}{port}{path}{query}")
    }

    /// Sends one request and turns every refusal into an error.
    async fn send(
        &self,
        http: &Http,
        method: Method,
        url: String,
        range: Option<String>,
    ) -> Result<Response, VfsError> {
        if self.rejected.load(Ordering::Relaxed) {
            return Err(VfsErrorKind::AuthFailed.into());
        }
        let mut request = http.client.request(method, url);
        if let Some(range) = range {
            request = request.header(RANGE, range);
        }
        let reply = request.send().await.map_err(failed)?;
        // It clears its cookie with the value `x` when the password is wrong.
        let cookies = reply.headers().get_all(SET_COOKIE).iter();
        let wrong = |cookie: &HeaderValue| {
            let cookie = cookie.as_bytes();
            cookie.starts_with(b"cppwd=x;") || cookie.starts_with(b"cppws=x;")
        };
        let status = reply.status();
        if http.has_password && (cookies.into_iter().any(wrong) || status == 401) {
            self.rejected.store(true, Ordering::Relaxed);
            return Err(VfsErrorKind::AuthFailed.into());
        }
        if status.is_success() {
            return Ok(reply);
        }
        Err(match status {
            StatusCode::UNAUTHORIZED => VfsErrorKind::AuthNeeded,
            StatusCode::FORBIDDEN if !http.has_password => VfsErrorKind::AuthNeeded,
            StatusCode::FORBIDDEN => VfsErrorKind::PermissionDenied,
            StatusCode::NOT_FOUND => VfsErrorKind::NotFound,
            StatusCode::RANGE_NOT_SATISFIABLE => VfsErrorKind::Changed,
            // The address of a folder without a slash at the end.
            _ if status.is_redirection() => VfsErrorKind::IsAFolder,
            StatusCode::TOO_MANY_REQUESTS => VfsErrorKind::RateLimited {
                retry_after: number(reply.headers().get(RETRY_AFTER)).map(Duration::from_secs),
            },
            _ => VfsErrorKind::ServerError(status.as_u16()),
        }
        .into())
    }

    fn entries(&self, listing: Listing, has_password: bool) -> Result<Vec<Entry>, VfsError> {
        if has_password && listing.acct.as_deref() == Some("*") {
            self.rejected.store(true, Ordering::Relaxed);
            return Err(VfsErrorKind::AuthFailed.into());
        }
        if listing.perms.is_empty() {
            return Err(if has_password {
                VfsErrorKind::PermissionDenied.into()
            } else {
                VfsErrorKind::AuthNeeded.into()
            });
        }
        let folders = listing.dirs.iter().filter_map(|item| entry(item, true));
        let files = listing.files.iter().filter_map(|item| entry(item, false));
        Ok(folders.chain(files).collect())
    }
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

/// A failure of the network. The address stays out of it.
fn failed(error: reqwest::Error) -> VfsError {
    let error = error.without_url();
    let mut cause = error.source();
    let mut bad_certificate = false;
    while let Some(inner) = cause {
        bad_certificate |= inner.to_string().contains("certificate");
        cause = inner.source();
    }
    let kind = if bad_certificate {
        // Retrying does not help, and the server is there.
        VfsErrorKind::Protocol
    } else if error.is_connect() {
        VfsErrorKind::Offline
    } else if error.is_timeout() {
        VfsErrorKind::TimedOut
    } else {
        VfsErrorKind::ConnectionLost
    };
    VfsError {
        source: Some(error.into()),
        ..kind.into()
    }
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

/// Reads at most `most` bytes after `skip`.
async fn body(mut reply: Response, mut skip: u64, most: usize) -> Result<Bytes, VfsError> {
    let mut bytes = BytesMut::new();
    while bytes.len() < most {
        let Some(mut chunk) = reply.chunk().await.map_err(failed)? else {
            break;
        };
        let drop = skip.min(chunk.len() as u64);
        skip -= drop;
        let chunk = chunk.split_off(drop as usize);
        bytes.extend_from_slice(&chunk[..chunk.len().min(most - bytes.len())]);
    }
    Ok(bytes.freeze())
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
        let work = || {
            let http = self.http()?;
            let slash = if folder.as_bytes().ends_with(b"/") {
                "?ls&dots"
            } else {
                "/?ls&dots"
            };
            let url = self.url(folder, slash);
            run(cancel, LIMIT, async {
                let reply = self.send(http, Method::GET, url, None).await?;
                let kind = reply.headers().get(CONTENT_TYPE);
                if !kind.is_some_and(|kind| kind.as_bytes().starts_with(b"application/json")) {
                    // The answer for a file is the file.
                    return Err(VfsErrorKind::NotAFolder.into());
                }
                let text = reply.bytes().await.map_err(failed)?;
                let listing = serde_json::from_slice(&text).map_err(|error| VfsError {
                    source: Some(error.into()),
                    ..VfsErrorKind::Protocol.into()
                })?;
                self.entries(listing, http.has_password)
            })
        };
        work().map_err(|error| about(self.place, folder, error))
    }

    fn stat(&self, path: &VPath, cancel: &Cancel) -> Result<Stat, VfsError> {
        let folder = Stat {
            kind: MediaKind::Folder,
            size: None,
            mtime_ns: None,
            flags: EntryFlags::empty(),
        };
        let work = || {
            let http = self.http()?;
            let url = self.url(path, "");
            run(cancel, LIMIT, async {
                let reply = match self.send(http, Method::HEAD, url, None).await {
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
        };
        work().map_err(|error| about(self.place, path, error))
    }

    fn read(
        &self,
        path: &VPath,
        known: &Version,
        offset: u64,
        len: u32,
        cancel: &Cancel,
    ) -> Result<Bytes, VfsError> {
        let work = || {
            let http = self.http()?;
            let url = self.url(path, "");
            let range = format!("bytes={offset}-{}", offset + u64::from(len) - 1);
            run(cancel, LIMIT, async {
                let reply = self.send(http, Method::GET, url, Some(range)).await?;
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
        };
        work().map_err(|error| about(self.place, path, error))
    }

    fn thumbnail(&self, path: &VPath, cancel: &Cancel) -> Result<Bytes, VfsError> {
        let work = || {
            let http = self.http()?;
            // WebP, not cropped, three times the usual size.
            let url = self.url(path, "?th=wf3");
            run(cancel, THUMB, async {
                let reply = self.send(http, Method::GET, url, None).await?;
                let kind = reply.headers().get(CONTENT_TYPE).map(HeaderValue::as_bytes);
                // An icon in SVG says that there is no thumbnail.
                if !matches!(kind, Some(b"image/webp" | b"image/jpeg" | b"image/png")) {
                    return Err(VfsErrorKind::Unsupported.into());
                }
                body(reply, 0, MOST).await
            })
        };
        work().map_err(|error| about(self.place, path, error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
