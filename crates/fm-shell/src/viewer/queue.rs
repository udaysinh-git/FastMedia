//! What plays after a file, and in which order.
//!
//! The queue is the folder of the file that plays: its songs, or its films. Once the user puts
//! something into it, takes something out or moves something, it stays as it is until a file from
//! outside of it is opened. A song goes on while the window shows folders or pictures.

use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

use egui::Ui;
use fm_config::{AtEnd, PlaybackSettings, Repeat};
use fm_core::{
    GridSource as _, ItemId, Location, MediaKind, PixelBuf, PlaceId, SetId, SetSnapshot, VPath,
};
use fm_engine::Engine;
use fm_ui::audio::QueueRow;
use fm_ui::t;
use fm_ui::widgets::Notice;
use fm_video::{Command as Order, Playback, Stage};

use super::shuffle::Shuffle;
use super::song_tags::SongTags;
use super::video::{self, File};
use super::{SyncCx, ViewerState, Wake, slideshow};
use crate::browser;
use crate::commands::{Command, Outcome};
use crate::redraw::Dirty;
use crate::screen::{ScreenCx, ScreenOut};
use crate::state::{Mode, WindowState};

/// How often the bar in the browser looks at the time.
const TICK: Duration = Duration::from_millis(250);

/// Its own, in `viewer.parts.queue`.
#[derive(Default)]
pub(crate) struct State {
    list: List,
    /// The list of the song that waits for the end of a film.
    waiting: Option<List>,
    shuffle: Shuffle<u64>,
    next_id: u64,
    /// The end of this file has led to something, or to nothing.
    answered: bool,
    /// Files in a row that did not open.
    failures: usize,
    /// To be opened with its folder, which is not the one in the window.
    ask: Option<PathBuf>,
    tags: SongTags,
    /// The rows on screen.
    rows: Cell<(usize, usize)>,
    /// What the bar in the browser was drawn with.
    told: Option<(bool, u64, Option<PathBuf>, Option<String>)>,
}

#[derive(Default)]
struct List {
    entries: Vec<Entry>,
    /// The folder that it was made of.
    folder: Option<(SetId, u64, MediaKind)>,
    /// The user has changed it.
    is_own: bool,
}

struct Entry {
    /// Stays the same while the folder changes.
    id: u64,
    file: File,
    name: String,
}

impl List {
    fn find(&self, path: &Path) -> Option<usize> {
        self.entries
            .iter()
            .position(|entry| entry.file.path == path)
    }
}

impl State {
    fn entry(&mut self, file: File, name: &str) -> Entry {
        self.next_id += 1;
        Entry {
            id: self.next_id,
            file,
            name: name.to_owned(),
        }
    }

    /// Files from anywhere on this computer, at the end. What plays keeps its place.
    fn drop_in(&mut self, files: Vec<PathBuf>, playing: Option<&Path>) {
        for path in files {
            if playing == Some(&*path) {
                continue;
            }
            let name = path.file_name().unwrap_or_default();
            let name = name.to_string_lossy().into_owned();
            let file = File {
                // It belongs to no folder that is open.
                item: ItemId {
                    set: SetId(u32::MAX),
                    slot: self.next_id as u32,
                },
                kind: MediaKind::from_name(&name),
                at: Location {
                    place: PlaceId::LOCAL,
                    path: VPath::local(path.clone()),
                    member: None,
                },
                path,
            };
            self.list
                .entries
                .retain(|entry| entry.file.path != file.path);
            let entry = self.entry(file, &name);
            self.list.entries.push(entry);
        }
        self.list.is_own = true;
    }

    /// The entry that comes after the one at `now`, or before it. `songs` leaves out films, which
    /// have no place in the browser.
    fn pick(
        &mut self,
        now: Option<usize>,
        forward: bool,
        around: bool,
        is_shuffled: bool,
        songs: bool,
    ) -> Option<usize> {
        let entries = &self.list.entries;
        let fits = |index: &usize| !songs || entries[*index].file.kind == MediaKind::Audio;
        if is_shuffled {
            let all: Vec<u64> = (0..entries.len())
                .filter(fits)
                .map(|index| entries[index].id)
                .collect();
            if let Some(now) = now {
                self.shuffle.note(entries[now].id);
            }
            let id = if forward {
                self.shuffle.next(&all, around)
            } else {
                self.shuffle.previous(&all)
            }?;
            return entries.iter().position(|entry| entry.id == id);
        }
        let len = entries.len();
        if forward {
            let start = now.map_or(0, |now| now + 1);
            let after = (start..len).find(fits);
            after.or_else(|| (0..start.min(len)).find(fits).filter(|_| around))
        } else {
            let end = now.unwrap_or(0);
            let before = (0..end).rev().find(fits);
            before.or_else(|| (end..len).rev().find(fits).filter(|_| around))
        }
    }
}

/// What the end of a file leads to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum After {
    Stay,
    Again,
    Next { around: bool },
}

/// `is_queued` says that the user has put the file into the queue.
fn after(settings: &PlaybackSettings, kind: MediaKind, is_queued: bool) -> After {
    match settings.repeat {
        Repeat::One => return After::Again,
        Repeat::Folder => return After::Next { around: true },
        Repeat::Off => {}
    }
    match settings.at_end {
        AtEnd::RepeatFile => After::Again,
        AtEnd::RepeatFolder => After::Next { around: true },
        AtEnd::Stop => After::Stay,
        AtEnd::SongsGoOn if kind != MediaKind::Audio && !is_queued => After::Stay,
        AtEnd::SongsGoOn | AtEnd::NextSameKind => After::Next { around: false },
    }
}

/// Once per frame, after the player has got the file in focus.
pub(super) fn follow(window: &mut WindowState, cx: &SyncCx<'_>, wake: &mut Wake) {
    if let Some((song, position)) = window.viewer.film.take_interrupted() {
        window.viewer.parts.queue.list =
            window.viewer.parts.queue.waiting.take().unwrap_or_default();
        video::play_aside(window, cx.engine, &song, Some(position));
    }
    take_dropped(window, cx);
    step(window, cx.engine, true);

    let film = &window.viewer.film;
    let waker = film.waker();
    let playing = film.open_file().map(|(_, _, path)| path.to_owned());
    let shows_songs = film.kind() == Some(MediaKind::Audio);
    let has_bar = film.has_bar();
    let music = film.music();
    let queue = &mut window.viewer.parts.queue;
    if queue.tags.poll() {
        window.dirty |= Dirty::CHROME;
    }
    if let Some(waker) = waker {
        let (start, end) = queue.rows.get();
        let end = end.min(queue.list.entries.len());
        let rows = start.min(end)..end;
        let rows = rows.filter(|_| shows_songs);
        let now = playing.as_deref().and_then(|path| queue.list.find(path));
        for index in now.into_iter().chain(rows) {
            let file = &queue.list.entries[index].file;
            if file.kind == MediaKind::Audio {
                let servers = || cx.engine.servers();
                queue.tags.ask(&file.path, &file.at, servers, &waker);
            }
        }
        // For the bar in the browser. The viewer has the cover from the player.
        if let Some(index) = now.filter(|_| music.is_some()) {
            let file = &queue.list.entries[index].file;
            let servers = || cx.engine.servers();
            queue.tags.ask_cover(&file.path, &file.at, servers, &waker);
        }
    }

    let bar = &mut window.browser.parts.audio_bar;
    if std::mem::replace(&mut bar.is_shown, has_bar) != has_bar {
        window.dirty |= Dirty::BROWSER | Dirty::CHROME;
    }
    let told = music.filter(|_| window.mode == Mode::Browser).map(|now| {
        if now.is_playing() {
            wake.at(Some(cx.now + TICK));
        }
        let title = now.about.title.clone();
        (now.is_playing(), now.position.as_secs(), playing, title)
    });
    if queue.told != told {
        queue.told = told;
        window.dirty |= Dirty::BROWSER | Dirty::CHROME;
    }
}

/// The same for a window that draws no frames, for instance since it is minimized.
pub(crate) fn unseen(window: &mut WindowState, engine: &Engine) {
    step(window, engine, false);
}

fn step(window: &mut WindowState, engine: &Engine, is_seen: bool) {
    refill(window, engine);
    let film = &window.viewer.film;
    let is_aside = film.kind().is_none();
    let queue = &mut window.viewer.parts.queue;
    let (Some(now), Some((_, kind, path))) = (film.state(), film.open_file()) else {
        queue.answered = false;
        return;
    };
    let failed = is_aside && matches!(now.stage, Stage::Failed(_));
    if (!now.ended || now.lost) && !failed {
        queue.answered = false;
        if now.is_playing() {
            queue.failures = 0;
        }
        return;
    }
    if std::mem::replace(&mut queue.answered, true) {
        return;
    }
    if failed {
        queue.failures += 1;
        if queue.failures > queue.list.entries.len() {
            return;
        }
    }
    let at = queue.list.find(path);
    let settings = &window.settings.playback;
    let is_queued = queue.list.is_own && at.is_some();
    let is_shuffled = settings.shuffle;
    let after = after(settings, kind, is_queued);
    // It has its own way through the folder.
    if !is_aside && slideshow::is_on(window) {
        return;
    }
    let queue = &mut window.viewer.parts.queue;
    match after {
        After::Stay => {}
        After::Again if failed => {}
        After::Again => again(&window.viewer),
        After::Next { around } => {
            if let Some(next) = queue.pick(at, true, around, is_shuffled, is_aside) {
                go(window, engine, next, is_seen);
            }
        }
    }
}

fn again(viewer: &ViewerState) {
    viewer.film.order(Order::SeekTo {
        to: 0.0,
        exact: true,
    });
    viewer.film.order(Order::Pause(false));
}

/// Makes the list fit the file that plays.
fn refill(window: &mut WindowState, engine: &Engine) {
    let film = &window.viewer.film;
    let queue = &mut window.viewer.parts.queue;
    let Some((item, kind, path)) = film.open_file() else {
        return;
    };
    if film.is_interrupted() && queue.waiting.is_none() {
        queue.waiting = Some(std::mem::take(&mut queue.list));
    } else if !film.is_interrupted() {
        queue.waiting = None;
    }
    let has_it = queue.list.find(path).is_some();
    if has_it && queue.list.is_own {
        return;
    }
    let Some(set) = engine.snapshot(item.set) else {
        // The folder is closed. Its list still counts.
        if !has_it {
            queue.list = List::default();
        }
        return;
    };
    let folder = Some((set.id, set.rev, kind));
    if queue.list.folder == folder {
        return;
    }
    let old = std::mem::take(&mut queue.list);
    let old: HashMap<PathBuf, u64> = old
        .entries
        .into_iter()
        .map(|entry| (entry.file.path, entry.id))
        .collect();
    let mut entries = Vec::new();
    for item in (0..set.len()).filter_map(|index| set.item_at(index)) {
        if let Some((file, name)) = file(engine, &set, item).filter(|(file, _)| file.kind == kind) {
            let known = old.get(&file.path).copied();
            let entry = queue.entry(file, name);
            entries.push(Entry {
                id: known.unwrap_or(entry.id),
                ..entry
            });
        }
    }
    if !has_it {
        queue.shuffle = Shuffle::default();
    }
    queue.list = List {
        entries,
        folder,
        is_own: false,
    };
    window.dirty |= Dirty::CHROME;
}

fn file<'a>(engine: &Engine, set: &'a SetSnapshot, item: ItemId) -> Option<(File, &'a str)> {
    Some((File::of(engine, set, item)?, set.row(item)?.name))
}

/// Plays an entry where the present one plays: in the viewer, or beside what the window shows.
fn go(window: &mut WindowState, engine: &Engine, index: usize, is_seen: bool) {
    let Some(entry) = window.viewer.parts.queue.list.entries.get(index) else {
        return;
    };
    let file = entry.file.clone();
    let film = &mut window.viewer.film;
    let is_same = film
        .open_file()
        .is_some_and(|(_, _, path)| path == file.path);
    if is_same {
        return again(&window.viewer);
    }
    if film.kind().is_none() {
        if file.kind == MediaKind::Audio {
            video::play_aside(window, engine, &file, None);
        }
        return;
    }
    let set = window.set.and_then(|set| engine.snapshot(set));
    if set.is_some_and(|set| set.index_of(file.item).is_some()) {
        film.places().goes_on();
        window.focus = Some(file.item);
        window.dirty |= Dirty::CHROME | Dirty::MEDIA;
        if !is_seen {
            video::play_unseen(window, engine);
        }
    } else {
        window.viewer.parts.queue.ask = Some(file.path);
        window.dirty |= Dirty::CHROME;
    }
}

/// In each pass of egui. Another folder can only be opened by a command.
pub(super) fn show(_: &mut Ui, cx: &ScreenCx<'_>, out: &mut ScreenOut) {
    if cx.window.viewer.parts.queue.ask.is_some() {
        out.commands.push(Command::new("playback.open_queued"));
    }
}

/// The file of a folder that is not in the window, once.
pub(crate) fn take_asked(window: &mut WindowState) -> Option<PathBuf> {
    window.viewer.parts.queue.ask.take()
}

/// For a key or a button. `Ignored` when nothing plays that has a queue.
pub(crate) fn turn(window: &mut WindowState, engine: &Engine, forward: bool) -> Outcome {
    let film = &window.viewer.film;
    let is_aside = film.kind().is_none();
    let playing = film.open_file().filter(|_| !slideshow::is_on(window));
    let Some((_, MediaKind::Audio, path)) = playing else {
        return Outcome::Ignored;
    };
    let settings = &window.settings.playback;
    let around = matches!(
        after(settings, MediaKind::Audio, true),
        After::Next { around: true }
    );
    let is_shuffled = settings.shuffle;
    let queue = &mut window.viewer.parts.queue;
    let at = queue.list.find(path);
    match queue.pick(at, forward, around, is_shuffled, is_aside) {
        Some(index) => go(window, engine, index, true),
        None if !forward => again(&window.viewer),
        None => {}
    }
    Outcome::Done
}

/// Plays the entry with this position.
pub(crate) fn play(window: &mut WindowState, engine: &Engine, index: usize) -> Outcome {
    if index >= window.viewer.parts.queue.list.entries.len() {
        return Outcome::Ignored;
    }
    go(window, engine, index, true);
    Outcome::Done
}

/// Takes an entry out. The file stays where it is, and what plays stays in the queue.
pub(crate) fn remove(window: &mut WindowState, index: usize) -> Outcome {
    let playing = window.viewer.film.open_file().map(|(_, _, path)| path);
    let list = &mut window.viewer.parts.queue.list;
    let entry = list.entries.get(index);
    if entry.is_none_or(|entry| Some(&*entry.file.path) == playing) {
        return Outcome::Ignored;
    }
    list.entries.remove(index);
    list.is_own = true;
    window.dirty |= Dirty::CHROME;
    Outcome::Done
}

/// Moves an entry to another position.
pub(crate) fn shift(window: &mut WindowState, from: usize, to: usize) -> Outcome {
    let list = &mut window.viewer.parts.queue.list;
    if from.max(to) >= list.entries.len() {
        return Outcome::Ignored;
    }
    let entry = list.entries.remove(from);
    list.entries.insert(to, entry);
    list.is_own = true;
    window.dirty |= Dirty::CHROME;
    Outcome::Done
}

/// Puts songs and films at the end of the queue, and starts it when nothing plays. Returns how many
/// there are.
pub(crate) fn add(window: &mut WindowState, engine: &Engine, items: &[ItemId]) -> usize {
    let set = window.set.and_then(|set| engine.snapshot(set));
    let Some(set) = set else { return 0 };
    refill(window, engine);
    let playing = window.viewer.film.open_file();
    let playing = playing.map(|(_, _, path)| path.to_owned());
    let queue = &mut window.viewer.parts.queue;
    if playing.is_none() {
        queue.list = List::default();
        queue.shuffle = Shuffle::default();
    }
    let mut count = 0;
    for item in items {
        let Some((file, name)) = file(engine, &set, *item) else {
            continue;
        };
        count += 1;
        if playing.as_ref() == Some(&file.path) {
            continue;
        }
        queue
            .list
            .entries
            .retain(|entry| entry.file.path != file.path);
        let entry = queue.entry(file, name);
        queue.list.entries.push(entry);
    }
    if count == 0 {
        return 0;
    }
    queue.list.is_own = true;
    window.dirty |= Dirty::CHROME;
    if playing.is_none() {
        let first = queue.list.entries[0].file.clone();
        if first.kind == MediaKind::Audio {
            video::play_aside(window, engine, &first, None);
        } else {
            browser::open_item(window, first.item, None);
        }
    }
    count
}

/// Songs and films that were dropped on a song go to the end of the queue.
fn take_dropped(window: &mut WindowState, cx: &SyncCx<'_>) {
    if window.viewer.film.kind() != Some(MediaKind::Audio) {
        return;
    }
    let files = window.places.take_songs();
    if files.is_empty() {
        return;
    }
    refill(window, cx.engine);
    let playing = window.viewer.film.open_file();
    let playing = playing.map(|(_, _, path)| path.to_owned());
    let count = files.len();
    let queue = &mut window.viewer.parts.queue;
    queue.drop_in(files, playing.as_deref());
    let text = t!("queue-added", count = count);
    window.viewer.say(Notice::new(text));
    window.dirty |= Dirty::CHROME;
}

/// Begins a new random order.
pub(crate) fn shuffle(window: &mut WindowState) {
    window.viewer.parts.queue.shuffle = Shuffle::default();
}

/// Ends the song that plays beside what the window shows.
pub(crate) fn close(window: &mut WindowState) -> Outcome {
    if window.viewer.film.music().is_none() {
        return Outcome::Ignored;
    }
    close_file(&mut window.viewer);
    window.dirty |= Dirty::BROWSER | Dirty::CHROME;
    Outcome::Done
}

/// Stops a film or a song, so that its file can be moved or deleted. It opens again in the next
/// frame if it is still in focus.
pub(crate) fn close_file(viewer: &mut ViewerState) {
    video::leave(viewer);
}

/// The song beside what the window shows, with its title.
pub(crate) fn music(viewer: &ViewerState) -> Option<(Playback, String)> {
    let now = viewer.film.music()?;
    let (_, _, path) = viewer.film.open_file()?;
    let title = now.about.title.clone();
    let title = title.unwrap_or_else(|| {
        let queue = &viewer.parts.queue;
        match queue.list.find(path) {
            Some(index) => queue.list.entries[index].name.clone(),
            None => path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
        }
    });
    Some((now, title))
}

/// The cover of that song, with the file that it belongs to.
pub(crate) fn cover(viewer: &ViewerState) -> Option<(&Path, &PixelBuf)> {
    let (_, _, path) = viewer.film.open_file()?;
    Some((path, viewer.parts.queue.tags.cover_of(path)?))
}

/// The name of the file that plays in the browser, for scripts.
#[cfg(feature = "automation")]
pub(crate) fn music_file(viewer: &ViewerState) -> Option<String> {
    viewer.film.music().filter(Playback::is_playing)?;
    let (_, _, path) = viewer.film.open_file()?;
    Some(path.file_name()?.to_string_lossy().into_owned())
}

/// How many entries the list beside the cover has, and which one plays.
pub(super) fn songs(viewer: &ViewerState) -> (usize, Option<usize>) {
    let list = &viewer.parts.queue.list;
    let playing = viewer.film.open_file();
    let at = playing.and_then(|(_, _, path)| list.find(path));
    (list.entries.len(), at)
}

pub(super) fn row(viewer: &ViewerState, engine: &Engine, index: usize) -> QueueRow {
    let queue = &viewer.parts.queue;
    let Some(entry) = queue.list.entries.get(index) else {
        return QueueRow::default();
    };
    let tags = queue.tags.of(&entry.file.path);
    let title = tags.and_then(|tags| tags.title.clone());
    let length = tags.and_then(|tags| tags.length);
    QueueRow {
        number: tags
            .and_then(|tags| tags.number)
            .filter(|_| !queue.list.is_own)
            .unwrap_or(index as u32 + 1),
        title: title.unwrap_or_else(|| entry.name.clone()),
        length: length.or_else(|| engine.duration(entry.file.item)),
    }
}

/// The rows on screen, whose tags are read. Returns whether they are others than before.
pub(super) fn note_rows(viewer: &ViewerState, rows: &Range<usize>) -> bool {
    let rows = (rows.start, rows.end);
    viewer.parts.queue.rows.replace(rows) != rows
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn queue(kinds: &[MediaKind]) -> State {
        let mut state = State::default();
        for (slot, kind) in kinds.iter().enumerate() {
            let path = PathBuf::from(format!("{slot}"));
            let file = File {
                item: ItemId {
                    set: SetId(1),
                    slot: slot as u32,
                },
                kind: *kind,
                path: path.clone(),
                at: Location {
                    place: PlaceId::LOCAL,
                    path: VPath::local(path),
                    member: None,
                },
            };
            let entry = state.entry(file, "song");
            state.list.entries.push(entry);
        }
        state
    }

    #[test]
    fn songs_follow_each_other_and_films_stop() {
        let mut settings = PlaybackSettings::default();
        let next = After::Next { around: false };
        assert_eq!(after(&settings, MediaKind::Audio, false), next);
        assert_eq!(after(&settings, MediaKind::Video, false), After::Stay);
        assert_eq!(after(&settings, MediaKind::Video, true), next);
        settings.at_end = AtEnd::NextSameKind;
        assert_eq!(after(&settings, MediaKind::Video, false), next);
        settings.at_end = AtEnd::Stop;
        assert_eq!(after(&settings, MediaKind::Audio, true), After::Stay);
        settings.repeat = Repeat::One;
        assert_eq!(after(&settings, MediaKind::Audio, true), After::Again);
    }

    #[test]
    fn the_order_is_that_of_the_list_and_films_wait_for_the_viewer() {
        let (song, film) = (MediaKind::Audio, MediaKind::Video);
        let mut queue = queue(&[song, film, song]);
        assert_eq!(queue.pick(Some(0), true, false, false, false), Some(1));
        assert_eq!(queue.pick(Some(0), true, false, false, true), Some(2));
        assert_eq!(queue.pick(Some(2), true, false, false, false), None);
        assert_eq!(queue.pick(Some(2), true, true, false, false), Some(0));
        assert_eq!(queue.pick(Some(2), false, false, false, true), Some(0));
        assert_eq!(queue.pick(Some(0), false, false, false, true), None);
    }

    #[test]
    fn dropped_songs_go_to_the_end() {
        let mut queue = queue(&[MediaKind::Audio; 2]);
        let files = ["0", "elsewhere/a.mp3", "1"].map(PathBuf::from);
        queue.drop_in(files.to_vec(), Some(Path::new("0")));
        let paths: Vec<_> = queue
            .list
            .entries
            .iter()
            .map(|one| &one.file.path)
            .collect();
        assert_eq!(paths, ["0", "elsewhere/a.mp3", "1"].map(Path::new));
        assert_eq!(queue.list.entries[1].name, "a.mp3");
        assert!(queue.list.is_own);
    }

    #[test]
    fn a_random_order_plays_each_once() {
        let mut queue = queue(&[MediaKind::Audio; 12]);
        let mut at = 5;
        let mut seen = HashSet::from([at]);
        while let Some(next) = queue.pick(Some(at), true, false, true, true) {
            assert!(seen.insert(next), "{next} came twice");
            at = next;
        }
        assert_eq!(seen.len(), 12);
    }
}
