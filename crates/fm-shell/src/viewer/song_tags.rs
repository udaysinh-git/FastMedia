//! Titles, numbers and lengths of the songs in the queue, and the cover of the one that plays, read
//! on a thread of its own.

use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use fm_core::{ByteSource, Cancel, Location, MediaKind, PixelBuf, Seekable, VfsError};
use fm_engine::Servers;
use fm_meta::{Tags, read_tags};
use fm_video::{Wake, film_still, film_still_from};

use crate::startup::spawn;

/// The long edge of a cover in pixels: 32 points on a screen with a scale of 300%.
const COVER: u32 = 96;

struct Question {
    path: PathBuf,
    /// For a song on a server.
    server: Option<(Servers, Location)>,
    is_for_cover: bool,
}

enum Answer {
    Tags(PathBuf, Tags),
    Cover(PathBuf, Option<PixelBuf>),
}

struct Reader {
    questions: Sender<Question>,
    answers: Receiver<Answer>,
    cancel: Cancel,
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// The thread starts with the first question and ends with the window.
#[derive(Default)]
pub(super) struct SongTags {
    /// `None` for a file that was asked for.
    known: HashMap<PathBuf, Option<Tags>>,
    /// Of the last song that was asked for.
    cover: Option<(PathBuf, Option<PixelBuf>)>,
    thread: Option<Reader>,
}

impl SongTags {
    pub fn of(&self, file: &Path) -> Option<&Tags> {
        self.known.get(file)?.as_ref()
    }

    pub fn cover_of(&self, file: &Path) -> Option<&PixelBuf> {
        let (song, cover) = self.cover.as_ref()?;
        cover.as_ref().filter(|_| song == file)
    }

    /// Asks for the tags of a file, once.
    pub fn ask(&mut self, file: &Path, at: &Location, servers: impl Fn() -> Servers, wake: &Wake) {
        if !self.known.contains_key(file) {
            self.known.insert(file.to_owned(), None);
            self.send(file, at, servers, false, wake);
        }
    }

    /// Asks for the cover of the song that plays, once.
    pub fn ask_cover(
        &mut self,
        file: &Path,
        at: &Location,
        servers: impl Fn() -> Servers,
        wake: &Wake,
    ) {
        if self.cover.as_ref().is_none_or(|(song, _)| song != file) {
            self.cover = Some((file.to_owned(), None));
            self.send(file, at, servers, true, wake);
        }
    }

    fn send(
        &mut self,
        file: &Path,
        at: &Location,
        servers: impl Fn() -> Servers,
        is_for_cover: bool,
        wake: &Wake,
    ) {
        let is_remote = at.path.as_local().is_none();
        let question = Question {
            path: file.to_owned(),
            server: is_remote.then(|| (servers(), at.clone())),
            is_for_cover,
        };
        let reader = self.thread.get_or_insert_with(|| start(wake.clone()));
        // Without a thread the names of the files stay.
        let _ = reader.questions.send(question);
    }

    /// Returns whether there is something new.
    pub fn poll(&mut self) -> bool {
        let Some(reader) = &self.thread else {
            return false;
        };
        let mut is_new = false;
        for answer in reader.answers.try_iter() {
            match answer {
                Answer::Tags(file, tags) => {
                    self.known.insert(file, Some(tags));
                }
                Answer::Cover(file, cover) => {
                    // Another song may play by now.
                    let song = self.cover.as_mut().filter(|(song, _)| *song == file);
                    if let Some((_, known)) = song {
                        *known = cover;
                    }
                }
            }
            is_new = true;
        }
        is_new
    }
}

impl Question {
    fn source(&self, cancel: &Cancel) -> Option<Result<Arc<dyn ByteSource>, VfsError>> {
        let (servers, at) = self.server.as_ref()?;
        Some(servers.read(at, cancel))
    }

    fn answer(self, cancel: &Cancel) -> Answer {
        if self.is_for_cover {
            let cover = self.cover(cancel);
            return Answer::Cover(self.path, cover);
        }
        let tags = match self.source(cancel) {
            None => File::open(&self.path).and_then(|mut file| read_tags(&mut file)),
            Some(Ok(source)) => read_tags(&mut Seekable::new(&*source, cancel)),
            Some(Err(error)) => Err(std::io::Error::other(error)),
        };
        let tags = tags.unwrap_or_else(|error| {
            tracing::debug!(%error, "cannot read the tags of a song");
            Tags::default()
        });
        Answer::Tags(self.path, tags)
    }

    fn cover(&self, cancel: &Cancel) -> Option<PixelBuf> {
        let made = match self.source(cancel) {
            None => film_still(&self.path, COVER, cancel),
            Some(Ok(source)) => {
                let extension = self.path.extension().unwrap_or_default();
                let extension = extension.to_string_lossy();
                film_still_from(&*source, &extension, MediaKind::Audio, COVER, cancel)
            }
            Some(Err(_)) => return None,
        };
        // Most songs without a cover end here.
        made.inspect_err(|error| tracing::debug!(%error, "a song shows no cover"))
            .ok()
            .map(|made| made.still.pixels)
    }
}

fn start(wake: Wake) -> Reader {
    let (questions, asked) = channel::<Question>();
    let (answer, answers) = channel();
    let cancel = Cancel::new();
    let ended = cancel.clone();
    let started = spawn("song tags", move || {
        for question in asked {
            if ended.is_cancelled() || answer.send(question.answer(&ended)).is_err() {
                return;
            }
            wake();
        }
    });
    if let Err(error) = started {
        tracing::warn!(%error, "cannot read the tags of songs");
    }
    Reader {
        questions,
        answers,
        cancel,
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use fm_core::{PlaceId, VPath};

    use super::*;

    #[test]
    fn a_song_gives_its_cover() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../fm-video/tests/song.mp3");
        let at = Location {
            place: PlaceId::LOCAL,
            path: VPath::local(file.clone()),
            member: None,
        };
        let wake: Wake = Arc::new(|| {});
        let mut tags = SongTags::default();
        let until = Instant::now() + Duration::from_secs(60);
        let servers = || unreachable!("the song is on this computer");
        tags.ask_cover(&file, &at, servers, &wake);
        while !tags.poll() {
            assert!(Instant::now() < until, "no answer came");
            std::thread::sleep(Duration::from_millis(5));
        }
        // Without FFmpeg there is none.
        if let Some(cover) = tags.cover_of(&file) {
            assert!(cover.width.max(cover.height) <= COVER);
        }
        assert!(tags.cover_of(Path::new("another.mp3")).is_none());
    }
}
