//! S3 and the services that speak it: Amazon, Cloudflare R2, Backblaze B2, Wasabi, MinIO.
//!
//! The first part of a path is the bucket, so the root is the list of buckets. There are no
//! folders on such a server: the parts of a key up to each `/` look like some.

mod sign;
mod write;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use fm_config::{Protocol, s3_region};
use fm_core::{
    Cancel, Cause, EntryFlags, MediaKind, PlaceId, VPath, Version, VfsError, VfsErrorKind, tune,
};
use fm_vfs::{Caps, Entry, Name, Remote, RemoteWrite, Stat, Tuning};
use reqwest::header::{CONTENT_LENGTH, DATE, HeaderValue, RETRY_AFTER};
use reqwest::{Method, Response, StatusCode};

use crate::access::{Access, Secret};
use crate::http::{Http, body, modified, number, ranged, seconds};
use crate::runtime::{about, run};
use crate::tls::Trusted;
use crate::xml::{self, Node};

/// A page of a listing has a thousand keys of at most a kilobyte each.
const PAGE: usize = 32 << 20;
/// Services refuse a request with a date that is further away.
const SKEW: i64 = 15 * 60;

/// For one whole request.
fn limit() -> Duration {
    6 * tune::ANSWER_SECONDS.seconds()
}

pub(crate) struct S3 {
    place: PlaceId,
    access: Access,
    session: OnceLock<Result<Session, VfsErrorKind>>,
    rejected: AtomicBool,
    /// The parts of uploads that this program has begun, by bucket and key.
    uploads: Mutex<HashMap<(String, String), String>>,
}

struct Session {
    http: Arc<Http>,
    trusted: Option<Arc<Trusted>>,
    secret: Option<Secret>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// Buckets with a host name of their own, and those of other regions.
    hosts: HashMap<String, Arc<Http>>,
    /// Of the buckets that are not in the region of the connection.
    regions: HashMap<String, String>,
    /// Seconds that the server is ahead of this computer.
    skew: i64,
}

/// One request.
struct Ask<'a> {
    method: Method,
    /// Empty for the service itself.
    bucket: &'a str,
    /// Empty for the bucket itself.
    key: &'a str,
    /// In the order of the names.
    query: &'a [(&'a str, String)],
    /// Names in small letters.
    headers: &'a [(&'a str, String)],
    body: Bytes,
    limit: Duration,
}

impl<'a> Ask<'a> {
    fn new(method: Method, bucket: &'a str, key: &'a str) -> Self {
        Self {
            method,
            bucket,
            key,
            query: &[],
            headers: &[],
            body: Bytes::new(),
            limit: limit(),
        }
    }
}

/// The bucket and the key. Both are empty for the root.
fn split(path: &VPath) -> Result<(&str, &str), VfsError> {
    let path = std::str::from_utf8(path.as_bytes()).map_err(|_| VfsErrorKind::NameNotAllowed)?;
    let path = path.trim_matches('/');
    // An address cannot have these as names.
    if path.split('/').any(|part| matches!(part, "." | "..")) {
        return Err(VfsErrorKind::NameNotAllowed.into());
    }
    Ok(path.split_once('/').unwrap_or((path, "")))
}

/// Whether the name can be the first part of a host name that has a certificate.
fn is_label(bucket: &str) -> bool {
    let good = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';
    (3..=63).contains(&bucket.len())
        && bucket.bytes().all(good)
        && !bucket.starts_with('-')
        && !bucket.ends_with('-')
}

const FOLDER: Stat = Stat {
    kind: MediaKind::Folder,
    size: None,
    mtime_ns: None,
    flags: EntryFlags::empty(),
};

fn folder(name: &str) -> Stat {
    let mut stat = FOLDER;
    stat.flags.set(EntryFlags::HIDDEN, name.starts_with('.'));
    stat
}

fn file(name: &str, size: Option<u64>, seconds: Option<i64>) -> Stat {
    let mut flags = EntryFlags::empty();
    flags.set(EntryFlags::HIDDEN, name.starts_with('.'));
    Stat {
        kind: MediaKind::from_name(name),
        size,
        mtime_ns: seconds.and_then(|seconds| seconds.checked_mul(1_000_000_000)),
        flags,
    }
}

/// What the server has said about a refusal.
struct Refusal {
    status: StatusCode,
    code: String,
    region: Option<String>,
    date: Option<i64>,
    retry_after: Option<Duration>,
}

impl Refusal {
    async fn read(reply: Response) -> Self {
        let headers = reply.headers();
        let text = |value: Option<&HeaderValue>| Some(value?.to_str().ok()?.to_owned());
        let region = text(headers.get("x-amz-bucket-region"));
        let date = text(headers.get(DATE)).and_then(|date| seconds(&date));
        let retry_after = number(headers.get(RETRY_AFTER)).map(Duration::from_secs);
        let status = reply.status();
        let page = body(reply, 0, 64 << 10).await.unwrap_or_default();
        let page = std::str::from_utf8(&page).ok().and_then(xml::parse);
        let page = page.filter(|page| page.name == "Error");
        let of = |name: &str| Some(page.as_ref()?.text_of(name)?.to_owned());
        Self {
            status,
            code: of("Code").unwrap_or_default(),
            region: region.or_else(|| of("Region")),
            date,
            retry_after,
        }
    }

    /// `has_key` says whether the request came with a login, and `is_root` that it asked for the
    /// list of buckets.
    fn error(self, has_key: bool, is_root: bool) -> VfsError {
        tracing::debug!(status = %self.status, code = ?self.code, "S3 refuses");
        let auth = VfsErrorKind::AuthFailed;
        match &*self.code {
            "InvalidAccessKeyId" => Cause::WrongAccessKey.error(auth),
            "SignatureDoesNotMatch" => Cause::WrongSecretKey.error(auth),
            "InvalidToken" | "ExpiredToken" | "Unauthorized" => auth.into(),
            "AuthorizationHeaderMalformed"
            | "PermanentRedirect"
            | "TemporaryRedirect"
            | "InvalidRegionName"
            | "IllegalLocationConstraintException" => {
                Cause::WrongRegion.error(VfsErrorKind::Protocol)
            }
            "RequestTimeTooSkewed" => Cause::WrongClock.error(VfsErrorKind::Protocol),
            "NoSuchBucket" => Cause::NoBucket.error(VfsErrorKind::NotFound),
            "InvalidBucketName" => Cause::NoBucket.error(VfsErrorKind::NameNotAllowed),
            "NoSuchKey" | "NoSuchUpload" => VfsErrorKind::NotFound.into(),
            "InvalidRange" => VfsErrorKind::Changed.into(),
            "PreconditionFailed" => VfsErrorKind::AlreadyExists.into(),
            "NotImplemented" => VfsErrorKind::Unsupported.into(),
            "KeyTooLongError" => VfsErrorKind::NameNotAllowed.into(),
            "SlowDown" | "ServiceUnavailable" | "TooManyRequests" => VfsErrorKind::RateLimited {
                retry_after: self.retry_after,
            }
            .into(),
            "AccessDenied" | "" if self.status == StatusCode::FORBIDDEN => {
                if !has_key {
                    VfsErrorKind::AuthNeeded.into()
                } else if is_root {
                    Cause::BucketNeeded.error(VfsErrorKind::PermissionDenied)
                } else {
                    VfsErrorKind::PermissionDenied.into()
                }
            }
            _ => match self.status {
                StatusCode::NOT_FOUND => VfsErrorKind::NotFound.into(),
                StatusCode::UNAUTHORIZED => auth.into(),
                StatusCode::RANGE_NOT_SATISFIABLE => VfsErrorKind::Changed.into(),
                StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => {
                    VfsErrorKind::RateLimited {
                        retry_after: self.retry_after,
                    }
                    .into()
                }
                status => VfsErrorKind::ServerError(status.as_u16()).into(),
            },
        }
    }
}

impl Session {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl S3 {
    pub fn new(place: PlaceId, access: Access) -> Self {
        Self {
            place,
            access,
            session: OnceLock::new(),
            rejected: AtomicBool::new(false),
            uploads: Mutex::default(),
        }
    }

    fn is_secure(&self) -> bool {
        self.access.connection.protocol == Protocol::S3s
    }

    fn option(&self, name: &str) -> &str {
        let options = &self.access.connection.options;
        options.get(name).map_or("", String::as_str)
    }

    fn session(&self) -> Result<&Session, VfsError> {
        let session = self.session.get_or_init(|| {
            let connection = &self.access.connection;
            let trusted = self.is_secure().then(|| {
                let approved = self.access.fingerprint();
                Trusted::new(&connection.host, connection.port, approved)
            });
            Ok(Session {
                http: Arc::new(Http::new(connection, trusted.clone())?),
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
        limit: Duration,
        work: impl AsyncFn(&Session) -> Result<T, VfsError>,
    ) -> Result<T, VfsError> {
        let result = self.session().and_then(|session| {
            let work = || run(cancel, limit, work(session));
            match &session.trusted {
                Some(trusted) => trusted.with(&self.access, cancel, work),
                None => work(),
            }
        });
        result.map_err(|error| about(self.place, path, error))
    }

    /// Where a bucket is: the client for its host, the name of that host, and the beginning of
    /// each path.
    fn way(
        &self,
        session: &Session,
        bucket: &str,
        region: &str,
    ) -> Result<(Arc<Http>, String, String), VfsError> {
        let connection = &self.access.connection;
        let is_amazon = self.option("provider") == "aws";
        let mut host = if is_amazon {
            format!("s3.{region}.amazonaws.com")
        } else {
            connection.host.clone()
        };
        let is_address = host.parse::<std::net::IpAddr>().is_ok();
        let has_own = is_amazon || !self.option("bucket_host").is_empty();
        let mut start = String::new();
        if has_own && !is_address && is_label(bucket) {
            host = format!("{bucket}.{host}");
        } else if !bucket.is_empty() {
            start = format!("/{}", sign::encode(bucket, false));
        }
        let http = if host == connection.host {
            Arc::clone(&session.http)
        } else {
            let mut state = session.state();
            match state.hosts.get(&host) {
                Some(http) => Arc::clone(http),
                None => {
                    let mut other = connection.clone();
                    other.host.clone_from(&host);
                    let trusted = self
                        .is_secure()
                        .then(|| Trusted::new(&host, connection.port, None));
                    let http = Arc::new(Http::new(&other, trusted)?);
                    state.hosts.insert(host.clone(), Arc::clone(&http));
                    http
                }
            }
        };
        // As the HTTP library writes it, because the signature covers it.
        if host.contains(':') {
            host = format!("[{host}]");
        }
        let usual = if self.is_secure() { 443 } else { 80 };
        if connection.port != usual {
            host = format!("{host}:{}", connection.port);
        }
        Ok((http, host, start))
    }

    /// Sends a request. What the server says about its clock and the region of the bucket is used
    /// for a second try.
    async fn send(&self, session: &Session, ask: &Ask<'_>) -> Result<Response, VfsError> {
        if self.rejected.load(Ordering::Relaxed) {
            return Err(VfsErrorKind::AuthFailed.into());
        }
        let usual = s3_region(&self.access.connection.options);
        let user = &self.access.connection.user;
        let secret = session.secret.as_ref().filter(|_| !user.is_empty());
        if secret.is_none() && !user.is_empty() {
            return Err(VfsErrorKind::AuthNeeded.into());
        }
        let (mut has_moved, mut has_skew) = (false, false);
        loop {
            let (region, skew) = {
                let state = session.state();
                let region = state.regions.get(ask.bucket).cloned();
                (region.unwrap_or_else(|| usual.to_owned()), state.skew)
            };
            let (http, host, start) = self.way(session, ask.bucket, &region)?;
            let path = format!("{start}/{}", sign::encode(ask.key, true));
            let query: Vec<String> = ask
                .query
                .iter()
                .map(|(name, value)| format!("{name}={}", sign::encode(value, false)))
                .collect();
            let query = query.join("&");
            let body_hash = sign::hash(&ask.body);
            let date = sign::now(skew);
            let mut headers = ask.headers.to_vec();
            headers.push(("host", host));
            headers.push(("x-amz-content-sha256", body_hash.clone()));
            headers.push(("x-amz-date", date.clone()));
            headers.sort_by_key(|(name, _)| *name);
            let url = if query.is_empty() {
                path.clone()
            } else {
                format!("{path}?{query}")
            };
            let mut request = http.patient(ask.method.clone(), &url).timeout(ask.limit);
            for (name, value) in headers.iter().filter(|(name, _)| *name != "host") {
                request = request.header(*name, value);
            }
            if let Some(secret) = secret {
                let signed = sign::Signed {
                    method: ask.method.as_str(),
                    path: &path,
                    query: &query,
                    headers: &headers,
                    body_hash: &body_hash,
                    date: &date,
                    region: &region,
                };
                let answer = sign::sign(&signed, user, secret.expose());
                let answer = HeaderValue::from_str(&answer);
                let mut answer = answer.map_err(|_| VfsErrorKind::AuthFailed)?;
                answer.set_sensitive(true);
                request = request.header(reqwest::header::AUTHORIZATION, answer);
            }
            if !ask.body.is_empty() {
                request = request.body(ask.body.clone());
            } else if ask.method == Method::PUT || ask.method == Method::POST {
                request = request.header(CONTENT_LENGTH, 0);
            }
            let reply = http.send(request).await?;
            if reply.status().is_success() {
                return Ok(reply);
            }
            let refusal = Refusal::read(reply).await;
            let other = refusal.region.as_ref().filter(|other| **other != region);
            if let Some(other) = other.filter(|_| !has_moved && !ask.bucket.is_empty()) {
                tracing::debug!(from = %region, to = %other, "the bucket is in another region");
                let bucket = ask.bucket.to_owned();
                session.state().regions.insert(bucket, other.clone());
                has_moved = true;
                continue;
            }
            // A HEAD request is refused without a reason.
            let is_late = refusal.code == "RequestTimeTooSkewed" || refusal.code.is_empty();
            if is_late
                && !has_skew
                && refusal.status == StatusCode::FORBIDDEN
                && let Some(theirs) = refusal.date
            {
                let own = SystemTime::now().duration_since(UNIX_EPOCH);
                let own = own.map_or(0, |own| own.as_secs() as i64);
                if (theirs - own - skew).abs() > SKEW / 2 {
                    tracing::warn!(seconds = theirs - own, "the clocks do not agree");
                    session.state().skew = theirs - own;
                    has_skew = true;
                    continue;
                }
            }
            let is_root = ask.bucket.is_empty();
            let error = refusal.error(secret.is_some(), is_root);
            if error.kind == VfsErrorKind::AuthFailed {
                self.rejected.store(true, Ordering::Relaxed);
            }
            return Err(error);
        }
    }

    /// The same for an answer in XML.
    async fn ask(&self, session: &Session, ask: &Ask<'_>) -> Result<Node, VfsError> {
        let reply = self.send(session, ask).await?;
        let text = body(reply, 0, PAGE).await?;
        let root = std::str::from_utf8(&text).ok().and_then(xml::parse);
        let root = root.ok_or_else(|| Cause::NotS3.error(VfsErrorKind::Protocol))?;
        if root.name == "Error" {
            // Work that takes long begins its answer before it knows the end.
            let refusal = Refusal {
                status: StatusCode::INTERNAL_SERVER_ERROR,
                code: root.text_of("Code").unwrap_or_default().to_owned(),
                region: None,
                date: None,
                retry_after: None,
            };
            return Err(refusal.error(true, false));
        }
        Ok(root)
    }

    /// Everything that begins with `prefix`, page by page. With `is_flat` the keys below folders
    /// come one by one. Stops when `each` says so.
    async fn pages(
        &self,
        session: &Session,
        (bucket, prefix): (&str, &str),
        is_flat: bool,
        most: u32,
        mut each: impl FnMut(&Node) -> bool,
    ) -> Result<(), VfsError> {
        let mut next: Option<String> = None;
        loop {
            let mut query = Vec::with_capacity(5);
            if let Some(next) = next.take() {
                query.push(("continuation-token", next));
            }
            if !is_flat {
                query.push(("delimiter", "/".to_owned()));
            }
            query.push(("list-type", "2".to_owned()));
            query.push(("max-keys", most.to_string()));
            query.push(("prefix", prefix.to_owned()));
            let ask = Ask {
                query: &query,
                ..Ask::new(Method::GET, bucket, "")
            };
            let page = self.ask(session, &ask).await?;
            if page.name != "ListBucketResult" {
                return Err(Cause::NotS3.error(VfsErrorKind::Protocol));
            }
            let goes_on = each(&page) && page.text_of("IsTruncated") == Some("true");
            next = page.text_of("NextContinuationToken").map(str::to_owned);
            if !goes_on || next.as_ref().is_none_or(String::is_empty) {
                return Ok(());
            }
        }
    }

    /// Whether anything is below this folder. `key` has no slash at its end.
    async fn is_folder(
        &self,
        session: &Session,
        bucket: &str,
        key: &str,
    ) -> Result<bool, VfsError> {
        let prefix = prefix(key);
        let mut is_there = key.is_empty();
        let at = (bucket, &*prefix);
        self.pages(session, at, true, 1, |page| {
            is_there |= page.child("Contents").is_some();
            false
        })
        .await?;
        Ok(is_there)
    }

    async fn look(&self, session: &Session, bucket: &str, key: &str) -> Result<Stat, VfsError> {
        if bucket.is_empty() {
            self.buckets(session).await?;
            return Ok(FOLDER);
        }
        if !key.is_empty() {
            let head = Ask::new(Method::HEAD, bucket, key);
            match self.send(session, &head).await {
                Ok(reply) => {
                    let headers = reply.headers();
                    let name = key.rsplit('/').next().unwrap_or_default();
                    let mut stat = file(name, number(headers.get(CONTENT_LENGTH)), None);
                    stat.mtime_ns = modified(headers);
                    // SeaweedFS answers like this for a folder with a mark, too.
                    if stat.size.unwrap_or(0) == 0 && self.is_folder(session, bucket, key).await? {
                        return Ok(folder(name));
                    }
                    return Ok(stat);
                }
                Err(error) if error.kind == VfsErrorKind::NotFound => {}
                // The answer says no reason, and the next request does.
                Err(error) if error.kind == VfsErrorKind::PermissionDenied => {}
                Err(error) => return Err(error),
            }
        }
        if self.is_folder(session, bucket, key).await? {
            let name = key.rsplit('/').next().unwrap_or_default();
            return Ok(folder(name));
        }
        Err(VfsErrorKind::NotFound.into())
    }

    async fn buckets(&self, session: &Session) -> Result<Vec<Entry>, VfsError> {
        let ask = Ask::new(Method::GET, "", "");
        let root = self.ask(session, &ask).await?;
        if root.name != "ListAllMyBucketsResult" {
            return Err(Cause::NotS3.error(VfsErrorKind::Protocol));
        }
        let all = root.child("Buckets").into_iter();
        let all = all.flat_map(|buckets| buckets.all("Bucket"));
        Ok(all
            .filter_map(|bucket| bucket.text_of("Name"))
            .map(|name| Entry {
                name: Name::Text(name.to_owned()),
                stat: FOLDER,
            })
            .collect())
    }

    async fn entries(
        &self,
        session: &Session,
        bucket: &str,
        key: &str,
    ) -> Result<Vec<Entry>, VfsError> {
        if bucket.is_empty() {
            return self.buckets(session).await;
        }
        let prefix = prefix(key);
        let mut entries = Vec::new();
        let mut is_there = key.is_empty();
        self.pages(session, (bucket, &prefix), false, 1_000, |page| {
            let own = |key: Option<&str>| Some(key?.strip_prefix(&*prefix)?.to_owned());
            for part in page.all("CommonPrefixes") {
                is_there = true;
                let name = own(part.text_of("Prefix"));
                let name = name.map(|name| name.trim_end_matches('/').to_owned());
                if let Some(name) = name.filter(|name| is_name(name)) {
                    entries.push(Entry {
                        stat: folder(&name),
                        name: Name::Text(name),
                    });
                }
            }
            for part in page.all("Contents") {
                is_there = true;
                // The folder itself can be there as an empty file.
                let Some(name) = own(part.text_of("Key")).filter(|name| is_name(name)) else {
                    continue;
                };
                let size = part.text_of("Size").and_then(|size| size.parse().ok());
                let date = part.text_of("LastModified").and_then(sign::seconds);
                entries.push(Entry {
                    stat: file(&name, size, date),
                    name: Name::Text(name),
                });
            }
            true
        })
        .await?;
        if is_there {
            Ok(entries)
        } else {
            Err(VfsErrorKind::NotFound.into())
        }
    }
}

fn prefix(key: &str) -> String {
    if key.is_empty() {
        String::new()
    } else {
        format!("{key}/")
    }
}

fn is_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && !name.contains(['/', '\0'])
}

impl Remote for S3 {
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
            reopen_cost: 1 << 20,
            max_range: 8 << 20,
        }
    }

    fn list(&self, folder: &VPath, cancel: &Cancel) -> Result<Vec<Entry>, VfsError> {
        let (bucket, key) = split(folder)?;
        // A folder with a hundred thousand files has a hundred pages.
        self.with(folder, cancel, 20 * limit(), async |session| {
            self.entries(session, bucket, key).await
        })
    }

    fn stat(&self, path: &VPath, cancel: &Cancel) -> Result<Stat, VfsError> {
        let (bucket, key) = split(path)?;
        self.with(path, cancel, 2 * limit(), async |session| {
            self.look(session, bucket, key).await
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
        let (bucket, key) = split(path)?;
        let range = format!("bytes={offset}-{}", offset + u64::from(len) - 1);
        let headers = [("range", range)];
        self.with(path, cancel, limit(), async |session| {
            let ask = Ask {
                headers: &headers,
                ..Ask::new(Method::GET, bucket, key)
            };
            let reply = self.send(session, &ask).await?;
            ranged(reply, known, offset, len as usize).await
        })
    }

    fn writer(&self) -> Option<&dyn RemoteWrite> {
        Some(self)
    }
}
