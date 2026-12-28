//! The border between the viewer and one kind of media.

use std::time::Instant;

use fm_core::MediaKind;
use fm_engine::Engine;
use fm_gpu::Rect;
use fm_scene::{MediaQuad, MediaSurface};
use fm_ui::ControllerModel;
use winit::event::MouseButton;
use winit::keyboard::ModifiersState;

use crate::commands::{Command, Contexts};
use crate::redraw::Dirty;

/// Shows one item: `ImageView`, later video, audio, models and panoramas, and `MessageView` for
/// errors and unknown files.
///
/// Lives on the interface thread and owns its surface. When the next item is of another kind, the
/// viewer makes the new view first and drops the old one after the new one has drawn.
pub trait MediaView {
    fn kind(&self) -> MediaKind;
    /// For the compositor. The same object for the life of the view.
    fn surface(&mut self) -> &mut dyn MediaSurface;
    /// What the compositor draws in place of the surface, for media that are one plain picture at
    /// rest too. Asked after `MediaSurface::prepare`.
    fn quad(&self) -> Option<MediaQuad> {
        None
    }
    /// Adds to `Contexts::VIEWER | Contexts::EVERYWHERE`, can change with the state of the view.
    fn contexts(&self) -> Contexts;
    /// Gets the commands of its contexts that the registry leaves to it, such as `view.zoom_in`.
    fn command(&mut self, command: &Command, cx: &mut ViewCx<'_>) -> Handled;
    /// Gets the pointer over the canvas, after menus, dialogs and panels had their chance.
    fn pointer(&mut self, event: &PointerEvent, cx: &mut ViewCx<'_>) -> Handled;
    /// Built anew for each pass of egui, so it has to be cheap.
    fn controller(&self) -> ControllerModel;
}

/// What a view may use while it handles input.
pub struct ViewCx<'a> {
    pub engine: &'a Engine,
    /// Area of the view in physical pixels of the window.
    pub viewport: Rect,
    pub scale: f32,
    /// Time of the event.
    pub now: Instant,
    /// The view adds what has to be drawn again.
    pub dirty: &'a mut Dirty,
    /// Commands for others, run after this call. A wheel notch over a fitted picture becomes
    /// `nav.next` this way.
    pub commands: &'a mut Vec<Command>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Handled {
    Yes,
    /// The event goes on to the bindings.
    No,
}

/// A gesture over the canvas, made of raw events by `crate::input`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerEvent {
    pub kind: PointerKind,
    /// Physical pixels of the window.
    pub position: [f32; 2],
    pub modifiers: ModifiersState,
    /// Of the event, not of its handling. Tests make it up.
    pub time: Instant,
}

/// Limits of UI spec section 9: a drag starts after 4 logical pixels, a hold after 180 ms.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PointerKind {
    Move,
    Leave,
    Click(MouseButton),
    /// Follows the second click. The first one was already sent.
    DoubleClick(MouseButton),
    HoldStart,
    HoldMove,
    HoldEnd,
    DragStart(MouseButton),
    /// Movement since the last event in physical pixels.
    Drag {
        button: MouseButton,
        delta: [f32; 2],
    },
    /// Also sent when the window loses the pointer.
    DragEnd(MouseButton),
    /// Whole notches of a wheel, positive away from the user and to the right.
    Wheel {
        x: i32,
        y: i32,
    },
    /// Fingers on a trackpad, in physical pixels.
    Scroll {
        delta: [f32; 2],
    },
    /// The last finger has left the screen after a `Scroll` or `Pinch`. A trackpad does not say it:
    /// winit cannot tell the fingers from the glide that macOS adds after them.
    FingersUp,
    /// Factor since the last event.
    Pinch {
        factor: f32,
    },
}
