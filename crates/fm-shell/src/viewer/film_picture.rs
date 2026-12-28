//! How a film is cut, shaped and turned. The viewer does that when it draws a frame, so that it
//! happens at once and also while the film is paused. mpv only looks for black bars, changes the
//! colours, and turns the frames of a film with subtitles, which it draws into them.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use fm_canvas::FitMode;
use fm_config::{CropBars, Settings};
use fm_core::{MediaKind, Orientation, Size};
use fm_gpu::Rect;
use fm_motion::{Curve, Eased};
use fm_ui::t;
use fm_video::{
    BARS_FOUND, BarFinder, Command as Order, Kept, Playback, Player, Stage, bars_filter,
};

use super::subtitle_room::{chosen, second};
use super::{SyncCx, Wake};
use crate::redraw::Dirty;
use crate::state::WindowState;

/// The picture takes its new shape in this time.
const RESHAPE: Duration = Duration::from_millis(240);
/// The user waits for the answer.
const LOOK_EVERY: Duration = Duration::from_millis(150);
/// Of a film that changes its shape.
const FOLLOW_EVERY: Duration = Duration::from_millis(500);
/// So many answers in a row decide.
const ANSWERS: usize = 4;
/// When the filter runs and finds nothing in this time, the scene is black.
const LOOK_FOR: Duration = Duration::from_secs(4);
/// But never before it was asked so often. There is one question for each frame, and a slow computer
/// draws only a few in that time.
const LEAST_LOOKS: u32 = 3 * ANSWERS as u32;
/// A slow computer needs a while until the filter runs.
const START_FOR: Duration = Duration::from_secs(12);
const VF: &str = "vf";

/// Width by height, with the word for commands.
pub(crate) const ASPECTS: [(&str, f32); 3] =
    [("16:9", 16.0 / 9.0), ("4:3", 4.0 / 3.0), ("2.35:1", 2.35)];

/// The colours in steps from the usual ones.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Adjusted {
    pub brightness: i32,
    pub contrast: i32,
    pub saturation: i32,
    pub gamma: i32,
}

impl Adjusted {
    /// The part of the picture with this name.
    pub fn part(&mut self, name: &str) -> Option<&mut i32> {
        Some(match name {
            "brightness" => &mut self.brightness,
            "contrast" => &mut self.contrast,
            "saturation" => &mut self.saturation,
            "gamma" => &mut self.gamma,
            _ => return None,
        })
    }

    fn filter(self) -> String {
        let times = |steps: i32| 1.0 + 0.1 * f64::from(steps);
        format!(
            "@adjust:lavfi=[eq=brightness={:.2}:contrast={:.1}:saturation={:.1}:gamma={:.1}]",
            0.05 * f64::from(self.brightness),
            times(self.contrast),
            times(self.saturation),
            times(self.gamma),
        )
    }
}

/// What the key W goes through.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Bars {
    #[default]
    Whole,
    Cut,
    /// Without bars, and the picture covers the window.
    Filled,
}

struct Look {
    finder: BarFinder,
    since: Instant,
    /// The first word of the filter, whatever it says.
    answered: Option<Instant>,
    asked: Instant,
    looks: u32,
}

/// One film, except for what is said to be for all.
#[derive(Default)]
struct State {
    /// The turn that the user has added to that of the file.
    turn: Orientation,
    /// An index of [`ASPECTS`].
    aspect: Option<usize>,
    adjusted: Adjusted,
    /// The usual colours show for a comparison.
    plain: bool,
    bars: Bars,
    looks: Option<Look>,
    kept: Option<Kept>,
    /// The fit before the picture covered the window.
    fit: Option<FitMode>,

    /// Of the file.
    turned: Orientation,
    /// mpv has to turn the frames, and it does.
    asks_mpv: bool,
    mpv_turns: bool,
    /// The filters for mpv, as they were sent last. For all films.
    sent: String,
    /// What the frame shows, and the change to it.
    shown: Option<Kept>,
    change: Option<Eased>,
    changes: u64,
}

impl State {
    fn whole_turn(&self) -> Orientation {
        turned_after(self.turned, self.turn)
    }

    fn filters(&self, bars: Option<bool>) -> String {
        let mut all: Vec<String> = bars.map(bars_filter).into_iter().collect();
        if self.asks_mpv {
            all.push(turn_filter(self.whole_turn()).into());
        }
        if self.adjusted != Adjusted::default() && !self.plain {
            all.push(self.adjusted.filter());
        }
        all.join(",")
    }
}

/// One per window, shared by the film and its view. Clones have to show the same.
#[derive(Clone, Default)]
pub(crate) struct Shape(Rc<RefCell<State>>);

impl Shape {
    /// The playback with the size and the turn that the user has chosen. The viewer reads it only
    /// here.
    pub fn read(&self, player: &Player) -> Playback {
        let mut now = player.playback();
        let state = &mut *self.0.borrow_mut();
        state.turned = now.orientation;
        let turn = state.whole_turn();
        if let Some([width, height]) = now.size {
            let mut size = [width as f32, height as f32];
            if let Some(index) = state.aspect {
                size[0] = size[1] * ASPECTS[index].1;
            }
            let kept = state.shown.unwrap_or(Kept::ALL);
            let mut size = [size[0] * kept.width, size[1] * kept.height];
            if state.mpv_turns && turn.swaps_axes() {
                size.reverse();
            }
            now.size = Some(size.map(|side| (side.round() as u32).max(1)));
        }
        now.orientation = if state.mpv_turns {
            Orientation::Normal
        } else {
            turn
        };
        now
    }

    /// Once per frame, before the size is read. What changes between two frames would be drawn with
    /// the camera of the last one.
    pub fn update(&self, player: &Player) {
        let now = player.playback();
        let state = &mut *self.0.borrow_mut();
        state.turned = now.orientation;
        state.mpv_turns = mpv_turns(state, &now);
        let kept = state.kept.filter(|_| state.bars != Bars::Whole);
        if kept != state.shown {
            state.shown = kept;
            state.changes += 1;
            state.change = Some(Eased::new(0.0, 1.0, RESHAPE, Curve::EaseOut));
        }
    }

    /// The part of the upright picture to show.
    pub fn source(&self) -> Rect {
        let state = self.0.borrow();
        state
            .shown
            .map_or(Rect::UNIT, |kept| upright(kept, state.whole_turn()))
    }

    /// Counts the cuts, and says how far the last one has come, from 0 to 1.
    pub fn change(&self) -> (u64, f32) {
        let state = self.0.borrow();
        let covered = state.change.as_ref().map_or(1.0, Eased::value);
        (state.changes, covered)
    }

    /// Before another film. `turn` is the one that is kept for it. Returns what mpv has to know.
    pub fn open(&self, turn: Orientation, settings: &Settings) -> Option<Order> {
        let state = &mut *self.0.borrow_mut();
        let for_all = settings.text("playback.adjust") == "for_all";
        let is_automatic = settings.playback.crop_bars == CropBars::Automatic;
        *state = State {
            turn,
            adjusted: state.adjusted,
            plain: state.plain,
            fit: state.fit,
            sent: std::mem::take(&mut state.sent),
            changes: state.changes,
            bars: if is_automatic { Bars::Cut } else { Bars::Whole },
            ..State::default()
        };
        if !for_all {
            state.adjusted = Adjusted::default();
            state.plain = false;
        }
        let filters = state.filters(None);
        (filters != state.sent).then(|| {
            state.sent.clone_from(&filters);
            Order::set(VF, filters)
        })
    }

    /// Turns or mirrors what is on screen. Returns the turn to keep.
    pub fn add_turn(&self, turn: Orientation) -> Orientation {
        let mut state = self.0.borrow_mut();
        state.turn = turned_after(state.turn, turn);
        state.turn
    }

    /// An index of [`ASPECTS`], or `None` for that of the file.
    pub fn aspect(&self) -> Option<usize> {
        self.0.borrow().aspect
    }

    pub fn set_aspect(&self, aspect: Option<usize>) {
        self.0.borrow_mut().aspect = aspect.filter(|index| *index < ASPECTS.len());
    }

    pub fn adjusted(&self) -> Adjusted {
        self.0.borrow().adjusted
    }

    pub fn adjust(&self, to: Adjusted) {
        let mut state = self.0.borrow_mut();
        (state.adjusted, state.plain) = (to, false);
    }

    /// The usual colours for a comparison, or the adjusted ones again. Returns whether these show.
    pub fn compare(&self) -> bool {
        let mut state = self.0.borrow_mut();
        state.plain = !state.plain;
        !state.plain
    }

    pub fn bars(&self) -> Bars {
        self.0.borrow().bars
    }
}

/// W: without the bars, then over the whole window, then as the film is.
pub(crate) fn next_bars(window: &mut WindowState, now: Instant) {
    let shape = window.viewer.film.shape().clone();
    let mut state = shape.0.borrow_mut();
    let mode = window.settings.playback.crop_bars;
    if state.looks.is_some() && mode == CropBars::Manual {
        return;
    }
    let covers = window.viewer.stage.borrow().camera.fit() == FitMode::Fill;
    let said = match state.bars {
        Bars::Whole if mode == CropBars::Off => {
            drop(state);
            cover(window);
            Some(t!("film-fills"))
        }
        Bars::Whole => {
            state.bars = Bars::Cut;
            state.kept = None;
            if mode == CropBars::Manual {
                state.looks = Some(Look {
                    finder: BarFinder::default(),
                    since: now,
                    answered: None,
                    asked: now,
                    looks: 0,
                });
            }
            None
        }
        Bars::Cut if !covers => {
            drop(state);
            cover(window);
            Some(t!("film-fills"))
        }
        Bars::Cut | Bars::Filled => {
            state.bars = Bars::Whole;
            state.looks = None;
            let fit = state.fit.take();
            drop(state);
            if let Some(fit) = fit {
                window.viewer.stage.borrow_mut().camera.set_fit(fit);
            }
            Some(t!("film-whole"))
        }
    };
    if let Some(said) = said {
        window.viewer.controls.tell(said, now);
    }
    window.dirty |= Dirty::CHROME | Dirty::MEDIA | Dirty::FLIGHT;
}

fn cover(window: &mut WindowState) {
    let camera = &mut window.viewer.stage.borrow_mut().camera;
    let mut state = window.viewer.film.shape().0.borrow_mut();
    state.bars = Bars::Filled;
    state.fit = Some(camera.fit()).filter(|fit| *fit != FitMode::Fill);
    camera.set_fit(FitMode::Fill);
    window.dirty |= Dirty::CHROME | Dirty::MEDIA | Dirty::FLIGHT;
}

/// Once per frame.
pub(super) fn follow(window: &mut WindowState, cx: &SyncCx<'_>, wake: &mut Wake) {
    let shape = window.viewer.film.shape().clone();
    let is_film = window.viewer.film.kind() == Some(MediaKind::Video);
    let now = window.viewer.film.playback();
    let now = now.filter(|now| is_film && now.stage == Stage::Ready);
    let mut state = shape.0.borrow_mut();
    if !is_film || state.bars != Bars::Filled {
        // The next picture fits as the ones before.
        if let Some(fit) = state.fit.take() {
            window.viewer.stage.borrow_mut().camera.start_with(fit);
            window.dirty |= Dirty::MEDIA;
        }
    }
    let Some(now) = now else { return };
    if let Some(change) = &mut state.change {
        if !change.step(cx.step.movement()) {
            state.change = None;
        }
        window.dirty |= Dirty::MEDIA | Dirty::FLIGHT;
    }

    let mode = window.settings.playback.crop_bars;
    let is_automatic = mode == CropBars::Automatic && state.bars != Bars::Whole;
    if is_automatic && state.looks.is_none() {
        state.looks = Some(Look {
            finder: BarFinder::default(),
            since: cx.now,
            answered: None,
            asked: cx.now,
            looks: 0,
        });
    } else if mode == CropBars::Off {
        state.looks = None;
        state.kept = None;
    }
    let mut said = None;
    let mut covers = false;
    let bars_state = state.bars;
    let mut found = None;
    if let Some(look) = &mut state.looks {
        let every = if is_automatic {
            FOLLOW_EVERY
        } else {
            LOOK_EVERY
        };
        let is_due = cx.now >= look.asked + every;
        if is_due && (now.is_playing() || !is_automatic) {
            look.asked = cx.now;
            look.looks += 1;
            let size = stored_size(&now);
            let answer = now.watched.get(BARS_FOUND);
            if answer.is_some_and(|answer| answer.contains("cropdetect")) {
                look.answered.get_or_insert(cx.now);
            }
            found = answer
                .zip(size)
                .and_then(|(answer, size)| look.finder.look(answer, size, ANSWERS));
            window.viewer.film.order(Order::Read(BARS_FOUND));
        }
        if now.is_playing() || !is_automatic {
            wake.at(Some(look.asked + every));
        }
        if !is_automatic {
            let is_refused = now.refused.contains(VF);
            let end = look
                .answered
                .map_or(look.since + START_FOR, |first| first + LOOK_FOR);
            let is_late = cx.now >= end && look.looks >= LEAST_LOOKS;
            if is_refused || is_late || found == Some(Kept::ALL) {
                if found.is_none() {
                    let has_answered = look.answered.is_some();
                    tracing::warn!(is_refused, has_answered, "no answer about the black bars");
                }
                said = Some(match found {
                    Some(_) => t!("film-no-bars"),
                    None => t!("film-bars-unknown"),
                });
                covers = found.is_some() && bars_state == Bars::Cut;
                state.looks = None;
                if !covers {
                    state.bars = Bars::Whole;
                }
            } else if found.is_some() {
                said = Some(t!("film-bars-cut"));
                state.looks = None;
            }
        }
    }
    if let Some(found) = found {
        let kept = Some(found).filter(|kept| *kept != Kept::ALL);
        if is_other(kept, state.kept) {
            state.kept = kept;
            window.dirty |= Dirty::MEDIA | Dirty::FLIGHT;
        }
    }

    let has_text = chosen(&now).is_some() || second(&now).is_some() && now.subtitles_shown;
    state.asks_mpv = has_text && state.whole_turn() != Orientation::Normal;
    let filters = state.filters(state.looks.is_some().then_some(is_automatic));
    if filters != state.sent {
        state.sent.clone_from(&filters);
        window.viewer.film.order(Order::set(VF, filters));
        window.dirty |= Dirty::MEDIA;
    }
    drop(state);
    if covers {
        cover(window);
    }
    if let Some(said) = said {
        window.viewer.controls.tell(said, cx.now);
        window.dirty |= Dirty::CHROME;
    }
}

/// Steps of the filter are no other shape.
fn is_other(new: Option<Kept>, old: Option<Kept>) -> bool {
    let (Some(new), Some(old)) = (new, old) else {
        return new.is_some() != old.is_some();
    };
    let far = |a: f32, b: f32| (a - b).abs() > 0.004;
    far(new.x, old.x)
        || far(new.y, old.y)
        || far(new.width, old.width)
        || far(new.height, old.height)
}

/// Properties of mpv: the sides of the stored picture, and those after the filters.
pub(crate) const STORED: [&str; 2] = ["video-params/w", "video-params/h"];
pub(crate) const FILTERED: [&str; 2] = ["video-out-params/w", "video-out-params/h"];

fn sides(now: &Playback, names: [&str; 2]) -> Option<[u32; 2]> {
    let side = |name: &str| now.watched.get(name)?.parse().ok();
    Some([side(names[0])?, side(names[1])?])
}

fn stored_size(now: &Playback) -> Option<[u32; 2]> {
    sides(now, STORED)
}

/// Whether the frames of mpv are upright by now. Those with a quarter turn tell it by their sides.
fn mpv_turns(state: &State, now: &Playback) -> bool {
    let is_asked = state.asks_mpv && !now.refused.contains(VF);
    if !state.whole_turn().swaps_axes() {
        return is_asked;
    }
    let before = stored_size(now);
    let after = sides(now, FILTERED);
    match before.zip(after) {
        Some(([width, height], after)) if width != height => after == [height, width],
        _ => is_asked,
    }
}

const TURNS: [Orientation; 8] = [
    Orientation::Normal,
    Orientation::FlipH,
    Orientation::Rotate180,
    Orientation::FlipV,
    Orientation::Transpose,
    Orientation::Rotate90,
    Orientation::Transverse,
    Orientation::Rotate270,
];

/// First one turn and then the other.
fn turned_after(first: Orientation, then: Orientation) -> Orientation {
    // Each turn puts this point somewhere else.
    let point = [0.25, 0.375];
    let place = first.to_stored(then.to_stored(point));
    let mut turns = TURNS.into_iter();
    turns
        .find(|turn| turn.to_stored(point) == place)
        .unwrap_or_default()
}

fn turn_filter(turn: Orientation) -> &'static str {
    match turn {
        Orientation::Normal => "@turn:lavfi=[null]",
        Orientation::FlipH => "@turn:lavfi=[hflip]",
        Orientation::Rotate180 => "@turn:lavfi=[hflip,vflip]",
        Orientation::FlipV => "@turn:lavfi=[vflip]",
        Orientation::Transpose => "@turn:lavfi=[transpose=0]",
        Orientation::Rotate90 => "@turn:lavfi=[transpose=1]",
        Orientation::Transverse => "@turn:lavfi=[transpose=3]",
        Orientation::Rotate270 => "@turn:lavfi=[transpose=2]",
    }
}

/// A part of the stored picture in the upright one.
fn upright(kept: Kept, turn: Orientation) -> Rect {
    let back = match turn {
        Orientation::Rotate90 => Orientation::Rotate270,
        Orientation::Rotate270 => Orientation::Rotate90,
        other => other,
    };
    let [ax, ay] = back.to_stored([kept.x, kept.y]);
    let [bx, by] = back.to_stored([kept.x + kept.width, kept.y + kept.height]);
    Rect::new(ax.min(bx), ay.min(by), (ax - bx).abs(), (ay - by).abs())
}

/// Where the whole picture lies, and the part of the window that shows it. In physical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Placed {
    pub whole: Rect,
    pub shown: Rect,
}

impl Placed {
    pub fn new(shown: Rect, source: Rect) -> Self {
        // Whole pixels, or each row of the frame would be a mixture of two.
        let width = (shown.width / source.width).round();
        let height = (shown.height / source.height).round();
        let x = (shown.x - source.x * width).round();
        let y = (shown.y - source.y * height).round();
        Self {
            whole: Rect::new(x, y, width, height),
            shown,
        }
    }

    /// On the way from another place.
    pub fn from(self, old: Self, covered: f32) -> Self {
        let mix = |a: f32, b: f32| a + (b - a) * covered;
        let rect = |a: Rect, b: Rect| {
            Rect::new(
                mix(a.x, b.x),
                mix(a.y, b.y),
                mix(a.width, b.width),
                mix(a.height, b.height),
            )
        };
        Self {
            whole: rect(old.whole, self.whole),
            shown: rect(old.shown, self.shown),
        }
    }

    pub fn size(self) -> Size {
        Size::new(self.whole.width as u32, self.whole.height as u32)
    }

    /// The part of the picture to draw, from 0 to 1.
    pub fn source(self) -> Rect {
        let Self { whole, shown } = self;
        Rect::new(
            (shown.x - whole.x) / whole.width,
            (shown.y - whole.y) / whole.height,
            shown.width / whole.width,
            shown.height / whole.height,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turns_add_up() {
        use Orientation::{FlipH, FlipV, Normal, Rotate90, Rotate180, Rotate270, Transpose};
        assert_eq!(turned_after(Rotate90, Rotate90), Rotate180);
        assert_eq!(turned_after(Rotate90, Rotate270), Normal);
        assert_eq!(turned_after(Rotate180, FlipH), FlipV);
        assert_eq!(turned_after(FlipH, Rotate270), Transpose);
        for turn in TURNS {
            assert_eq!(turned_after(turn, Normal), turn);
            assert_eq!(turned_after(Normal, turn), turn);
        }
    }

    #[test]
    fn a_cut_film_keeps_its_shape() {
        let kept = Kept {
            x: 0.0,
            y: 140.0 / 1080.0,
            width: 1.0,
            height: 800.0 / 1080.0,
        };
        let source = upright(kept, Orientation::Normal);
        let box_ = Rect::new(0.0, 66.0, 1200.0, 500.0);
        let placed = Placed::new(box_, source);
        assert_eq!(placed.whole, Rect::new(0.0, -22.0, 1200.0, 675.0));
        let drawn = placed.source();
        assert!((drawn.y * 675.0 - 88.0).abs() < 1e-3);
        assert!((drawn.height * 675.0 - 500.0).abs() < 1e-3);
        let whole = Placed::new(Rect::new(0.0, 0.0, 1200.0, 675.0), Rect::UNIT);
        assert_eq!(whole.source(), Rect::UNIT);
        assert_eq!(placed.from(whole, 0.0), whole);
        // A film from an upright phone has its bars at the left and at the right.
        let turned = upright(kept, Orientation::Rotate90);
        assert_eq!((turned.y, turned.height), (0.0, 1.0));
        assert!((turned.width - kept.height).abs() < 1e-6);
    }
}
