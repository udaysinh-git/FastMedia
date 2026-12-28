//! What a film shows under the pointer over its timeline. A thread of its own makes the pictures while
//! the pointer is there, the nearest first. Only for files of this computer, since each picture reads
//! from the file.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use egui::{Context, TextureHandle, TextureId, Vec2};
use fm_core::{Cancel, MediaKind, PixelBuf};
use fm_video::{Wake, film_still_at};

use crate::redraw::Dirty;
use crate::startup::spawn;
use crate::state::WindowState;

/// Points.
const WIDTH: f32 = 160.0;
/// The long edge in pixels, for a screen with a scale of 200%.
const EDGE: u32 = 320;
/// The film has so many pictures, but none closer than this to the next one.
const MOST: u32 = 200;
const CLOSEST: Duration = Duration::from_secs(2);
/// How many pictures on each side of the pointer are made ahead.
const AHEAD: u32 = 3;

/// Its own, in `viewer.parts.previews`.
#[derive(Default)]
pub(crate) struct State {
    film: Option<Film>,
}

struct Film {
    path: PathBuf,
    length: Duration,
    work: Arc<Work>,
    shown: RefCell<HashMap<u32, TextureHandle>>,
}

struct Work {
    desk: Mutex<Desk>,
    changed: Condvar,
    cancel: Cancel,
}

#[derive(Default)]
struct Desk {
    wanted: Option<u32>,
    /// `None` for one that is being made or cannot be made.
    made: HashMap<u32, Option<PixelBuf>>,
    has_news: bool,
}

impl Work {
    fn desk(&self) -> MutexGuard<'_, Desk> {
        self.desk.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for Film {
    fn drop(&mut self) {
        self.work.cancel.cancel();
        // The thread either sees that, or waits already.
        drop(self.work.desk());
        self.work.changed.notify_all();
    }
}

/// The time from one picture to the next.
fn gap(length: Duration) -> Duration {
    (length / MOST).max(CLOSEST)
}

/// The number of the picture for a time.
fn step(at: Duration, length: Duration) -> u32 {
    (at.as_secs_f64() / gap(length).as_secs_f64()) as u32
}

impl Desk {
    /// The picture to make now.
    fn next(&self, last: u32) -> Option<u32> {
        let wanted = self.wanted?;
        (0..=AHEAD)
            .flat_map(|far| [wanted.checked_add(far), wanted.checked_sub(far)])
            .flatten()
            .find(|number| *number <= last && !self.made.contains_key(number))
    }
}

impl State {
    /// The picture for this time, with its size in points.
    pub(super) fn show(&self, ctx: &Context, at: Option<Duration>) -> Option<(TextureId, Vec2)> {
        let film = self.film.as_ref()?;
        let number = step(at?, film.length);
        let mut shown = film.shown.borrow_mut();
        if !shown.contains_key(&number)
            && let Some(Some(pixels)) = film.work.desk().made.get(&number)
        {
            shown.insert(number, crate::files::texture(ctx, pixels));
        }
        let texture = shown.get(&number)?;
        let size = texture.size_vec2();
        // An upright film is not wider than others are high.
        Some((texture.id(), size * (WIDTH / size.max_elem().max(1.0))))
    }
}

/// Once per frame.
pub(super) fn follow(window: &mut WindowState) {
    let viewer = &mut window.viewer;
    let film = &viewer.film;
    let is_film = film.kind() == Some(MediaKind::Video)
        && film
            .location()
            .is_some_and(|at| at.path.as_local().is_some());
    let file = film.file().filter(|_| is_film);
    let state = &mut viewer.parts.previews;
    if state.film.as_ref().map(|film| film.path.as_path()) != file {
        state.film = None;
    }
    let wanted = viewer.controls.hover.get();
    if state.film.is_none()
        && let (Some(path), Some(wake), Some(_)) = (file, film.waker(), wanted)
        && let Some(length) = film.playback().and_then(|now| now.duration)
        && !length.is_zero()
    {
        state.film = Some(start(path.to_owned(), length, wake));
    }
    let Some(film) = &state.film else { return };
    let wanted = wanted.map(|at| step(at, film.length));
    let mut desk = film.work.desk();
    if desk.wanted != wanted {
        desk.wanted = wanted;
        film.work.changed.notify_all();
    }
    if std::mem::take(&mut desk.has_news) {
        window.dirty |= Dirty::CHROME;
    }
}

fn start(path: PathBuf, length: Duration, wake: Wake) -> Film {
    let work = Arc::new(Work {
        desk: Mutex::default(),
        changed: Condvar::new(),
        cancel: Cancel::new(),
    });
    let (worker, file) = (Arc::clone(&work), path.clone());
    let started = spawn("previews", move || {
        let last = step(length, length);
        let mut desk = worker.desk();
        while !worker.cancel.is_cancelled() {
            let Some(number) = desk.next(last) else {
                let waited = worker.changed.wait(desk);
                desk = waited.unwrap_or_else(PoisonError::into_inner);
                continue;
            };
            desk.made.insert(number, None);
            drop(desk);
            let made = film_still_at(&file, gap(length) * number, EDGE, &worker.cancel);
            let still = made
                .inspect_err(|error| tracing::debug!(%error, "no picture for the timeline"))
                .ok()
                .and_then(|made| fm_engine::turned(made.still.pixels, made.still.orientation).ok());
            desk = worker.desk();
            desk.made.insert(number, still);
            desk.has_news = true;
            wake();
        }
    });
    if let Err(error) = started {
        tracing::warn!(%error, "the timeline shows no pictures");
    }
    Film {
        path,
        length,
        work,
        shown: RefCell::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nearest_pictures_come_first() {
        let length = Duration::from_secs(3600);
        assert_eq!(gap(length), Duration::from_secs(18));
        assert_eq!(gap(Duration::from_secs(60)), CLOSEST);
        let last = step(length, length);
        assert_eq!(last, MOST);
        let mut desk = Desk {
            wanted: Some(1),
            ..Desk::default()
        };
        let mut order = Vec::new();
        while let Some(number) = desk.next(last) {
            desk.made.insert(number, None);
            order.push(number);
        }
        assert_eq!(order, [1, 2, 0, 3, 4]);
        desk.wanted = None;
        assert_eq!(desk.next(last), None);
    }
}
