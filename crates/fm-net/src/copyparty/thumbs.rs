//! Thumbnails that the server has made: one with each request, or many in one ZIP file.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use fm_core::{Cancel, MediaKind, VPath, VfsError, VfsErrorKind};
use fm_vfs::Name;
use reqwest::Method;
use reqwest::header::{CONTENT_TYPE, HeaderValue};

use super::Copyparty;
use super::zip::{Entries, Part};
use crate::http::{body, failed};
use crate::runtime::run;

/// The server decodes the picture first. It goes on after we have left, and keeps the result.
const PICTURE: Duration = Duration::from_secs(30);
/// Its own limit for a conversion is a minute.
const FILM: Duration = Duration::from_secs(65);
/// For a ZIP file with many of them.
const MANY: Duration = Duration::from_secs(120);
/// The usual box of the server is 320 x 256 pixels, and three times that on request.
const USUAL_EDGE: u32 = 320;
/// Of one answer. The usual size has about 16 KB and the triple one 96 KB. A file without a
/// thumbnail comes whole in a ZIP file, and must not be read.
const MOST_USUAL: usize = 256 << 10;
const MOST_TRIPLE: usize = 2 << 20;
/// Of the picture for a file without a thumbnail.
const MOST_ICON: usize = 4 << 10;
/// Answers without a thumbnail, and never one with it, before nobody asks for this kind any more.
/// Pictures have more tries, as there are always some damaged ones.
const TRIES: u32 = 3;
const PICTURE_TRIES: u32 = 8;

const BOUNDARY: &str = "fastmedia-3f1c9a52";

/// What has been learned about the server. Nothing in its answers says what it can do.
#[derive(Default)]
pub(super) struct Learned {
    kinds: Mutex<HashMap<Vec<u8>, Tally>>,
    /// Folders in which this account may not read. The server blocks an address that keeps asking.
    closed: Mutex<HashSet<Vec<u8>>>,
    no_zip: AtomicBool,
}

#[derive(Clone, Copy, Default)]
struct Tally {
    made: u32,
    refused: u32,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The extension in lower case. Empty for a name without one.
fn extension(name: &[u8]) -> Vec<u8> {
    let name = name.rsplit(|byte| *byte == b'/').next().unwrap_or(name);
    let at = name.iter().rposition(|byte| *byte == b'.');
    at.map_or_else(Vec::new, |at| name[at + 1..].to_ascii_lowercase())
}

fn parent(path: &[u8]) -> &[u8] {
    let at = path.iter().rposition(|byte| *byte == b'/');
    &path[..at.unwrap_or(0)]
}

impl Learned {
    /// A new listing. The server may have been changed since.
    pub fn look_again(&self) {
        lock(&self.kinds).retain(|_, tally| tally.made > 0);
        lock(&self.closed).clear();
    }

    fn is_hopeless(&self, path: &[u8], kind: MediaKind) -> bool {
        if lock(&self.closed).contains(parent(path)) {
            return true;
        }
        // A folder without pictures says nothing about the next one.
        if kind == MediaKind::Folder {
            return false;
        }
        let most = if kind == MediaKind::Image {
            PICTURE_TRIES
        } else {
            TRIES
        };
        let kinds = lock(&self.kinds);
        let tally = kinds.get(&extension(path)).copied().unwrap_or_default();
        tally.made == 0 && tally.refused >= most
    }

    fn note(&self, path: &[u8], was_made: bool) {
        let mut kinds = lock(&self.kinds);
        let tally = kinds.entry(extension(path)).or_default();
        if was_made {
            tally.made += 1;
        } else {
            tally.refused += 1;
        }
    }

    /// Whether this kind of file has been asked for.
    fn knows(&self, path: &[u8]) -> bool {
        lock(&self.kinds).contains_key(&extension(path))
    }

    fn has_made(&self, extension: &[u8]) -> bool {
        lock(&self.kinds).get(extension).is_some_and(|t| t.made > 0)
    }
}

/// The part of a name before its last dot, when the server writes it into a ZIP file unchanged.
fn stem(name: &Name) -> Option<&str> {
    let Name::Text(name) = name else {
        return None;
    };
    let changed = |c: char| c.is_control() || r#"<>:|?*"\/"#.contains(c);
    let (stem, _) = name.rsplit_once('.')?;
    (!stem.is_empty() && !name.contains(changed)).then_some(stem)
}

/// The form with which the page of the server asks for a selection.
fn form(names: &[&str]) -> String {
    let part = |name: &str, value: &str| {
        format!(
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        )
    };
    let encoded = |name: &&str| {
        let bytes = name.bytes().map(|byte| match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => {
                char::from(byte).to_string()
            }
            byte => format!("%{byte:02X}"),
        });
        bytes.collect::<String>()
    };
    let files: Vec<String> = names.iter().map(encoded).collect();
    let (act, files) = (part("act", "zip"), part("files", &files.join("\n")));
    format!("{act}{files}--{BOUNDARY}--\r\n")
}

impl Copyparty {
    pub(super) fn thumb(
        &self,
        path: &VPath,
        kind: MediaKind,
        edge: u32,
        cancel: &Cancel,
    ) -> Result<Bytes, VfsError> {
        let is_film = matches!(kind, MediaKind::Video | MediaKind::Audio);
        let is_new = is_film && !self.learned.knows(path.as_bytes());
        match self.one_thumb(path, kind, edge, cancel) {
            // An FFmpeg without WebP, such as the one of Homebrew, fails with the first film. The
            // server makes JPEG files from then on.
            Err(error) if error.kind == VfsErrorKind::Unsupported && is_new => {
                self.one_thumb(path, kind, edge, cancel)
            }
            result => result,
        }
    }

    fn one_thumb(
        &self,
        path: &VPath,
        kind: MediaKind,
        edge: u32,
        cancel: &Cancel,
    ) -> Result<Bytes, VfsError> {
        if self.learned.is_hopeless(path.as_bytes(), kind) {
            return Err(VfsErrorKind::Unsupported.into());
        }
        let is_folder = kind == MediaKind::Folder;
        let mut at = self.on_server(path);
        if is_folder && !at.ends_with('/') {
            at.push('/');
        }
        let (format, most) = size(edge);
        at.push_str("?th=");
        at.push_str(format);
        let limit = match kind {
            MediaKind::Video | MediaKind::Audio => FILM,
            _ => PICTURE,
        };
        let result = self.with(path, cancel, |session| {
            run(cancel, limit, async {
                let reply = self.send(session, Method::GET, &at, None).await?;
                let kind = reply.headers().get(CONTENT_TYPE);
                let is_made = matches!(
                    kind.map(HeaderValue::as_bytes),
                    Some(b"image/webp" | b"image/jpeg" | b"image/png")
                );
                if !is_made {
                    // An icon in SVG. Its text is the extension, or an error for a file that this
                    // account may not read.
                    let icon = body(reply, 0, MOST_ICON).await?;
                    let is_closed = icon.windows(4).any(|text| text == b"e403");
                    return Err(if is_closed {
                        VfsErrorKind::PermissionDenied.into()
                    } else {
                        VfsErrorKind::Unsupported.into()
                    });
                }
                body(reply, 0, most).await
            })
        });
        match &result {
            Ok(_) if !is_folder => self.learned.note(path.as_bytes(), true),
            Err(error) if error.kind == VfsErrorKind::Unsupported && !is_folder => {
                self.learned.note(path.as_bytes(), false);
            }
            Err(error) if error.kind == VfsErrorKind::PermissionDenied => {
                lock(&self.learned.closed).insert(parent(path.as_bytes()).to_vec());
            }
            _ => {}
        }
        result
    }

    /// Many thumbnails of one folder with one request. Calls `each` with the place of a name in
    /// `names`, in the order of the server. Names that nobody hears about need a request of their
    /// own: the server could not make them, or their kind has not been seen yet.
    pub(super) fn many_thumbs(
        &self,
        folder: &VPath,
        names: &[Name],
        edge: u32,
        cancel: &Cancel,
        each: &mut dyn FnMut(usize, Bytes),
    ) -> Result<(), VfsError> {
        let mut expected = HashMap::new();
        let mut asked = Vec::new();
        for (index, name) in names.iter().enumerate() {
            let (Name::Text(text), Some(stem)) = (name, stem(name)) else {
                continue;
            };
            // The thumbnail of `a.webp` has the name of the file itself, so nobody could tell
            // whether it is one.
            let extension = extension(text.as_bytes());
            if extension == b"webp" || !self.learned.has_made(&extension) {
                continue;
            }
            // `a.jpg` and `a.png` have one name there.
            if let std::collections::hash_map::Entry::Vacant(place) = expected.entry(stem) {
                place.insert(index);
                asked.push(text.as_str());
            }
        }
        if asked.is_empty() || self.learned.no_zip.load(Ordering::Relaxed) {
            return Err(VfsErrorKind::Unsupported.into());
        }
        let mut at = self.on_server(folder);
        if !at.ends_with('/') {
            at.push('/');
        }
        let (format, most) = size(edge);
        // With a value behind `zip` the names would be in another code page.
        at.push_str("?zip&");
        at.push_str(format);
        let form = form(&asked);
        // `with` may run the work twice, but not after the first answer has begun.
        let each = RefCell::new(each);
        let result = self.with(folder, cancel, |session| {
            run(cancel, MANY, async {
                let kind = format!("multipart/form-data; boundary={BOUNDARY}");
                let request = session.http.request(Method::POST, &at);
                let request = request.header(CONTENT_TYPE, kind).body(form.clone());
                let mut reply = self.answer(session, request).await?;
                let kind = reply.headers().get(CONTENT_TYPE);
                if kind.map(HeaderValue::as_bytes) != Some(b"application/zip") {
                    return Err(VfsErrorKind::Unsupported.into());
                }
                let mut entries = Entries::new(most);
                loop {
                    match entries.next()? {
                        Part::More => match reply.chunk().await.map_err(failed)? {
                            Some(chunk) => entries.add(&chunk),
                            None => return Err(VfsErrorKind::ConnectionLost.into()),
                        },
                        Part::End => return Ok(()),
                        Part::Entry(name, bytes) => {
                            let made = name.strip_suffix(".webp");
                            let made = made.or_else(|| name.strip_suffix(".jpg"));
                            // Under its own name the file itself has come.
                            let is_file = asked.contains(&name.as_str());
                            let index = made.filter(|_| !is_file).and_then(|s| expected.get(s));
                            if let Some(index) = index {
                                each.borrow_mut()(*index, bytes);
                            }
                        }
                    }
                }
            })
        });
        if let Err(error) = &result
            && matches!(
                error.kind,
                VfsErrorKind::ServerError(_)
                    | VfsErrorKind::Unsupported
                    | VfsErrorKind::PermissionDenied
            )
        {
            tracing::debug!(%error, "this server gives no ZIP files");
            self.learned.no_zip.store(true, Ordering::Relaxed);
        }
        result
    }
}

/// WebP and not cropped. A server without WebP sends JPEG.
fn size(edge: u32) -> (&'static str, usize) {
    if edge > USUAL_EDGE {
        ("wf3", MOST_TRIPLE)
    } else {
        ("wf", MOST_USUAL)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kind_without_thumbnails_is_given_up() {
        let learned = Learned::default();
        let film = |n: u32| format!("/a/{n}.MP4").into_bytes();
        for n in 0..TRIES {
            assert!(!learned.is_hopeless(&film(n), MediaKind::Video));
            learned.note(&film(n), false);
        }
        assert!(learned.is_hopeless(b"/b/9.mp4", MediaKind::Video));
        assert!(!learned.is_hopeless(b"/b/9.mkv", MediaKind::Video));
        learned.look_again();
        learned.note(&film(1), true);
        for n in 0..20 {
            learned.note(&film(n), false);
        }
        assert!(!learned.is_hopeless(&film(1), MediaKind::Video));
        assert!(learned.has_made(b"mp4") && !learned.has_made(b"mkv"));
    }

    #[test]
    fn only_plain_names_go_into_a_zip() {
        let text = |name: &str| Name::Text(name.into());
        assert_eq!(stem(&text("a.b.jpg")), Some("a.b"));
        for name in ["a?.jpg", "a:b.jpg", ".jpg", "jpg"] {
            assert_eq!(stem(&text(name)), None, "{name}");
        }
        assert_eq!(stem(&Name::Bytes(b"\xff.jpg".to_vec())), None);
        assert!(form(&["ü 1.jpg", "b.jpg"]).contains("\r\n\r\n%C3%BC%201.jpg\nb.jpg\r\n--"));
    }
}
