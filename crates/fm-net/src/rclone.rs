//! The remotes of the user's own rclone, for the services that we do not speak with ourselves. The
//! first folder of the place has one folder for each of them.

mod child;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use fm_config::{Connection, Protocol, Settings};
use fm_core::{
    Cancel, Cause, EntryFlags, MediaKind, PlaceId, VPath, Version, VfsError, VfsErrorKind, tune,
};
use fm_vfs::{Caps, Entry, Name, Remote, RemoteWrite, Stat, Tuning, Upload};
use reqwest::header::{CONTENT_TYPE, RANGE};
use reqwest::{Method, Response, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};

use self::child::Running;
use crate::access::Access;
use crate::clock;
use crate::http::{Http, body, random_name, ranged};
use crate::runtime::{about, part, run};
use crate::sending;

const USER: &str = "fastmedia";
/// The largest listing.
const LISTING: usize = 128 << 20;
const PAGE: usize = 64 << 10;

/// The service behind it can be slow, and rclone tries again by itself.
fn limit() -> Duration {
    12 * tune::ANSWER_SECONDS.seconds()
}

pub(crate) struct Rclone {
    place: PlaceId,
    access: Access,
    session: Mutex<Option<Session>>,
}

struct Session {
    line: Arc<Line>,
    running: Running,
}

struct Line {
    http: Http,
    password: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Item {
    name: String,
    /// -1 when the service does not say.
    #[serde(default)]
    size: i64,
    #[serde(default)]
    mod_time: String,
    #[serde(default)]
    is_dir: bool,
}

/// `2025-01-02T03:04:05.123+01:00` in whole seconds since 1970, as the header of a file has it.
fn seconds(date: &str) -> Option<i64> {
    let (day, time) = date.split_once('T')?;
    let mut parts = day.splitn(3, '-').chain(time.get(..8)?.splitn(3, ':'));
    let mut number = || parts.next()?.parse::<i64>().ok();
    let date = [
        number()?,
        number()?,
        number()?,
        number()?,
        number()?,
        number()?,
    ];
    let zone = time
        .get(8..)?
        .trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let ahead = match zone.split_at_checked(1) {
        Some((sign @ ("+" | "-"), zone)) => {
            let (hours, minutes) = zone.split_once(':')?;
            let ahead = hours.parse::<i64>().ok()? * 3_600 + minutes.parse::<i64>().ok()? * 60;
            if sign == "-" { -ahead } else { ahead }
        }
        _ => 0,
    };
    Some(clock::seconds(date) - ahead)
}

impl Item {
    fn stat(&self) -> Stat {
        let mut flags = EntryFlags::empty();
        flags.set(EntryFlags::HIDDEN, self.name.starts_with('.'));
        Stat {
            kind: if self.is_dir {
                MediaKind::Folder
            } else {
                MediaKind::from_name(&self.name)
            },
            size: u64::try_from(self.size).ok().filter(|_| !self.is_dir),
            // Folders of services without dates get the one of the listing.
            mtime_ns: seconds(&self.mod_time)
                .filter(|_| !self.is_dir)
                .and_then(|seconds| seconds.checked_mul(1_000_000_000)),
            flags,
        }
    }
}

const FOLDER: Stat = Stat {
    kind: MediaKind::Folder,
    size: None,
    mtime_ns: None,
    flags: EntryFlags::empty(),
};

/// The remote with its colon, and the path in it. `None` for the folder with all of them.
fn split(path: &VPath) -> Result<Option<(String, String)>, VfsError> {
    let path = std::str::from_utf8(path.as_bytes());
    let path = path.map_err(|_| VfsErrorKind::NameNotAllowed)?;
    let path = path.trim_matches('/');
    if path.is_empty() {
        return Ok(None);
    }
    let (remote, rest) = path.split_once('/').unwrap_or((path, ""));
    // A colon would make other settings or a whole other remote of it.
    if remote.contains([':', ',']) {
        return Err(VfsErrorKind::NameNotAllowed.into());
    }
    Ok(Some((format!("{remote}:"), rest.to_owned())))
}

/// For a change, which needs a remote and something in it.
fn inside(path: &VPath) -> Result<(String, String), VfsError> {
    let found = split(path)?.filter(|(_, path)| !path.is_empty());
    found.ok_or_else(|| VfsErrorKind::PermissionDenied.into())
}

impl Rclone {
    pub fn new(place: PlaceId, access: Access) -> Self {
        Self {
            place,
            access,
            session: Mutex::default(),
        }
    }

    /// The program, started when it does not run.
    fn line(&self, cancel: &Cancel) -> Result<Arc<Line>, VfsError> {
        let session = self.session.lock();
        let mut session = session.unwrap_or_else(PoisonError::into_inner);
        if let Some(session) = &mut *session
            && session.running.is_there()
        {
            return Ok(Arc::clone(&session.line));
        }
        *session = None;
        let password = random_name()?;
        let (settings, _) = Settings::load(self.access.paths());
        let program = Some(settings.text("remote.rclone_path")).filter(|path| !path.is_empty());
        let login = (USER, &*password);
        let secret = self.access.secret();
        let program = program.map(Into::into);
        let running = Running::start(program, login, secret.as_ref(), cancel)?;
        let mut here = Connection::new(Protocol::Webdav, "127.0.0.1");
        here.port = running.port;
        let line = Arc::new(Line {
            http: Http::new(&here, None)?,
            password,
        });
        let new = session.insert(Session { line, running });
        Ok(Arc::clone(&new.line))
    }

    fn with<T>(
        &self,
        path: &VPath,
        cancel: &Cancel,
        limit: Duration,
        work: impl AsyncFn(&Line) -> Result<T, VfsError>,
    ) -> Result<T, VfsError> {
        let line = self.line(cancel);
        let result = line.and_then(|line| run(cancel, limit, work(&line)));
        result.map_err(|error| about(self.place, path, error))
    }

    /// One change.
    fn order(
        &self,
        path: &VPath,
        name: &'static str,
        wish: impl Fn() -> Result<Value, VfsError>,
        cancel: &Cancel,
    ) -> Result<(), VfsError> {
        // A folder can have many files, which most services take one by one.
        self.with(path, cancel, 30 * limit(), async |line| {
            line.ask(name, wish()?).await.map(drop)
        })
    }

    fn is_free(&self, path: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        match self.stat(path, cancel) {
            Ok(_) => Err(about(self.place, path, VfsErrorKind::AlreadyExists.into())),
            Err(error) if error.kind == VfsErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn move_file(&self, from: &VPath, to: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        self.order(from, "operations/movefile", || pair(from, to), cancel)
    }
}

/// For an address, with the slashes.
fn encoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(char::from(byte));
            }
            _ => {
                // Writing to a text cannot fail.
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn target(path: &VPath) -> Result<Value, VfsError> {
    let (remote, path) = inside(path)?;
    Ok(json!({ "fs": remote, "remote": path }))
}

fn pair(from: &VPath, to: &VPath) -> Result<Value, VfsError> {
    let ((from, from_path), (to, to_path)) = (inside(from)?, inside(to)?);
    Ok(json!({ "srcFs": from, "srcRemote": from_path, "dstFs": to, "dstRemote": to_path }))
}

impl Line {
    async fn ask(&self, name: &str, wish: Value) -> Result<Bytes, VfsError> {
        let request = self.http.patient(Method::POST, &format!("/{name}"));
        let request = request
            .basic_auth(USER, Some(&self.password))
            .header(CONTENT_TYPE, "application/json")
            .body(wish.to_string());
        let reply = refused(self.http.send(request).await?).await?;
        body(reply, 0, LISTING).await
    }
}

/// Its answers have the words of the service in them.
async fn refused(reply: Response) -> Result<Response, VfsError> {
    #[derive(Deserialize)]
    struct Answer {
        error: String,
    }
    const LONGEST: usize = 200;
    let status = reply.status();
    if status.is_success() {
        return Ok(reply);
    }
    if status == StatusCode::RANGE_NOT_SATISFIABLE {
        return Err(VfsErrorKind::Changed.into());
    }
    let page = body(reply, 0, PAGE).await.unwrap_or_default();
    let said = serde_json::from_slice::<Answer>(&page).map(|answer| answer.error);
    let said = said.unwrap_or_default();
    let text = said.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| text.contains(word));
    Err(if status == StatusCode::NOT_FOUND || has(&["not found"]) {
        VfsErrorKind::NotFound.into()
    } else if has(&["decrypt configuration", "config password"]) {
        VfsErrorKind::AuthNeeded.into()
    } else if has(&[
        "permission denied",
        "access denied",
        "accessdenied",
        "forbidden",
    ]) {
        VfsErrorKind::PermissionDenied.into()
    } else if has(&["no space", "quota", "insufficient storage"]) {
        VfsErrorKind::NoSpace.into()
    } else if said.is_empty() {
        VfsErrorKind::ServerError(status.as_u16()).into()
    } else {
        let said = said.lines().next().unwrap_or_default();
        Cause::Said(said.chars().take(LONGEST).collect()).error(VfsErrorKind::Other)
    })
}

fn wrong<E>(_: E) -> VfsError {
    VfsErrorKind::Protocol.into()
}

impl Remote for Rclone {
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

    /// Each request is a new one for the service too.
    fn tuning(&self) -> Tuning {
        Tuning {
            reopen_cost: 1 << 20,
            max_range: 8 << 20,
        }
    }

    fn list(&self, folder: &VPath, cancel: &Cancel) -> Result<Vec<Entry>, VfsError> {
        #[derive(Deserialize)]
        struct Remotes {
            // Without any it is `null`.
            remotes: Option<Vec<String>>,
        }
        #[derive(Deserialize)]
        struct Files {
            list: Option<Vec<Item>>,
        }
        self.with(folder, cancel, limit(), async |line| {
            let Some((remote, path)) = split(folder)? else {
                let answer = line.ask("config/listremotes", json!({})).await?;
                let all: Remotes = serde_json::from_slice(&answer).map_err(wrong)?;
                let all = all.remotes.unwrap_or_default().into_iter();
                return Ok(all
                    .map(|name| Entry {
                        name: Name::Text(name.trim_end_matches(':').into()),
                        stat: FOLDER,
                    })
                    .collect());
            };
            let wish = json!({ "fs": remote, "remote": path, "opt": { "noMimeType": true } });
            let answer = line.ask("operations/list", wish).await?;
            let all: Files = serde_json::from_slice(&answer).map_err(wrong)?;
            let all = all.list.unwrap_or_default().into_iter();
            Ok(all
                .filter(|item| !item.name.is_empty() && !item.name.contains(['/', '\0']))
                .map(|item| Entry {
                    stat: item.stat(),
                    name: Name::Text(item.name.into()),
                })
                .collect())
        })
    }

    fn stat(&self, path: &VPath, cancel: &Cancel) -> Result<Stat, VfsError> {
        #[derive(Deserialize)]
        struct One {
            item: Option<Item>,
        }
        self.with(path, cancel, limit(), async |line| {
            let Some((remote, inner)) = split(path)? else {
                line.ask("rc/noop", json!({})).await?;
                return Ok(FOLDER);
            };
            if inner.is_empty() {
                // An unknown one is refused here.
                line.ask("operations/fsinfo", json!({ "fs": remote }))
                    .await?;
                return Ok(FOLDER);
            }
            let wish = json!({ "fs": remote, "remote": inner });
            let answer = line.ask("operations/stat", wish).await?;
            let one: One = serde_json::from_slice(&answer).map_err(wrong)?;
            Ok(one.item.ok_or(VfsErrorKind::NotFound)?.stat())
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
        self.with(path, cancel, limit(), async |line| {
            let (remote, inner) = inside(path)?;
            let range = format!("bytes={offset}-{}", offset + u64::from(len) - 1);
            let at = format!("/[{}]/{}", encoded(&remote), encoded(&inner));
            let request = line.http.request(Method::GET, &at);
            let request = request
                .basic_auth(USER, Some(&line.password))
                .header(RANGE, range);
            let reply = refused(line.http.send(request).await?).await?;
            ranged(reply, known, offset, len as usize).await
        })
    }

    fn writer(&self) -> Option<&dyn RemoteWrite> {
        Some(self)
    }
}

impl RemoteWrite for Rclone {
    fn make_folder(&self, path: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        self.is_free(path, cancel)?;
        self.order(path, "operations/mkdir", || target(path), cancel)
    }

    fn rename(&self, from: &VPath, to: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        self.is_free(to, cancel)?;
        if self.stat(from, cancel)?.kind != MediaKind::Folder {
            return self.move_file(from, to, cancel);
        }
        let wish = || {
            let ((from, from_path), (to, to_path)) = (inside(from)?, inside(to)?);
            Ok(json!({
                "srcFs": format!("{from}{from_path}"),
                "dstFs": format!("{to}{to_path}"),
                "createEmptySrcDirs": true,
                "deleteEmptySrcDirs": true,
            }))
        };
        self.order(from, "sync/move", wish, cancel)?;
        // Some services leave the folder itself.
        match self.stat(from, cancel) {
            Ok(_) => self.order(from, "operations/rmdirs", || target(from), cancel),
            Err(error) if error.kind == VfsErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn remove(&self, path: &VPath, is_folder: bool, cancel: &Cancel) -> Result<(), VfsError> {
        let name = if is_folder {
            "operations/purge"
        } else {
            "operations/deletefile"
        };
        self.order(path, name, || target(path), cancel)
    }

    fn copy(&self, from: &VPath, to: &VPath, cancel: &Cancel) -> Result<(), VfsError> {
        self.is_free(to, cancel)?;
        if self.stat(from, cancel)?.kind == MediaKind::Folder {
            return Err(about(self.place, from, VfsErrorKind::Unsupported.into()));
        }
        self.order(from, "operations/copyfile", || pair(from, to), cancel)
    }

    /// The remote control takes no date and cannot go on with a file.
    fn upload(
        &self,
        upload: &Upload<'_>,
        cancel: &Cancel,
        sent: &mut dyn FnMut(u64),
    ) -> Result<VPath, VfsError> {
        let error = |error| about(self.place, upload.to, error);
        let part = part(self.place, upload);
        sent(0);
        let (remote, path) = inside(&part).map_err(error)?;
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", &path));
        let border = random_name()?;
        let head = format!(
            "--{border}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\
             Content-Type: application/octet-stream\r\n\r\n"
        );
        let around = (
            Bytes::from(head),
            Bytes::from(format!("\r\n--{border}--\r\n")),
        );
        let line = self.line(cancel).map_err(error)?;
        sending::send_between(upload, around, cancel, sent, |body| async {
            let at = format!(
                "/operations/uploadfile?fs={}&remote={}",
                encoded(&remote),
                encoded(folder)
            );
            let request = line.http.patient(Method::POST, &at);
            let request = request
                .basic_auth(USER, Some(&line.password))
                .header(
                    CONTENT_TYPE,
                    format!("multipart/form-data; boundary={border}"),
                )
                .body(body);
            refused(line.http.send(request).await?).await.map(drop)
        })
        .map_err(error)?;
        if self.stat(&part, cancel)?.size != Some(upload.size) {
            tracing::warn!("the service has another size for an upload");
            return Err(error(VfsErrorKind::ConnectionLost.into()));
        }
        if upload.replace {
            match self.remove(upload.to, false, cancel) {
                Err(error) if error.kind != VfsErrorKind::NotFound => return Err(error),
                _ => {}
            }
        } else {
            self.is_free(upload.to, cancel)?;
        }
        self.move_file(&part, upload.to, cancel)?;
        Ok(upload.to.clone())
    }

    fn abandon(&self, upload: &Upload<'_>) {
        let part = part(self.place, upload);
        if let Err(error) = self.remove(&part, false, &Cancel::new()) {
            tracing::debug!(%error, "a part of an upload stays on the server");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_have_a_zone() {
        assert_eq!(seconds("1970-01-02T01:00:00.5+01:00"), Some(86_400));
        assert_eq!(seconds("1970-01-02T00:00:00.123456789Z"), Some(86_400));
        assert_eq!(seconds("1970-01-01T22:30:00-01:30"), Some(86_400));
        assert_eq!(seconds(""), None);
    }

    #[test]
    fn a_path_begins_with_a_remote() {
        let split = |path: &str| split(&VPath::remote(path)).ok().flatten();
        let pair = |a: &str, b: &str| Some((a.to_owned(), b.to_owned()));
        assert_eq!(split("/"), None);
        assert_eq!(split("/drive"), pair("drive:", ""));
        assert_eq!(split("/drive/a b/c.jpg"), pair("drive:", "a b/c.jpg"));
        assert_eq!(split("/:local,x=y:/etc"), None);
    }
}
