//! What every protocol over HTTP shares: the client, and failures that name their cause.

use fm_core::tune;
use std::error::Error;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use fm_config::Connection;
use fm_core::{Cause, Version, VfsError, VfsErrorKind};
use reqwest::header::{
    CONTENT_LENGTH, CONTENT_RANGE, HeaderMap, HeaderValue, LAST_MODIFIED, LOCATION,
};
use reqwest::redirect::Policy;
use reqwest::{Client, Method, RequestBuilder, Response, StatusCode};

use crate::tls::Trusted;

/// For the question whether a port speaks HTTPS or HTTP.
const PROBE: Duration = Duration::from_secs(5);
/// Read and thrown away for a server that does not know ranges.
const MOST_SKIPPED: u64 = 32 << 20;

/// One server.
pub(crate) struct Http {
    client: Client,
    /// Waits longer for an answer, for requests that take long.
    patient: Client,
    /// `host:port`, with the brackets of an IPv6 address.
    server: String,
    /// Set for HTTPS.
    trusted: Option<Arc<Trusted>>,
    /// It has sent an HTTP answer before.
    has_answered: AtomicBool,
}

impl Http {
    /// `trusted` turns HTTPS on.
    pub fn new(
        connection: &Connection,
        trusted: Option<Arc<Trusted>>,
    ) -> Result<Self, VfsErrorKind> {
        let build = |is_patient: bool| {
            let mut client = Client::builder();
            if let Some(trusted) = &trusted {
                client = client.tls_backend_preconfigured(trusted.config().map_err(|error| {
                    tracing::error!(%error, "cannot set up TLS");
                    VfsErrorKind::Other
                })?);
            }
            if !is_patient {
                // Without a single byte.
                client = client.read_timeout(tune::ANSWER_SECONDS.seconds());
            }
            client
                .user_agent("FastMedia")
                .connect_timeout(tune::CONNECT_SECONDS.seconds())
                // The password must not follow to another server.
                .redirect(Policy::none())
                .tcp_nodelay(true)
                .build()
                .map_err(|error| {
                    tracing::error!(%error, "cannot set up HTTP");
                    VfsErrorKind::Other
                })
        };
        let (client, patient) = (build(false)?, build(true)?);
        let (host, port) = (&connection.host, connection.port);
        let server = if host.contains(':') {
            format!("[{host}]:{port}")
        } else {
            format!("{host}:{port}")
        };
        Ok(Self {
            client,
            patient,
            server,
            trusted,
            has_answered: AtomicBool::new(false),
        })
    }

    /// `path` starts with a slash and is encoded already.
    pub fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.client.request(method, self.url(path))
    }

    /// The same for a request that has much to send or to do. The caller sets its limit.
    pub fn patient(&self, method: Method, path: &str) -> RequestBuilder {
        self.patient.request(method, self.url(path))
    }

    pub fn url(&self, path: &str) -> String {
        let scheme = if self.trusted.is_some() {
            "https"
        } else {
            "http"
        };
        format!("{scheme}://{}{path}", self.server)
    }

    /// Any answer of the server is good, except one that leads to another server or to HTTPS.
    pub async fn send(&self, request: RequestBuilder) -> Result<Response, VfsError> {
        match request.send().await {
            Ok(reply) => {
                self.has_answered.store(true, Ordering::Relaxed);
                match leads_away(&reply) {
                    Some(cause) => Err(cause.error(VfsErrorKind::Protocol)),
                    None => Ok(reply),
                }
            }
            Err(error) => {
                let error = failed(error);
                if Cause::of(&error) == Some(&Cause::Certificate)
                    && let Some(question) = self.trusted.as_ref().and_then(|all| all.question())
                {
                    return Err(question.into());
                }
                let is_first = !self.has_answered.load(Ordering::Relaxed);
                if is_first
                    && is_strange(&error)
                    && let Some(port) = self.other_scheme().await
                {
                    let cause = if self.trusted.is_some() {
                        Cause::NoHttps
                    } else {
                        Cause::NeedsHttps { port }
                    };
                    return Err(cause.error(VfsErrorKind::Protocol));
                }
                Err(error)
            }
        }
    }

    /// Asks the same port with HTTPS instead of HTTP, or the other way around. Sends no login, so
    /// the certificate does not matter.
    async fn other_scheme(&self) -> Option<u16> {
        let client = Client::builder()
            .timeout(PROBE)
            .redirect(Policy::none())
            .tls_danger_accept_invalid_certs(true)
            .build()
            .ok()?;
        let scheme = if self.trusted.is_some() {
            "http"
        } else {
            "https"
        };
        let url = format!("{scheme}://{}/", self.server);
        let reply = client.head(url).send().await.ok()?;
        reply.url().port_or_known_default()
    }
}

/// Whether the server may be there and speak another language. A server that waits for the rest of
/// a request over HTTP looks like nobody.
fn is_strange(error: &VfsError) -> bool {
    match Cause::of(error) {
        Some(cause) => matches!(cause, Cause::NoAnswer | Cause::Tls | Cause::NotHttp),
        None => error.kind == VfsErrorKind::ConnectionLost,
    }
}

/// A redirect that the user has to know about. One within the server is none.
fn leads_away(reply: &Response) -> Option<Cause> {
    if !reply.status().is_redirection() {
        return None;
    }
    let from = reply.url();
    let to = reply.headers().get(LOCATION)?.to_str().ok()?;
    let to = from.join(to).ok()?;
    let port = to.port_or_known_default();
    if to.host_str() != from.host_str() {
        return Some(Cause::Elsewhere(to.host_str()?.to_owned()));
    }
    if from.scheme() == "http" && to.scheme() == "https" {
        return Some(Cause::NeedsHttps { port: port? });
    }
    if port == from.port_or_known_default() {
        return None;
    }
    Some(Cause::Elsewhere(format!("{}:{}", to.host_str()?, port?)))
}

/// What the layers below have said about a failure.
#[derive(Default)]
struct Report {
    text: String,
    io: Option<io::ErrorKind>,
}

impl Report {
    fn add(&mut self, error: &(dyn Error + 'static)) {
        self.text.push_str(&error.to_string());
        self.text.push('\n');
        if let Some(error) = error.downcast_ref::<io::Error>() {
            self.io = Some(error.kind());
            // Its `source` leaves out the error inside.
            if let Some(inner) = error.get_ref() {
                return self.add(inner);
            }
        }
        if let Some(inner) = error.source() {
            self.add(inner);
        }
    }

    fn has(&self, words: &[&str]) -> bool {
        words.iter().any(|word| self.text.contains(word))
    }
}

/// A failure of the network. The library's words go to the log, without the address.
pub(crate) fn failed(error: reqwest::Error) -> VfsError {
    let error = error.without_url();
    let mut report = Report::default();
    report.add(&error);
    tracing::debug!(reason = ?report.text, "a request has failed");
    let (kind, cause) = sort_out(&report, &error);
    match cause {
        Some(cause) => cause.error(kind),
        None => VfsError {
            source: Some(error.into()),
            ..kind.into()
        },
    }
}

fn sort_out(report: &Report, error: &reqwest::Error) -> (VfsErrorKind, Option<Cause>) {
    use io::ErrorKind as Io;
    // Repeating these does not help, and the server is there.
    let answered = |cause| (VfsErrorKind::Protocol, Some(cause));
    let offline = |cause| (VfsErrorKind::Offline, Some(cause));
    if error.is_builder() {
        // No address can be made of it.
        offline(Cause::NameNotFound)
    } else if report.has(&["invalid peer certificate"]) {
        answered(Cause::Certificate)
    } else if report.has(&["InvalidContentType"]) {
        answered(Cause::NoHttps)
    } else if report.has(&["fatal alert", "peer is incompatible", "peer misbehaved"]) {
        answered(Cause::Tls)
    } else if report.has(&["dns error"]) {
        offline(Cause::NameNotFound)
    } else if error.is_connect() {
        match report.io {
            _ if error.is_timeout() => offline(Cause::NoAnswer),
            Some(Io::ConnectionRefused) => offline(Cause::Refused),
            Some(Io::TimedOut) => offline(Cause::NoAnswer),
            // The connection was there, and broke in the middle of the handshake.
            Some(Io::UnexpectedEof | Io::ConnectionReset | Io::ConnectionAborted) => {
                answered(Cause::Tls)
            }
            _ => offline(Cause::Unreachable),
        }
    } else if error.is_timeout() {
        (VfsErrorKind::TimedOut, None)
    } else if report.has(&["invalid HTTP", "unexpected message"]) {
        answered(Cause::NotHttp)
    } else {
        (VfsErrorKind::ConnectionLost, None)
    }
}

/// Reads at most `most` bytes after `skip`.
pub(crate) async fn body(
    mut reply: Response,
    mut skip: u64,
    most: usize,
) -> Result<Bytes, VfsError> {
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

/// The answer to a request for `len` bytes from `offset` on. `Changed` when the file is another one
/// than `known`.
pub(crate) async fn ranged(
    reply: Response,
    known: &Version,
    offset: u64,
    len: usize,
) -> Result<Bytes, VfsError> {
    let headers = reply.headers();
    let date = modified(headers);
    let is_part = reply.status() == StatusCode::PARTIAL_CONTENT;
    let total = if is_part {
        let range = headers.get(CONTENT_RANGE).and_then(|r| r.to_str().ok());
        range.and_then(|range| range.rsplit_once('/')?.1.parse().ok())
    } else {
        number(headers.get(CONTENT_LENGTH))
    };
    let differs = |new, old| matches!((new, old), (Some(new), Some(old)) if new != old);
    if known.size.zip(total).is_some_and(|(old, new)| old != new) || differs(date, known.mtime_ns) {
        return Err(VfsErrorKind::Changed.into());
    }
    // A server that ignores ranges sends the whole file, and would do so for every part of a film.
    let skip = if is_part { 0 } else { offset };
    if skip > MOST_SKIPPED {
        return Err(VfsErrorKind::Unsupported.into());
    }
    body(reply, skip, len).await
}

/// 32 random digits.
pub(crate) fn random_name() -> Result<String, VfsError> {
    let mut bytes = [0; 16];
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    let filled = provider.secure_random.fill(&mut bytes);
    filled.map_err(|_| VfsErrorKind::Other)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

pub(crate) fn number(value: Option<&HeaderValue>) -> Option<u64> {
    value?.to_str().ok()?.trim().parse().ok()
}

/// Seconds since 1970 of `Sun, 06 Nov 1994 08:49:37 GMT`, the form that HTTP servers send.
pub(crate) fn seconds(date: &str) -> Option<i64> {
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

pub(crate) fn modified(headers: &HeaderMap) -> Option<i64> {
    let date = headers.get(LAST_MODIFIED)?.to_str().ok()?;
    seconds(date)?.checked_mul(1_000_000_000)
}
