//! Thumbnails that a server makes. Asking for one is waiting for the network, so these jobs have
//! slots of their own and never take one from the decoders.

use fm_core::tune;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use fm_cache::Tier;
use fm_core::trace::{self, Stage};
use fm_core::{
    ByteSource, Cancel, DecodeCtx, DecodeError, Direction, GridSource, Limits, Location, MediaKind,
    MemorySource, PlaceId, VPath, Version, VfsErrorKind,
};
use fm_decode::embedded_thumb;
use fm_vfs::Name;

use super::folder::{self, FolderJob};
use super::job::{Maker, Picture, ThumbJob, is_jpeg};
use super::{Core, Pace, Running, Wanted};
use crate::job::{Bench, Gpu, JobId};
use crate::policy::THUMB_INPUT;

/// Requests for rows that are wanted.
const MOST: usize = 16;
/// Beside a picture or film that is open.
const MOST_BEHIND: usize = 4;
/// Requests for rows that were scrolled past. The answer is small and has nearly arrived, and
/// stopping it costs the connection, so the last ones go on.
const LEFT: usize = 8;
/// Requests for many thumbnails at once, and how many each of them asks for.
const AHEAD: usize = 2;
const BATCH: usize = 64;
/// Rows that are fetched before anybody looks at them, in cells. They take 16 KB each.
const REACH: usize = 640;
/// Threads, and connections to the server.
const SLOTS: usize = MOST + LEFT + AHEAD;
/// The server may have to make the pictures of films first, which takes seconds for each.
const FILMS: usize = 4;
/// A server that has them in its cache answers faster.
const FILM_IS_THERE: Duration = Duration::from_millis(300);
/// An answer that takes this much longer than the fastest one was made for us.
const MAKING: Duration = Duration::from_millis(80);

/// A picture up to this size is fetched when the server has no thumbnail of it.
const SMALL: u64 = 2 << 20;
/// Read at most of a larger file, which can hold a preview or be an archive.
fn part() -> u64 {
    tune::THUMB_MB.bytes()
}

/// Choices of `remote.thumbs_without_server`.
const EMBEDDED: usize = 0;
const ALL: usize = 2;
const OFF: usize = 3;
/// The first bytes of a JPEG hold all of its EXIF data, with a preview from most cameras.
const HEAD: usize = 64 << 10;
/// Below this size the preview saves nothing.
pub(super) const SMALL_JPEG: u64 = 256 << 10;
/// Long edge of a preview that is better than none. Cameras write 160 x 120.
const PREVIEW: u32 = 100;
/// Files that are fetched whole at the same time, to take the place of such previews.
const SHARP: usize = 4;

/// A folder and some of its pictures.
type Batch = (Location, Vec<(Wanted, Location, Version)>);

/// How long the answers of servers take.
#[derive(Default)]
pub(crate) struct Answers(Mutex<Times>);

#[derive(Default)]
struct Times {
    fastest: Option<Duration>,
    picture: Option<Duration>,
    film: Option<Duration>,
}

impl Answers {
    fn lock(&self) -> MutexGuard<'_, Times> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn record(&self, kind: MediaKind, took: Duration) {
        let mut times = self.lock();
        times.fastest = Some(times.fastest.map_or(took, |fastest| fastest.min(took)));
        let usual = if is_film(kind) {
            &mut times.film
        } else {
            &mut times.picture
        };
        *usual = Some(usual.map_or(took, |usual| (usual * 3 + took) / 4));
    }

    /// The server is making thumbnails and has a queue. What comes later must not get in there
    /// before the rows on screen.
    pub fn is_cold(&self) -> bool {
        let times = self.lock();
        let slow = |(usual, fastest): (Duration, Duration)| usual > fastest + MAKING;
        times.picture.zip(times.fastest).is_some_and(slow)
    }

    fn films(&self) -> usize {
        match self.lock().film {
            Some(usual) if usual < FILM_IS_THERE => MOST,
            _ => FILMS,
        }
    }
}

fn is_film(kind: MediaKind) -> bool {
    matches!(kind, MediaKind::Video | MediaKind::Audio)
}

#[derive(Clone)]
pub(crate) struct ServerJob {
    pub kind: MediaKind,
    /// `None` for a server that only has files.
    answers: Option<Arc<Answers>>,
    /// The file itself, after a small preview from its start.
    is_sharp: bool,
    /// For a folder of which the server knows no picture.
    folder: Option<FolderJob>,
}

impl ServerJob {
    pub fn new(kind: MediaKind, answers: Option<&Arc<Answers>>, folder: Option<FolderJob>) -> Self {
        Self {
            kind,
            answers: answers.cloned(),
            is_sharp: false,
            folder,
        }
    }

    pub fn is_film(&self) -> bool {
        is_film(self.kind)
    }

    /// Names the thumbnail in the store.
    pub fn version(&self, job: &ThumbJob) -> Option<Version> {
        if self.kind != MediaKind::Folder {
            return job.version.clone();
        }
        Some(Version {
            size: Some(0),
            mtime_ns: Some(job.version.as_ref()?.mtime_ns?),
            etag: Some("folder on server 1".into()),
        })
    }

    /// From the server, or from the file when that costs few bytes.
    pub fn make(&self, job: &ThumbJob, tier: Tier, bench: &Bench) -> Result<Picture, DecodeError> {
        let Some(answers) = self.answers.as_ref().filter(|_| !self.is_sharp) else {
            return self.read_file(job, tier, bench);
        };
        let start = Instant::now();
        let outside = &bench.outside;
        let mut reading = trace::span(Stage::Read);
        let answer = outside.server_thumb(&job.location, self.kind, tier.edge(), &job.cancel);
        let bytes = answer.as_ref().ok().and_then(ByteSource::len);
        reading.add_bytes(bytes.unwrap_or_default());
        drop(reading);
        match answer {
            Ok(file) => {
                answers.record(self.kind, start.elapsed());
                let file: Arc<dyn ByteSource> = Arc::new(file);
                let picture = job.decoded(&file, None, THUMB_INPUT, tier, bench)?;
                if self.kind == MediaKind::Folder {
                    return folder::framed(&picture, tier, &job.cancel);
                }
                Ok(picture)
            }
            Err(error)
                if matches!(
                    error.kind,
                    VfsErrorKind::Unsupported
                        | VfsErrorKind::TooLarge
                        | VfsErrorKind::ServerError(_)
                ) =>
            {
                tracing::debug!(%error, "the server has no thumbnail");
                self.read_file(job, tier, bench)
            }
            Err(error) => Err(error.into()),
        }
    }

    fn read_file(&self, job: &ThumbJob, tier: Tier, bench: &Bench) -> Result<Picture, DecodeError> {
        if let Some(folder) = &self.folder {
            return folder.make(job, tier, bench);
        }
        let size = job.version.as_ref().and_then(|version| version.size);
        let part = part();
        let small = match tune::THUMBS_WITHOUT_SERVER.choice() {
            EMBEDDED => 0,
            ALL => part,
            OFF => return Err(DecodeError::damaged("the settings want none")),
            _ => SMALL.min(part),
        };
        let whole = match self.kind {
            MediaKind::Image => small,
            MediaKind::Document => part,
            MediaKind::Archive => u64::MAX,
            _ => return Err(DecodeError::damaged("nobody makes a thumbnail of it")),
        };
        let path = job.location.path.to_string_lossy();
        let name = path.rsplit('/').next();
        let outside = &bench.outside;
        let (at, cancel) = (&job.location, &job.cancel);
        let mut whole = whole;
        if self.kind == MediaKind::Image && is_jpeg(name) {
            // Its decoder wants all of it, so half of a larger one is of no use.
            whole = if small == 0 { 0 } else { part };
            if !self.is_sharp && size.is_some_and(|size| size > SMALL_JPEG) {
                let file = outside.open_ranged(at, job.version.as_ref(), cancel)?;
                if let Some(picture) = from_head(job, &file, name, tier)? {
                    return Ok(picture);
                }
            }
        }
        if size.is_some_and(|size| size <= whole) {
            let file = outside.open(at, THUMB_INPUT, cancel)?;
            return job.decoded(&file, name, THUMB_INPUT, tier, bench);
        }
        if self.kind != MediaKind::Image {
            return Err(DecodeError::damaged("too large to be fetched for this"));
        }
        // A decoder that wants the whole file gives up before it reads it.
        let file = outside.open_ranged(at, job.version.as_ref(), cancel)?;
        job.decoded(&file, name, part, tier, bench)
    }
}

/// The preview in the first bytes of a JPEG. It can be smaller than the cell.
fn from_head(
    job: &ThumbJob,
    file: &Arc<dyn ByteSource>,
    name: Option<&str>,
    tier: Tier,
) -> Result<Option<Picture>, DecodeError> {
    let mut head = vec![0; HEAD];
    let mut filled = 0;
    while filled < head.len() {
        match file.read_at(filled as u64, &mut head[filled..], &job.cancel)? {
            0 => break,
            count => filled += count,
        }
    }
    head.truncate(filled);
    preview_in(job, &(Arc::new(MemorySource::new(head)) as _), name, tier)
}

/// The preview of a camera, of 100 pixels or more.
pub(super) fn preview_in(
    job: &ThumbJob,
    head: &Arc<dyn ByteSource>,
    name: Option<&str>,
    tier: Tier,
) -> Result<Option<Picture>, DecodeError> {
    let limits = Limits::for_thumbnail();
    let ctx = DecodeCtx::new(&job.cancel, &limits);
    // Headers that go on behind these bytes are no reason to give up.
    let thumb = fm_decode::open(head, name, &ctx)
        .and_then(|mut opened| embedded_thumb(&mut *opened.reader, PREVIEW, tier.edge(), &ctx));
    match thumb {
        Err(DecodeError::Cancelled) => Err(DecodeError::Cancelled),
        Ok(Some(thumb)) => Ok(Some(Picture {
            pixels: thumb.pixels,
            full_size: thumb.full_size,
            duration: None,
        })),
        _ => Ok(None),
    }
}

/// What the running jobs leave for more of them.
pub(super) struct Room {
    left: usize,
    films: usize,
    /// Something on screen waits for the server.
    pub waits: bool,
    is_cold: bool,
}

impl Room {
    /// `false` when nothing may start now.
    pub fn take(&mut self, is_ahead: bool, pace: Pace) -> bool {
        let is_film = pace == Pace::ServerFilm;
        self.waits |= !is_ahead;
        let held_back = is_ahead && self.waits && self.is_cold;
        if self.left == 0 || held_back || is_film && self.films == 0 {
            return false;
        }
        self.left -= 1;
        self.films -= usize::from(is_film);
        true
    }
}

impl Core {
    /// For places that make thumbnails themselves.
    pub(super) fn server_job(&self, location: &Location, kind: MediaKind) -> Option<ServerJob> {
        let is_inside = location.place == PlaceId::LOCAL || location.member.is_some();
        if is_inside {
            return None;
        }
        let answers = &self.thumbs.answers;
        let is_off = tune::THUMBS_WITHOUT_SERVER.choice() == OFF;
        let asks = tune::SERVER_PREVIEWS.is_on();
        if !asks || !self.outside.has_server_thumbs(location.place) {
            if is_off {
                return None;
            }
            let is_file = matches!(
                kind,
                MediaKind::Image | MediaKind::Archive | MediaKind::Document
            );
            return is_file.then(|| ServerJob::new(kind, None, None));
        }
        let folder = match kind {
            MediaKind::Folder if !self.thumbs.folders.are_on() => return None,
            // The setting for servers is about reading many files. This is one request.
            MediaKind::Folder => {
                let job = self.thumbs.folders.job(location, None);
                job.map(|mut job| {
                    job.server = Some(Arc::clone(answers));
                    job
                })
            }
            MediaKind::Model | MediaKind::Splat | MediaKind::Other => return None,
            _ => None,
        };
        Some(ServerJob::new(kind, Some(answers), folder))
    }

    /// Their slots follow those of the other thumbnails.
    pub(super) fn net_slots(&self) -> std::ops::RangeInclusive<usize> {
        let first = self.general + self.thumb_threads + 1;
        first..=first + SLOTS - 1
    }

    /// Stops the oldest requests for rows that were scrolled past, and counts the others.
    pub(super) fn net_room(&self, is_wanted: impl Fn(&Wanted) -> bool, browses: bool) -> Room {
        for job in &self.thumbs.running {
            let is_open = self.sets.contains_key(&job.wanted.0.set);
            let is_seen = job.pace != Pace::Sharp || is_wanted(&job.wanted);
            if matches!(job.pace, Pace::Ahead | Pace::Sharp) && !(browses && is_open && is_seen) {
                job.cancel.cancel();
            }
        }
        let live = |job: &&Running| {
            matches!(job.pace, Pace::ServerPicture | Pace::ServerFilm) && !job.cancel.is_cancelled()
        };
        let running = self.thumbs.running.iter().filter(live);
        let (wanted, mut past): (Vec<_>, Vec<_>) = running.partition(|job| is_wanted(&job.wanted));
        past.sort_unstable_by_key(|job| std::cmp::Reverse(job.id));
        let is_open = |job: &Running| self.sets.contains_key(&job.wanted.0.set);
        for (at, job) in past.iter().enumerate() {
            if at >= LEFT || !is_open(job) {
                job.cancel.cancel();
            }
        }
        let answers = &self.thumbs.answers;
        let most = if browses { MOST } else { MOST_BEHIND };
        let films = wanted
            .iter()
            .filter(|job| job.pace == Pace::ServerFilm)
            .count();
        Room {
            left: most.saturating_sub(wanted.len()),
            films: answers.films().saturating_sub(films),
            waits: false,
            is_cold: answers.is_cold(),
        }
    }

    /// Fetches the photos on screen that show only the preview of their camera.
    pub(super) fn sharpen(&mut self, visible: &[Wanted], gpu: &Gpu) {
        for wanted in visible {
            let running = &self.thumbs.running;
            let slot = self
                .net_slots()
                .find(|slot| running.iter().all(|job| job.slot != *slot));
            let count = running.iter().filter(|job| job.pace == Pace::Sharp);
            let (Some(slot), true) = (slot, count.count() < SHARP) else {
                return;
            };
            if !self.thumbs.soft.contains(wanted) || running.iter().any(|job| job.wanted == *wanted)
            {
                continue;
            }
            let Some(set) = self.sets.get(&wanted.0.set) else {
                continue;
            };
            let store = &set.snapshot.store;
            let (Some(location), Some(version)) =
                (store.location(wanted.0.slot), store.version(wanted.0.slot))
            else {
                continue;
            };
            if self.server_job(&location, MediaKind::Image).is_none() {
                // A photo on this machine is decoded like all others, however large it is.
                continue;
            }
            let id = JobId(self.next_id());
            let cancel = Cancel::new();
            self.thumbs.running.push(Running {
                id,
                wanted: *wanted,
                also: Vec::new(),
                slot,
                pace: Pace::Sharp,
                cancel: cancel.clone(),
                version: Some(version.clone()),
            });
            let mut maker = ServerJob::new(MediaKind::Image, None, None);
            maker.is_sharp = true;
            let job = ThumbJob {
                id,
                location,
                version: Some(version),
                bucket: wanted.1,
                cancel,
                gpu: gpu.clone(),
                store: self.thumbs.store.clone(),
                maker: Maker::Server(maker),
            };
            self.out.thumbs.push((slot, job));
        }
    }

    /// Fetches the pictures of later screens into the store, when everything on this one is there.
    pub(super) fn fetch_ahead(&mut self, gpu: &Gpu) {
        let Some(store) = self.thumbs.store.clone() else {
            return;
        };
        loop {
            let running = &self.thumbs.running;
            let count = running.iter().filter(|job| job.pace == Pace::Ahead);
            let mut slots = self.net_slots();
            let slot = slots.find(|slot| running.iter().all(|job| job.slot != *slot));
            let (Some(slot), true) = (slot, count.count() < AHEAD) else {
                return;
            };
            // Without open requests there is no queue, however slow the last answers were.
            let is_asked = running.iter().any(|job| job.pace == Pace::ServerPicture);
            if is_asked && self.thumbs.answers.is_cold() {
                return;
            }
            let Some((folder, batch)) = self.next_batch() else {
                return;
            };
            let wanted = batch[0].0;
            let id = JobId(self.next_id());
            let cancel = Cancel::new();
            self.thumbs
                .ahead
                .extend(batch.iter().map(|(wanted, ..)| *wanted));
            self.thumbs.running.push(Running {
                id,
                wanted,
                also: Vec::new(),
                slot,
                pace: Pace::Ahead,
                cancel: cancel.clone(),
                version: None,
            });
            let files = batch.into_iter().map(|(_, file, version)| (file, version));
            let job = ThumbJob {
                id,
                location: folder,
                version: None,
                bucket: wanted.1,
                cancel,
                gpu: gpu.clone(),
                store: Some(Arc::clone(&store)),
                maker: Maker::Ahead(files.collect()),
            };
            self.out.thumbs.push((slot, job));
        }
    }

    /// The next pictures of one folder in the direction of travel.
    fn next_batch(&self) -> Option<Batch> {
        for view in &self.views {
            for range in &view.demand.visible {
                let Some(set) = self.sets.get(&range.set) else {
                    continue;
                };
                let snapshot = &set.snapshot;
                let end = range.items.end.min(snapshot.len());
                let start = range.items.start.min(end);
                // One screen on each side is fetched one by one.
                let screen = end - start;
                let places: Vec<usize> = match view.demand.nav.direction {
                    Direction::Forward => {
                        let from = end + screen;
                        (from..(from + REACH).min(snapshot.len())).collect()
                    }
                    Direction::Backward => {
                        let to = start.saturating_sub(screen);
                        (to.saturating_sub(REACH)..to).rev().collect()
                    }
                };
                let mut folder = None;
                let mut batch = Vec::new();
                for at in places {
                    let Some(item) = snapshot.item_at(at) else {
                        continue;
                    };
                    let wanted = (item, range.bucket);
                    let is_image = snapshot
                        .row(item)
                        .is_some_and(|row| row.kind == MediaKind::Image);
                    if !is_image
                        || !self.thumbs.kinds.pictures
                        || self.thumbs.ahead.contains(&wanted)
                        || self.thumbs.known.contains_key(&wanted)
                    {
                        continue;
                    }
                    let store = &snapshot.store;
                    let (Some(file), Some(version)) =
                        (store.location(item.slot), store.version(item.slot))
                    else {
                        continue;
                    };
                    let job = self.server_job(&file, MediaKind::Image);
                    if job.is_none_or(|job| job.answers.is_none()) {
                        break;
                    }
                    let parent = parent(&file);
                    if *folder.get_or_insert_with(|| parent.clone()) != parent {
                        continue;
                    }
                    batch.push((wanted, file, version));
                    if batch.len() == BATCH {
                        break;
                    }
                }
                if let Some(folder) = folder.filter(|_| !batch.is_empty()) {
                    return Some((folder, batch));
                }
            }
        }
        None
    }
}

fn parent(file: &Location) -> Location {
    let path = file.path.as_bytes();
    let at = path.iter().rposition(|byte| *byte == b'/').unwrap_or(0);
    Location {
        path: VPath::remote(&path[..at.max(1).min(path.len())]),
        ..file.clone()
    }
}

/// Fills the store. What does not come is asked for again when it is on screen.
pub(super) fn run_ahead(
    job: &ThumbJob,
    files: &[(Location, Version)],
    bench: &Bench,
) -> Result<(), DecodeError> {
    let tier = Tier::of(job.bucket);
    let missing: Vec<ThumbJob> = files
        .iter()
        .map(|(file, version)| ThumbJob {
            location: file.clone(),
            version: Some(version.clone()),
            maker: Maker::Decoder,
            ..job.clone()
        })
        .filter(|file| {
            let version = file.version.as_ref();
            version.is_some_and(|version| file.stored(version, tier).is_none())
        })
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let names: Vec<Name> = missing
        .iter()
        .map(|file| {
            let path = file.location.path.as_bytes();
            Name::from(path.rsplit(|byte| *byte == b'/').next().unwrap_or(path))
        })
        .collect();
    let mut result = Ok(());
    let outside = &bench.outside;
    let answer = outside.server_thumbs(
        &job.location,
        &names,
        tier.edge(),
        &job.cancel,
        &mut |at, file| {
            let (item, file) = (&missing[at], Arc::new(file) as Arc<dyn ByteSource>);
            match item.decoded(&file, None, THUMB_INPUT, tier, bench) {
                Ok(picture) => {
                    if let Some(version) = &item.version {
                        item.store(version, &picture, None);
                    }
                }
                Err(error) => result = Err(error),
            }
        },
    );
    answer?;
    result
}
