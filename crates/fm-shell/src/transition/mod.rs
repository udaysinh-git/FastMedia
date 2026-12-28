//! The flight of a picture between its cell in the grid and its place in the viewer.
//!
//! [`Flights`] holds at most one flight. Commands only say what they want, with
//! [`Flights::open`] and [`Flights::close`], and change the mode at once. The next frame starts
//! the flight, moves it and reads both ends again, so a cell that scrolls or a window that changes
//! its size moves the target. It knows neither the engine nor the grid: [`sync`] and [`compose`]
//! ask `browser::morph` and `viewer::morph` for the places and the pictures.

mod drag;
mod frame;
#[cfg(test)]
mod tests;

use fm_core::{ItemId, Orientation};
use fm_gpu::Rect;
use fm_motion::{Animated, AnimatedRect, Curve, Eased, MotionMode, Rest, Step, tokens};
use fm_scene::{MediaQuad, RoundedClip, SurfaceFrame};

use drag::Drag;
pub(crate) use drag::pointer;
pub(crate) use frame::{SyncCx, compose, sync};

/// A closing picture turns into the thumbnail when this much of the way is left. The full picture
/// in the size of a cell looks a little different from it.
const THUMB_FROM: f32 = 0.4;
/// A picture without a place to go back to shrinks to this.
const SHRINK: f32 = 0.94;

/// A picture that can fly.
#[derive(Clone, Debug)]
pub(crate) struct Piece<F = SurfaceFrame> {
    /// Another one means other pixels, which are blended in. A film keeps its number.
    pub id: u64,
    pub frame: F,
    /// Turns the stored picture upright.
    pub orient: Orientation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Phase {
    Opening,
    /// The pointer holds it.
    Dragging,
    /// Back to its place in the viewer after a drag that was too short.
    Settling,
    Closing,
}

/// The thumbnail in the grid at the end of a way back.
#[derive(Clone, Debug)]
pub(crate) enum Thumb<F = SurfaceFrame> {
    Ready(Piece<F>),
    /// The picture stays in the cell until it is there.
    Pending,
    /// The grid shows an icon.
    Missing,
}

/// Both places of the item in this frame, in physical pixels of the window.
#[derive(Clone, Debug)]
pub(crate) struct Ends<F = SurfaceFrame> {
    pub viewer: Option<Rect>,
    /// `None` when the cell is gone or out of view.
    pub cell: Option<Rect>,
    pub thumb: Thumb<F>,
    /// Of the window, for the length of a drag.
    pub height: f32,
}

/// What a command has asked for since the last frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Want {
    Open { item: ItemId, from: Rect },
    Close { item: ItemId },
    Grab { item: ItemId },
}

#[derive(Debug)]
struct Flight<F> {
    item: ItemId,
    phase: Phase,
    rect: AnimatedRect,
    /// 0 in the cell, 1 in the viewer. The scrim follows it.
    progress: Animated,
    /// Of picture and scrim. Stands in for the movement when there is none.
    fade: Eased,
    /// It fades where it is, because no cell waits for it.
    leaving: bool,
    piece: Piece<F>,
    /// Blended in over `piece`, or out again.
    next: Option<(Piece<F>, Eased)>,
    /// Nothing moves any more.
    rests: bool,
    log: Log,
}

/// For the log of a flight at its end.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Log {
    pub frames: u32,
    /// Seconds of animation time.
    pub time: f32,
    pub longest: f32,
}

#[derive(Debug)]
pub(crate) struct Flights<F = SurfaceFrame> {
    flight: Option<Flight<F>>,
    want: Option<Want>,
    drag: Option<Drag>,
    mode: MotionMode,
    /// The browser behind an opening flight has to be laid out once without the cell.
    back: bool,
    /// What the viewer has shown at rest in the last frame, where a way back begins.
    seen: Option<(ItemId, Rect, Piece<F>)>,
}

/// What the compositor draws of a flight.
#[derive(Clone)]
pub(crate) struct Flying {
    pub quad: MediaQuad,
    pub scrim: f32,
}

impl<F> Default for Flights<F> {
    fn default() -> Self {
        Self {
            flight: None,
            want: None,
            drag: None,
            mode: MotionMode::On,
            back: false,
            seen: None,
        }
    }
}

impl<F: Clone> Flights<F> {
    /// The viewer opens an item. Without a place in the grid it is a cut.
    pub fn open(&mut self, item: ItemId, from: Option<Rect>) {
        self.want = None;
        self.drag = None;
        match self.flight.as_mut().filter(|flight| flight.item == item) {
            Some(flight) => flight.turn(Phase::Opening, tokens::OPEN),
            None => {
                self.end();
                self.want = from.map(|from| Want::Open { item, from });
            }
        }
    }

    /// The grid comes back, where the item has its cell.
    pub fn close(&mut self, item: ItemId) {
        self.drag = None;
        // No frame has shown the start yet, so nothing has to go back.
        if matches!(self.want.take(), Some(Want::Open { .. })) {
            return;
        }
        match self.flight.as_mut().filter(|flight| flight.item == item) {
            Some(flight) if flight.phase == Phase::Closing => {}
            Some(flight) => {
                let thrown = flight.phase == Phase::Settling;
                let spring = if thrown {
                    tokens::RELEASE
                } else {
                    tokens::CLOSE
                };
                flight.turn(Phase::Closing, spring);
            }
            None => {
                self.end();
                self.want = Some(Want::Close { item });
            }
        }
    }

    /// Lands at once. For next and previous, a moved window and a lost device. Returns whether
    /// there was a flight.
    pub fn finish(&mut self) -> bool {
        self.want = None;
        self.drag = None;
        self.end()
    }

    /// Its textures are gone as well.
    pub fn device_lost(&mut self) {
        self.finish();
        self.seen = None;
    }

    fn end(&mut self) -> bool {
        let Some(flight) = self.flight.take() else {
            return false;
        };
        let Log {
            frames,
            time,
            longest,
        } = flight.log;
        tracing::debug!(phase = ?flight.phase, frames, time, longest, "a flight has ended");
        true
    }

    fn take_want(&mut self) -> Option<Want> {
        self.want.take()
    }

    /// Begins at rest in `rect`. The first [`Flights::step`] sets the target.
    fn start(&mut self, item: ItemId, phase: Phase, rect: Rect, piece: Piece<F>, mode: MotionMode) {
        self.end();
        self.mode = mode;
        self.back = phase != Phase::Closing;
        let spring = match phase {
            Phase::Closing => tokens::CLOSE,
            _ => tokens::OPEN,
        };
        let is_open = phase == Phase::Opening;
        let appears = is_open && mode != MotionMode::On;
        self.flight = Some(Flight {
            item,
            phase,
            rect: AnimatedRect::new(sides(rect), spring),
            progress: Animated::new(if is_open { 0.0 } else { 1.0 }, spring),
            fade: if appears {
                fade(0.0, 1.0, mode)
            } else {
                fade(1.0, 1.0, MotionMode::Off)
            },
            leaving: false,
            piece,
            next: None,
            rests: false,
            log: Log::default(),
        });
    }

    /// Moves on by one frame. Returns true while the next refresh needs a frame.
    pub fn step(&mut self, step: Step, ends: &Ends<F>) -> bool {
        self.mode = step.mode;
        let Some(flight) = &mut self.flight else {
            return false;
        };
        flight.log.frames += 1;
        flight.log.time += step.dt;
        flight.log.longest = flight.log.longest.max(step.dt);
        if let Some(drag) = self
            .drag
            .as_mut()
            .filter(|_| flight.phase == Phase::Dragging)
        {
            let way = drag.place(flight.rect.value, flight.progress.value, ends.height);
            flight.rect.snap(way.rect);
            // Without a grid behind it there is nothing to see through the scrim.
            flight.progress.snap(if ends.cell.is_some() {
                way.progress
            } else {
                1.0
            });
        } else {
            flight.aim(step.mode, ends);
        }
        let mut moving = flight.rect.step(step.movement(), Rest::PX);
        moving |= flight.progress.step(step.movement(), Rest::UNIT);
        moving |= flight.fade.step(step.fade());
        moving |= flight.blend(step);
        flight.rests = !moving;
        if flight.phase == Phase::Closing && flight.is_home(&ends.thumb) {
            self.end();
            return false;
        }
        moving
    }

    /// Shows these pixels from now on. Others are blended in. Returns true when that needs more
    /// frames.
    fn offer(&mut self, piece: Piece<F>) -> bool {
        let mode = self.mode;
        self.flight
            .as_mut()
            .is_some_and(|flight| flight.offer(piece, mode))
    }

    /// The viewer can draw the picture `shown` itself. Ends a flight that rests in its place with
    /// the same one, so nobody sees the change.
    fn land(&mut self, shown: u64) -> bool {
        let landed = self.flight.as_ref().is_some_and(|flight| {
            matches!(flight.phase, Phase::Opening | Phase::Settling)
                && flight.rests
                && flight.next.is_none()
                && flight.piece.id == shown
        });
        landed && self.end()
    }

    pub fn is_active(&self) -> bool {
        self.flight.is_some() || self.want.is_some()
    }

    /// Whether a flight has passed this place, from 0 in the grid to 1 in the viewer.
    #[cfg(feature = "automation")]
    pub fn has_come(&self, part: f32) -> bool {
        self.flight.as_ref().is_some_and(|flight| {
            let at = flight.progress.value;
            match flight.phase {
                Phase::Closing => at <= part,
                _ => at >= part,
            }
        })
    }

    /// The item whose cell stays empty.
    fn hidden(&self) -> Option<ItemId> {
        let flight = self.flight.as_ref();
        flight
            .filter(|flight| !(flight.phase == Phase::Closing && flight.leaving))
            .map(|flight| flight.item)
    }

    /// True once after the start of a flight that has the browser behind the viewer.
    pub fn take_back(&mut self) -> bool {
        std::mem::take(&mut self.back) && self.flight.is_some()
    }
}

impl Flights {
    /// `viewer` and `grid` are the areas that cut the picture off at the two ends.
    pub fn flying(&self, viewer: Rect, grid: Rect) -> Option<Flying> {
        let flight = self.flight.as_ref()?;
        let [x, y, width, height] = flight.rect.rect();
        let progress = flight.progress.value.clamp(0.0, 1.0);
        let fade = flight.fade.value();
        let next = flight.next.as_ref();
        // Under reduced motion the picture is in the viewer while the progress is elsewhere.
        let open = if flight.leaving { 1.0 } else { progress };
        // A square cell shows the middle of the picture.
        let src = if crate::browser::cell::is_square() {
            let [across, down] = flight.piece.frame.size;
            middle([across, down], flight.piece.orient, [width, height])
        } else {
            Rect::UNIT
        };
        let quad = MediaQuad {
            src,
            orient: flight.piece.orient,
            next: next.map(|(piece, blend)| (piece.frame.clone(), blend.value())),
            next_orient: next.map_or(Orientation::Normal, |(piece, _)| piece.orient),
            opacity: fade,
            clip: RoundedClip {
                rect: between(grid, viewer, open),
                radius: 0.0,
            },
            ..MediaQuad::new(flight.piece.frame.clone(), Rect::new(x, y, width, height))
        };
        Some(Flying {
            quad,
            scrim: progress * fade,
        })
    }
}

impl<F: Clone> Flight<F> {
    /// Another way from here on. Place, speed and blend carry on.
    fn turn(&mut self, phase: Phase, spring: fm_motion::Spring) {
        self.phase = phase;
        self.rect.spring = spring;
        self.progress.spring = spring;
        self.rests = false;
        if phase == Phase::Opening && self.fade.to < 1.0 {
            self.fade.retarget(1.0, tokens::BLEND);
        }
        if phase == Phase::Opening {
            self.leaving = false;
        }
    }

    fn aim(&mut self, mode: MotionMode, ends: &Ends<F>) {
        if self.phase != Phase::Closing {
            if let Some(place) = ends.viewer {
                self.rect.set_target(sides(place));
            }
            self.progress.set_target(1.0);
            return;
        }
        if self.leaving {
            return;
        }
        if let Some(cell) = ends.cell.filter(|_| mode == MotionMode::On) {
            let cell = sides(cell);
            if self.rests {
                // It waits in its cell for the thumbnail and scrolls with it.
                self.rect.snap(cell);
            } else {
                self.rect.set_target(cell);
            }
            self.progress.set_target(0.0);
            if self.progress.value <= THUMB_FROM
                && let Thumb::Ready(piece) = &ends.thumb
            {
                self.offer(piece.clone(), mode);
            }
            return;
        }
        self.leaving = true;
        self.fade
            .retarget(0.0, mode.fade_length(tokens::CLOSE_FADE));
        if mode == MotionMode::On {
            let [x, y, width, height] = self.rect.value;
            let edge = (1.0 - SHRINK) / 2.0;
            self.rect.set_target([
                x + width * edge,
                y + height * edge,
                width * SHRINK,
                height * SHRINK,
            ]);
        }
    }

    /// Returns true while a blend is under way.
    fn offer(&mut self, piece: Piece<F>, mode: MotionMode) -> bool {
        let length = mode.fade_length(tokens::BLEND);
        match &mut self.next {
            Some((next, blend)) if next.id == piece.id => {
                *next = piece;
                if blend.to < 1.0 {
                    blend.retarget(1.0, length);
                }
            }
            // Back to the one before, for a flight that has turned round.
            Some((_, blend)) if self.piece.id == piece.id => {
                self.piece = piece;
                if blend.to > 0.0 {
                    blend.retarget(0.0, length);
                }
            }
            // One after the other.
            Some(_) => {}
            None if self.piece.id == piece.id => self.piece = piece,
            None => self.next = Some((piece, fade(0.0, 1.0, mode))),
        }
        self.next.is_some()
    }

    fn blend(&mut self, step: Step) -> bool {
        let Some((_, blend)) = &mut self.next else {
            return false;
        };
        if blend.step(step.fade()) {
            return true;
        }
        let is_shown = blend.to >= 1.0;
        if let Some((piece, _)) = self.next.take()
            && is_shown
        {
            self.piece = piece;
        }
        false
    }

    /// The grid can draw the cell from this frame on.
    fn is_home(&self, thumb: &Thumb<F>) -> bool {
        let is_same = match thumb {
            Thumb::Ready(thumb) => thumb.id == self.piece.id,
            Thumb::Pending => false,
            Thumb::Missing => true,
        };
        self.rests && self.next.is_none() && (self.leaving || is_same)
    }
}

fn fade(from: f32, to: f32, mode: MotionMode) -> Eased {
    Eased::new(from, to, mode.fade_length(tokens::BLEND), Curve::Linear)
}

fn sides(rect: Rect) -> [f32; 4] {
    [rect.x, rect.y, rect.width, rect.height]
}

/// The largest part of an upright picture that has the shape of `area`. A plate of one pixel is
/// stretched.
fn middle(size: [u32; 2], orient: Orientation, area: [f32; 2]) -> Rect {
    if size == [1, 1] {
        return Rect::UNIT;
    }
    let size = orient.apply(fm_core::Size::new(size[0], size[1]));
    let across = area[0] / size.width.max(1) as f32;
    let down = area[1] / size.height.max(1) as f32;
    let most = across.max(down).max(f32::EPSILON);
    let (width, height) = (across / most, down / most);
    Rect::new((1.0 - width) / 2.0, (1.0 - height) / 2.0, width, height)
}

fn between(from: Rect, to: Rect, part: f32) -> Rect {
    let (from, to) = (sides(from), sides(to));
    let [x, y, width, height] =
        std::array::from_fn(|side| from[side] + (to[side] - from[side]) * part);
    Rect::new(x, y, width, height)
}
