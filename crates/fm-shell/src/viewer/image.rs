//! One picture with zoom and pan.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use fm_canvas::{FitMode, ImageCanvas};
use fm_core::{MediaKind, tune};
use fm_gpu::wgpu;
use fm_scene::{DrawCx, FrameCx, MediaSurface, Next, SurfaceFrame};
use fm_ui::ControllerModel;
use winit::event::MouseButton;

use super::{Side, Stage, anim_bar};
use crate::commands::{Command, Contexts};
use crate::media::{Handled, MediaView, PointerEvent, PointerKind, ViewCx};
use crate::redraw::Dirty;

/// Logical pixels that a wheel notch scrolls a picture which is fitted to the width.
const SCROLL: f32 = 120.0;
/// Two fingers have to go this far to the side for another item, in logical pixels.
pub(super) const SWIPE: f32 = 60.0;
/// The system does not say when the fingers leave a trackpad, so a pause ends a swipe there.
const SWIPE_PAUSE: Duration = Duration::from_millis(150);

/// Shows pictures, and the empty canvas behind the message for a file that has none. The commands
/// change the camera without it, so it only turns gestures into movements.
pub(super) struct ImageView {
    canvas: ImageCanvas,
    stage: Rc<RefCell<Stage>>,
    swipe: Swipe,
}

#[derive(Debug, Default)]
pub(super) struct Swipe {
    way: f32,
    last: Option<Instant>,
    /// It has moved on already. The rest of the fingers' way does nothing.
    done: bool,
}

impl Swipe {
    /// The fingers are up, so the next movement is another swipe.
    pub fn end(&mut self) {
        *self = Self::default();
    }

    /// Returns the side of the next item when the fingers have gone far enough.
    pub fn go(&mut self, delta: f32, far: f32, now: Instant) -> Option<Side> {
        if !tune::SWIPE.is_on() {
            return None;
        }
        if self.last.is_none_or(|last| now - last > SWIPE_PAUSE) {
            *self = Self::default();
        }
        self.last = Some(now);
        self.way += delta;
        if self.done || self.way.abs() < far {
            return None;
        }
        self.done = true;
        // The contents follow the fingers.
        Some(if self.way < 0.0 {
            Side::Right
        } else {
            Side::Left
        })
    }
}

impl ImageView {
    pub fn new(canvas: ImageCanvas, stage: Rc<RefCell<Stage>>) -> Self {
        Self {
            canvas,
            stage,
            swipe: Swipe::default(),
        }
    }
}

impl MediaView for ImageView {
    fn kind(&self) -> MediaKind {
        MediaKind::Image
    }

    fn surface(&mut self) -> &mut dyn MediaSurface {
        self
    }

    fn contexts(&self) -> Contexts {
        Contexts::IMAGE
    }

    fn command(&mut self, _: &Command, _: &mut ViewCx<'_>) -> Handled {
        Handled::No
    }

    fn pointer(&mut self, event: &PointerEvent, cx: &mut ViewCx<'_>) -> Handled {
        let mut stage = self.stage.borrow_mut();
        if stage.picture.is_none() {
            return Handled::No;
        }
        let camera = &mut stage.camera;
        let overflows = camera.overflows();
        match event.kind {
            PointerKind::HoldStart if camera.hold(event.position) => *cx.dirty |= Dirty::CHROME,
            PointerKind::HoldMove if camera.is_holding() => camera.hold_move(event.position),
            PointerKind::HoldEnd if camera.release() => *cx.dirty |= Dirty::CHROME,
            PointerKind::DragStart(MouseButton::Left) if overflows != [false; 2] => {}
            PointerKind::Drag {
                button: MouseButton::Left,
                delta,
            } if overflows != [false; 2] => camera.drag(delta),
            PointerKind::DragEnd(MouseButton::Left) => return Handled::Yes,
            PointerKind::Click(MouseButton::Left) if tune::CLICK.choice() == 1 => {
                cx.commands.push(Command::new("view.toggle_actual"));
                return Handled::Yes;
            }
            // It was two clicks already.
            PointerKind::DoubleClick(MouseButton::Left) if tune::CLICK.choice() == 1 => {
                return Handled::Yes;
            }
            PointerKind::Pinch { factor } => {
                camera.pinch(factor.into(), event.position);
                *cx.dirty |= Dirty::CHROME;
            }
            // A page that is as wide as the window is read from top to bottom.
            PointerKind::Wheel { x: 0, y }
                if event.modifiers.is_empty() && camera.fit() == FitMode::Width && overflows[1] =>
            {
                let side = if y > 0 { Side::Up } else { Side::Down };
                if !camera.pan(side, SCROLL * cx.scale * y.unsigned_abs() as f32, true) {
                    return Handled::No;
                }
                *cx.dirty |= Dirty::FLIGHT;
            }
            PointerKind::Scroll { delta } if overflows != [false; 2] => camera.drag(delta),
            PointerKind::Scroll { delta: [x, _] } => {
                match self.swipe.go(x, SWIPE * cx.scale, event.time) {
                    Some(Side::Right) => cx.commands.push(Command::new("nav.next")),
                    Some(_) => cx.commands.push(Command::new("nav.previous")),
                    None => {}
                }
                return Handled::Yes;
            }
            PointerKind::FingersUp => {
                self.swipe.end();
                return Handled::Yes;
            }
            _ => return Handled::No,
        }
        *cx.dirty |= Dirty::MEDIA;
        Handled::Yes
    }

    fn controller(&self) -> ControllerModel {
        let stage = self.stage.borrow();
        if stage.picture.is_none() {
            // The place of a message.
            return ControllerModel::default();
        }
        ControllerModel {
            timeline: None,
            controls: anim_bar::controls(&stage),
        }
    }
}

impl MediaSurface for ImageView {
    fn prepare(&mut self, cx: &mut FrameCx<'_>) -> Next {
        let mut stage = self.stage.borrow_mut();
        self.canvas.set_picture(stage.picture);
        self.canvas.view = stage.camera.view();
        self.canvas.options = stage.options;
        let Some(frames) = &mut stage.frames else {
            return self.canvas.prepare(cx);
        };
        let next = frames.prepare(cx);
        let textures = frames.over(cx.textures);
        let mut cx = FrameCx {
            gpu: cx.gpu,
            encoder: &mut *cx.encoder,
            textures: &textures,
            ..*cx
        };
        match self.canvas.prepare(&mut cx) {
            Next::Idle => next,
            sooner => sooner,
        }
    }

    fn frame(&self) -> Option<SurfaceFrame> {
        self.canvas.frame()
    }

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>, cx: &DrawCx<'_>) {
        self.canvas.draw(pass, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_swipe_moves_one_item() {
        let mut swipe = Swipe::default();
        let start = Instant::now();
        let mut go = |ms, delta| swipe.go(delta, 60.0, start + Duration::from_millis(ms));
        assert_eq!(go(0, -30.0), None);
        assert_eq!(go(10, -40.0), Some(Side::Right));
        assert_eq!(go(20, -400.0), None, "the same swipe");
        assert_eq!(go(400, 70.0), Some(Side::Left));
        assert_eq!(go(410, 70.0), None);
        swipe.end();
        let soon = start + Duration::from_millis(420);
        assert_eq!(swipe.go(70.0, 60.0, soon), Some(Side::Left), "another one");
    }
}
