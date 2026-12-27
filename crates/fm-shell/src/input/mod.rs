//! From winit events to commands. M1.9 fills this folder.

pub mod gesture;

use std::time::Instant;

use winit::event::WindowEvent;

use crate::commands::{Command, Contexts};
use crate::media::PointerEvent;
use crate::screen::Regions;

/// Decides who gets an event, 03 section 6. One per window.
///
/// The loop calls it for every event of the window except redraw, resize and close, on the
/// interface thread. The title strip has had its turn before that.
#[derive(Debug, Default)]
pub struct Router {}

/// What the router has to know about the window.
pub struct RouteCx<'a> {
    /// From `MediaView::contexts`, the mode and the open tool.
    pub contexts: Contexts,
    /// Of the last pass of egui.
    pub regions: &'a Regions,
    /// A menu, dialog or text field is active, or the pointer is over a panel.
    pub egui_wants_keys: bool,
    pub egui_wants_pointer: bool,
    /// Physical pixels per logical pixel.
    pub scale: f32,
    pub now: Instant,
}

/// Who gets the event. The loop serves the fields from top to bottom.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Routed {
    pub to_egui: bool,
    /// For `MediaView::pointer`. When the view answers `Handled::No`, the loop asks
    /// [`Router::unhandled`] for a binding.
    pub pointer: Vec<PointerEvent>,
    pub commands: Vec<Command>,
}

impl Router {
    pub fn route(&mut self, _event: &WindowEvent, _cx: &RouteCx<'_>) -> Routed {
        Routed {
            to_egui: true,
            ..Routed::default()
        }
    }

    /// The command bound to a gesture that no view took.
    pub fn unhandled(&self, _event: &PointerEvent, _contexts: Contexts) -> Option<Command> {
        None
    }

    /// When the router has to be asked again without an event, for example to start a hold.
    pub fn deadline(&self) -> Option<Instant> {
        None
    }

    /// Call it when the deadline has passed.
    pub fn tick(&mut self, _cx: &RouteCx<'_>) -> Routed {
        Routed::default()
    }
}
