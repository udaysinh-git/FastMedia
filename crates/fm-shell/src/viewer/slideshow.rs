//! Goes through the folder by itself. A picture stays for some seconds, an animated one at least
//! until it was seen once, and a film or a song plays to its end.

use std::time::{Duration, Instant};

use egui::{Id, LayerId, Order, Ui, pos2, vec2};
use fm_config::SlideshowOrder;
use fm_core::{GridSource as _, ItemId, ListState, MediaKind, SetSnapshot};
use fm_ui::t;
#[cfg(feature = "video")]
use fm_video::{Command as FilmOrder, Stage as Phase};

use super::moves::To;
use super::shuffle::Shuffle;
use super::{SyncCx, Wake, canvas_region};
use crate::commands::{Command, Contexts, Outcome};
use crate::redraw::Dirty;
use crate::screen::{ScreenCx, ScreenOut};
use crate::state::{Mode, WindowState};

/// An animation that is longer than this is cut.
const LONGEST: Duration = Duration::from_secs(60);
/// While the folder is still being listed, its end may not be the end.
const LISTING: Duration = Duration::from_millis(200);

/// Its own, in `viewer.parts.slideshow`.
#[derive(Default)]
pub(crate) struct State {
    run: Option<Run>,
    /// Chosen with the wheel, for this window.
    seconds: Option<u32>,
}

#[derive(Default)]
struct Run {
    was_full_screen: bool,
    paused: bool,
    clock: Clock,
    shuffle: Shuffle<ItemId>,
    /// Of a random order, known early so that it can be decoded.
    next: Option<ItemId>,
    /// The user does not want to wait.
    skip: bool,
    /// The item in focus has not been told to play.
    is_new: bool,
    /// The last item was there.
    is_over: bool,
    cover: Cover,
}

/// What lies over the picture while one gives way to the next.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Cover {
    #[default]
    None,
    /// The old picture leaves since then.
    Out(Instant),
    /// The new one is on its way.
    Full,
    In(Instant),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Sight {
    /// Not on screen yet.
    Waiting,
    Still,
    Animation {
        seen: bool,
    },
    Film {
        ended: bool,
    },
}

/// How long the item has been there. The pauses do not count.
#[derive(Debug, Default)]
struct Clock {
    item: Option<ItemId>,
    since: Option<Instant>,
    spent: Duration,
    /// The frame of the animation that was on screen last, and whether all have been.
    frame: u32,
    has_come_round: bool,
}

impl Clock {
    /// Returns whether the item is another one.
    fn follow(&mut self, item: ItemId) -> bool {
        let is_new = self.item != Some(item);
        if is_new {
            *self = Self {
                item: Some(item),
                ..Self::default()
            };
        }
        is_new
    }

    /// Whether the time of the item is over.
    fn step(
        &mut self,
        sight: Sight,
        paused: bool,
        length: Duration,
        now: Instant,
        wake: &mut Wake,
    ) -> bool {
        match sight {
            Sight::Waiting => false,
            Sight::Film { ended } => ended && !paused,
            Sight::Still | Sight::Animation { .. } if paused => {
                if let Some(since) = self.since.take() {
                    self.spent += now.saturating_duration_since(since);
                }
                false
            }
            Sight::Still | Sight::Animation { seen: true } => self.over(length, now, wake),
            Sight::Animation { seen: false } => self.over(length.max(LONGEST), now, wake),
        }
    }

    fn over(&mut self, length: Duration, now: Instant, wake: &mut Wake) -> bool {
        let since = *self.since.get_or_insert(now);
        wake.over(since, length.saturating_sub(self.spent), now)
    }
}

impl State {
    pub(super) fn is_on(&self) -> bool {
        self.run.is_some()
    }
}

pub(crate) fn is_on(window: &WindowState) -> bool {
    window.viewer.parts.slideshow.is_on()
}

pub(crate) fn runs(window: &WindowState) -> bool {
    let run = &window.viewer.parts.slideshow.run;
    run.as_ref().is_some_and(|run| !run.paused)
}

/// Starts or stops it. Returns whether the window has to fill the screen now.
pub(crate) fn toggle(window: &mut WindowState) -> bool {
    window.dirty |= Dirty::CHROME | Dirty::MEDIA;
    let state = &mut window.viewer.parts.slideshow;
    match state.run.take() {
        Some(run) => run.was_full_screen,
        None => {
            state.run = Some(Run {
                was_full_screen: window.full_screen,
                ..Run::default()
            });
            true
        }
    }
}

/// Goes on at once.
pub(crate) fn skip(window: &mut WindowState) -> Outcome {
    let Some(run) = &mut window.viewer.parts.slideshow.run else {
        return Outcome::Ignored;
    };
    run.skip = true;
    window.dirty |= Dirty::MEDIA;
    Outcome::Done
}

pub(crate) fn pause(window: &mut WindowState, now: Instant) -> Outcome {
    let Some(run) = &mut window.viewer.parts.slideshow.run else {
        return Outcome::Ignored;
    };
    run.paused = !run.paused;
    let text = if run.paused {
        t!("slideshow-paused")
    } else {
        t!("slideshow-goes-on")
    };
    #[cfg(feature = "video")]
    window.viewer.film.order(FilmOrder::Pause(run.paused));
    window.viewer.controls.tell(text, now);
    window.dirty |= Dirty::CHROME;
    Outcome::Done
}

/// Longer or shorter by so many steps, for the pictures of this window.
pub(crate) fn change_seconds(window: &mut WindowState, steps: i32, now: Instant) -> Outcome {
    let usual = window.settings.slideshow.seconds;
    let state = &mut window.viewer.parts.slideshow;
    let mut seconds = state.seconds.unwrap_or(usual);
    for _ in 0..steps.unsigned_abs().min(100) {
        seconds = if steps > 0 {
            longer(seconds)
        } else {
            shorter(seconds)
        };
    }
    state.seconds = Some(seconds);
    let text = t!("slideshow-seconds", seconds = seconds.to_string());
    window.viewer.controls.tell(text, now);
    window.dirty |= Dirty::CHROME;
    Outcome::Done
}

fn longer(seconds: u32) -> u32 {
    let step = match seconds {
        ..10 => 1,
        10..60 => 5,
        60..600 => 60,
        _ => 600,
    };
    ((seconds / step + 1) * step).min(3600)
}

fn shorter(seconds: u32) -> u32 {
    let step = match seconds {
        ..=10 => 1,
        11..=60 => 5,
        61..=600 => 60,
        _ => 600,
    };
    ((seconds.div_ceil(step) - 1) * step).max(1)
}

/// The context of its keys while it runs.
pub(super) fn contexts(window: &WindowState) -> Contexts {
    if is_on(window) {
        Contexts::SLIDESHOW
    } else {
        Contexts::empty()
    }
}

/// The picture that a random order shows after this one, for the demand.
pub(super) fn upcoming(window: &WindowState) -> Option<ItemId> {
    window.viewer.parts.slideshow.run.as_ref()?.next
}

/// Once per frame. The clock is `cx.now`, and `wake` asks for a frame later.
pub(super) fn follow(window: &mut WindowState, cx: &SyncCx<'_>, wake: &mut Wake) {
    let state = &mut window.viewer.parts.slideshow;
    let Some(mut run) = state.run.take() else {
        return;
    };
    let slideshow = &window.settings.slideshow;
    let seconds = state.seconds.unwrap_or(slideshow.seconds);
    if window.mode == Mode::Browser {
        return;
    }
    if let Some(item) = window.focus {
        let half = Duration::from_millis(slideshow.fade_ms.into()) / 2;
        let length = Duration::from_secs(seconds.into());
        run.step(window, cx, wake, item, (length, half));
    }
    window.viewer.parts.slideshow.run = Some(run);
}

impl Run {
    fn step(
        &mut self,
        window: &mut WindowState,
        cx: &SyncCx<'_>,
        wake: &mut Wake,
        item: ItemId,
        (length, half): (Duration, Duration),
    ) {
        if self.clock.follow(item) {
            self.shuffle.note(item);
            self.next = None;
            self.is_new = true;
            self.is_over = false;
            if matches!(self.cover, Cover::Out(_)) {
                // The user was faster.
                self.cover = Cover::None;
            }
        }
        let sight = self.sight(window, cx, item);
        if self.is_new && sight != Sight::Waiting {
            self.is_new = false;
            // A film that comes by going through a folder can be paused by the settings.
            #[cfg(feature = "video")]
            if !self.paused {
                window.viewer.film.order(FilmOrder::Pause(false));
            }
            if window.settings.slideshow.order == SlideshowOrder::Random {
                self.next = self.choose(window, cx, item).ok().flatten();
                window.dirty |= Dirty::MEDIA;
            }
        }
        self.uncover(window, sight, half, cx.now);

        let stays = match sight {
            // The way out belongs to the time of the picture.
            Sight::Film { .. } => length,
            _ => length.saturating_sub(half),
        };
        let is_due = self.clock.step(sight, self.paused, stays, cx.now, wake);
        let skips = std::mem::take(&mut self.skip);
        let goes = if skips || is_due && half.is_zero() {
            true
        } else if is_due {
            if !matches!(self.cover, Cover::Out(_)) {
                self.cover = Cover::Out(cx.now);
                window.dirty |= Dirty::CHROME | Dirty::FLIGHT;
            }
            matches!(self.cover, Cover::Out(since) if cx.now >= since + half)
        } else {
            false
        };
        if goes {
            if turn_page(window, item, sight, cx.now) {
                // The next page counts like the next picture.
                self.clock = Clock {
                    item: Some(item),
                    ..Clock::default()
                };
                self.cover = if skips || half.is_zero() {
                    Cover::None
                } else {
                    Cover::Full
                };
                return;
            }
            match self.choose(window, cx, item) {
                Ok(next) => {
                    // Seen to its end, so it starts over the next time.
                    if window.viewer.pages.count(item) > 1 {
                        window.viewer.turn_page(item, To::First, cx.now);
                    }
                    self.go(window, item, next, skips, half);
                }
                // More of the folder may come.
                Err(()) => {
                    self.skip = skips;
                    wake.at(Some(cx.now + LISTING));
                }
            }
        }
    }

    fn go(
        &mut self,
        window: &mut WindowState,
        item: ItemId,
        next: Option<ItemId>,
        skips: bool,
        half: Duration,
    ) {
        window.dirty |= Dirty::CHROME | Dirty::MEDIA;
        self.cover = if skips || half.is_zero() {
            Cover::None
        } else {
            Cover::Full
        };
        match next {
            None => self.is_over = true,
            Some(next) if next == item => {
                self.clock = Clock::default();
                #[cfg(feature = "video")]
                for order in [
                    FilmOrder::SeekTo {
                        to: 0.0,
                        exact: true,
                    },
                    FilmOrder::Pause(self.paused),
                ] {
                    window.viewer.film.order(order);
                }
            }
            Some(next) => {
                window.focus = Some(next);
                // The name of each picture would lie over it.
                window.viewer.named = None;
            }
        }
    }

    /// The item after this one. `Ok(None)` is the end, and an error means that the folder is not
    /// known well enough.
    fn choose(
        &mut self,
        window: &WindowState,
        cx: &SyncCx<'_>,
        item: ItemId,
    ) -> Result<Option<ItemId>, ()> {
        let set = window.set.and_then(|set| cx.engine.snapshot(set));
        let set = set.ok_or(())?;
        let settings = &window.settings.slideshow;
        if settings.order == SlideshowOrder::Random {
            if let Some(next) = self.next.filter(|next| set.index_of(*next).is_some()) {
                return Ok(Some(next));
            }
            let all: Vec<_> = (0..set.len()).filter_map(|at| shown(&set, at)).collect();
            return Ok(self.shuffle.next(&all, settings.repeat));
        }
        // The one after a deleted item has taken its place.
        let last = window.viewer.moves.last_index();
        let after = set.index_of(item).map_or(last, |at| at + 1);
        let mut rest = after..set.len();
        if let Some(next) = rest.find_map(|at| shown(&set, at)) {
            return Ok(Some(next));
        }
        if matches!(set.state, ListState::Listing { .. }) {
            return Err(());
        }
        let first = || (0..set.len()).find_map(|at| shown(&set, at));
        Ok(settings.repeat.then(first).flatten())
    }

    #[cfg_attr(not(feature = "video"), allow(unused_variables))]
    fn sight(&mut self, window: &WindowState, cx: &SyncCx<'_>, item: ItemId) -> Sight {
        let viewer = &window.viewer;
        #[cfg(feature = "video")]
        if let Some(now) = viewer.film.playback() {
            return match now.stage {
                Phase::Ready => Sight::Film { ended: now.ended },
                Phase::Failed(_) => Sight::Still,
                Phase::Idle | Phase::Opening => Sight::Waiting,
            };
        }
        if viewer.has_picture() {
            return match super::anim_bar::animation(&viewer.stage.borrow()) {
                Some(player) => {
                    let (frame, _) = player.position();
                    let clock = &mut self.clock;
                    clock.has_come_round |= frame < clock.frame || player.is_paused();
                    clock.frame = frame;
                    Sight::Animation {
                        seen: clock.has_come_round,
                    }
                }
                None => Sight::Still,
            };
        }
        let mut view = cx.engine.view(item);
        viewer.correct(Some(item), &mut view);
        if view.error.is_some() {
            Sight::Still
        } else {
            Sight::Waiting
        }
    }

    /// Lets the new picture come out, and asks for frames as long as something fades.
    fn uncover(&mut self, window: &mut WindowState, sight: Sight, half: Duration, now: Instant) {
        if self.cover == Cover::Full && sight != Sight::Waiting && !self.is_over {
            self.cover = Cover::In(now);
        }
        if let Cover::In(since) = self.cover
            && now >= since + half
        {
            self.cover = Cover::None;
            window.dirty |= Dirty::CHROME;
        }
        if matches!(self.cover, Cover::In(_) | Cover::Out(_)) {
            window.dirty |= Dirty::CHROME | Dirty::FLIGHT;
        }
    }

    /// How much of the picture is hidden.
    fn hidden(&self, half: Duration, now: Instant) -> f32 {
        let part = |since: Instant| {
            let passed = now.saturating_duration_since(since).as_secs_f32();
            (passed / half.as_secs_f32().max(0.001)).min(1.0)
        };
        match self.cover {
            Cover::None => 0.0,
            Cover::Out(since) => part(since),
            Cover::Full => 1.0,
            Cover::In(since) => 1.0 - part(since),
        }
    }
}

/// Goes on inside a comic or a PDF, up to its last page.
fn turn_page(window: &mut WindowState, item: ItemId, sight: Sight, now: Instant) -> bool {
    let turns = sight == Sight::Still && window.viewer.turn_page(item, To::Next, now);
    if turns {
        window.viewer.named = None;
        window.dirty |= Dirty::CHROME | Dirty::MEDIA;
    }
    turns
}

/// The item at this place, if a slideshow has something to show of it.
fn shown(set: &SetSnapshot, at: usize) -> Option<ItemId> {
    let item = set.item_at(at)?;
    let kind = set.row(item)?.kind;
    (!matches!(kind, MediaKind::Folder | MediaKind::Other)).then_some(item)
}

/// In each pass of egui, over the picture.
pub(super) fn show(ui: &mut Ui, cx: &ScreenCx<'_>, out: &mut ScreenOut) {
    let window = cx.window;
    let Some(run) = &window.viewer.parts.slideshow.run else {
        return;
    };
    if run.is_over {
        out.commands.push(Command::new("view.slideshow"));
        return;
    }
    let ctx = ui.ctx();
    let half = Duration::from_millis(window.settings.slideshow.fade_ms.into()) / 2;
    let hidden = run.hidden(half, cx.now);
    if hidden > 0.0 {
        let size = ctx.content_rect().size() * cx.scale;
        let region = canvas_region(window, [size.x, size.y], cx.scale);
        let rect = egui::Rect::from_min_size(
            pos2(region.x, region.y) / cx.scale,
            vec2(region.width, region.height) / cx.scale,
        );
        let options = &window.viewer.options;
        let [r, g, b] = options.canvas_color(window.full_screen, cx.theme);
        let color = egui::Color32::from_rgba_premultiplied(r, g, b, 255).gamma_multiply(hidden);
        let layer = LayerId::new(Order::Middle, Id::unique("slideshow"));
        ctx.layer_painter(layer).rect_filled(rect, 0.0, color);
    }
    // The wheel over the bar of a picture. That of a film has a volume to change.
    #[cfg(feature = "video")]
    if window.viewer.film.kind().is_some() {
        return;
    }
    let notches = fm_ui::timeline::wheel(ui);
    let bar = ctx.memory(|memory| memory.area_rect(Id::unique("controller")));
    let is_over = bar.zip(ctx.pointer_latest_pos());
    if notches != 0.0
        && window.viewer.controls.is_shown()
        && is_over.is_some_and(|(bar, at)| bar.contains(at))
    {
        let steps = notches.signum() * notches.abs().round().max(1.0);
        out.commands.push(Command {
            arg: Some(format!("{steps:.0}").into()),
            ..Command::new("view.slideshow_seconds")
        });
    }
}

/// `off`, `paused` or `on`, for scripts.
#[cfg(feature = "automation")]
pub(crate) fn word(window: &WindowState) -> &'static str {
    match &window.viewer.parts.slideshow.run {
        None => "off",
        Some(run) if run.paused => "paused",
        Some(_) => "on",
    }
}

#[cfg(test)]
mod tests {
    use fm_core::SetId;

    use super::*;

    const LENGTH: Duration = Duration::from_secs(5);

    fn item(slot: u32) -> ItemId {
        ItemId {
            set: SetId(1),
            slot,
        }
    }

    #[test]
    fn three_pictures_and_a_film_change_on_time() {
        let start = Instant::now();
        let mut clock = Clock::default();
        let mut now = start;
        let mut changes = Vec::new();
        for slot in 0..4 {
            assert!(clock.follow(item(slot)));
            let shown = now;
            loop {
                let mut wake = Wake::default();
                let film_end = shown + Duration::from_secs(2);
                let sight = if slot == 3 {
                    wake.at((now < film_end).then_some(film_end));
                    let ended = now >= film_end;
                    Sight::Film { ended }
                } else {
                    Sight::Still
                };
                if clock.step(sight, false, LENGTH, now, &mut wake) {
                    break;
                }
                now = wake.0.unwrap();
            }
            changes.push((now - start).as_secs());
        }
        assert_eq!(changes, [5, 10, 15, 17]);
    }

    #[test]
    fn a_comic_shows_all_its_pages() {
        let from = crate::state::Origin::System;
        let mut window = WindowState::new(fm_core::ViewId(0), Mode::Viewer { from });
        let view = fm_engine::ItemView {
            pages: Some(3),
            ..fm_engine::ItemView::default()
        };
        window.viewer.pages.follow(item(0), &view, || None);
        let now = Instant::now();
        assert!(!turn_page(&mut window, item(0), Sight::Waiting, now));
        assert!(turn_page(&mut window, item(0), Sight::Still, now));
        assert!(turn_page(&mut window, item(0), Sight::Still, now));
        assert!(
            !turn_page(&mut window, item(0), Sight::Still, now),
            "the last"
        );
        assert_eq!(window.viewer.pages.page_of(item(0)), 2);
    }

    #[test]
    fn a_pause_does_not_count() {
        let start = Instant::now();
        let mut clock = Clock::default();
        clock.follow(item(0));
        let mut step = |seconds, sight, paused| {
            let now = start + Duration::from_secs(seconds);
            clock.step(sight, paused, LENGTH, now, &mut Wake::default())
        };
        assert!(!step(0, Sight::Waiting, false));
        assert!(!step(3, Sight::Still, false), "it has just come");
        assert!(!step(6, Sight::Still, true));
        assert!(!step(100, Sight::Still, true));
        assert!(!step(100, Sight::Still, false));
        assert!(!step(101, Sight::Still, false));
        assert!(!step(103, Sight::Animation { seen: false }, false));
        assert!(step(103, Sight::Still, false));
        assert!(!step(103, Sight::Film { ended: true }, true));
    }

    #[test]
    fn the_wheel_takes_larger_steps_for_longer_times() {
        for (before, up, down) in [
            (1, 2, 1),
            (5, 6, 4),
            (10, 15, 9),
            (12, 15, 10),
            (60, 120, 55),
            (3600, 3600, 3000),
        ] {
            assert_eq!((longer(before), shorter(before)), (up, down), "{before}");
        }
    }
}
