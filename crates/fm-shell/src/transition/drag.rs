//! A picture that the pointer pulls out of its place. Off unless the setting `drag_to_close` is on.

use std::time::{Duration, Instant};

use fm_core::{ItemId, MediaKind};
use fm_engine::Engine;
use fm_motion::tokens;
use winit::event::MouseButton;

use super::{Flights, Phase, Want};
use crate::commands::Command;
use crate::media::{PointerEvent, PointerKind};
use crate::redraw::Dirty;
use crate::state::{Mode, Origin, WindowState};

/// Seconds that a thrown picture glides on, from the usual rate of 0.998 per millisecond.
const GLIDE: f32 = 0.499;
/// It closes when it would end this far down, as a part of the window.
const FAR: f32 = 0.15;
/// How much of its size it loses on the way to the lower edge.
const LOSS: f32 = 0.5;
/// Pulled the wrong way it follows less and less.
const RUBBER: f32 = 0.55;
/// A pointer that stood still for this long before the release throws nothing.
const STILL: Duration = Duration::from_millis(60);

#[derive(Debug)]
pub(super) struct Drag {
    from: [f32; 2],
    at: [f32; 2],
    /// Physical pixels per second.
    velocity: [f32; 2],
    moved: Instant,
    /// Place and progress when it was taken, known from the first frame on.
    start: Option<([f32; 4], f32)>,
}

pub(super) struct Way {
    pub rect: [f32; 4],
    pub progress: f32,
}

impl Drag {
    pub fn place(&mut self, rect: [f32; 4], progress: f32, height: f32) -> Way {
        let ([x, y, wide, high], progress) = *self.start.get_or_insert((rect, progress));
        let [dx, dy] = [0, 1].map(|axis| self.at[axis] - self.from[axis]);
        let height = height.max(1.0);
        let down = (dy / height).clamp(0.0, 1.0);
        let dy = if dy < 0.0 {
            -(1.0 - 1.0 / (-dy * RUBBER / height + 1.0)) * height
        } else {
            dy
        };
        let scale = 1.0 - down * LOSS;
        // The point under the pointer stays there.
        let pull = |start: f32, grip: f32, way: f32| grip + way - (grip - start) * scale;
        Way {
            rect: [
                pull(x, self.from[0], dx),
                pull(y, self.from[1], dy),
                wide * scale,
                high * scale,
            ],
            progress: progress * (1.0 - down),
        }
    }
}

impl<F: Clone> Flights<F> {
    /// The pointer takes the picture, in flight or at rest in the viewer.
    pub fn grab(&mut self, item: ItemId, at: [f32; 2], now: Instant) {
        match self.flight.as_mut().filter(|flight| flight.item == item) {
            Some(flight) => flight.turn(Phase::Dragging, tokens::RELEASE),
            None => {
                self.end();
                self.want = Some(Want::Grab { item });
            }
        }
        self.drag = Some(Drag {
            from: at,
            at,
            velocity: [0.0; 2],
            moved: now,
            start: None,
        });
    }

    /// Returns false when nothing is held.
    pub fn drag(&mut self, at: [f32; 2], now: Instant) -> bool {
        let Some(drag) = &mut self.drag else {
            return false;
        };
        let time = now.saturating_duration_since(drag.moved).as_secs_f32();
        if time > 0.0 {
            for axis in 0..2 {
                let speed = (at[axis] - drag.at[axis]) / time;
                // One event alone is too rough.
                drag.velocity[axis] = drag.velocity[axis] * 0.4 + speed * 0.6;
            }
            drag.moved = now;
        }
        drag.at = at;
        true
    }

    /// Lets go. Returns true when the picture was thrown far enough to close. Otherwise it goes
    /// back to its place.
    pub fn release(&mut self, now: Instant, height: f32) -> bool {
        let Some(drag) = self.drag.take() else {
            return false;
        };
        self.want = None;
        let is_still = now.saturating_duration_since(drag.moved) > STILL;
        let velocity = if is_still { [0.0; 2] } else { drag.velocity };
        if let Some(flight) = &mut self.flight {
            flight.turn(Phase::Settling, tokens::RELEASE);
            flight.rect.set_velocity(velocity);
        }
        let down = drag.at[1] - drag.from[1];
        down + velocity[1] * GLIDE > height * FAR
    }
}

/// A drag turns a model and has its own meaning over a film.
fn can_pull(kind: MediaKind) -> bool {
    !matches!(
        kind,
        MediaKind::Model | MediaKind::Splat | MediaKind::Video | MediaKind::Audio
    )
}

/// Gives the gestures over the viewer to the flight first. Returns true when it took this one.
pub(crate) fn pointer(
    window: &mut WindowState,
    engine: &Engine,
    event: &PointerEvent,
    height: f32,
    commands: &mut Vec<Command>,
) -> bool {
    let left = MouseButton::Left;
    match event.kind {
        PointerKind::DragStart(button) if button == left => {
            let from_grid = window.mode
                == Mode::Viewer {
                    from: Origin::Browser,
                };
            let viewer = &window.viewer;
            let is_free = viewer.stage.borrow().camera.overflows() == [false; 2];
            let item = window.focus.filter(|_| {
                viewer.options.drag_to_close
                    && from_grid
                    && is_free
                    && viewer.has_picture()
                    && viewer
                        .view
                        .as_ref()
                        .is_some_and(|view| can_pull(view.kind()))
            });
            let Some(item) = item else {
                return false;
            };
            // Without its folder there is no grid to go back to.
            if crate::browser::current(window, engine).is_none() {
                return false;
            }
            window.flights.grab(item, event.position, event.time);
        }
        PointerKind::Drag { button, .. } if button == left => {
            if !window.flights.drag(event.position, event.time) {
                return false;
            }
        }
        PointerKind::DragEnd(button) if button == left => {
            if window.flights.drag.is_none() {
                return false;
            }
            if window.flights.release(event.time, height) {
                commands.push(Command::new("view.browser"));
            }
        }
        _ => return false,
    }
    window.dirty |= Dirty::FLIGHT | Dirty::MEDIA;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pictures_are_pulled_out() {
        assert!(can_pull(MediaKind::Image));
        assert!(!can_pull(MediaKind::Model) && !can_pull(MediaKind::Video));
    }
}
