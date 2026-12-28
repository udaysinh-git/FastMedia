//! Joins the parts of the viewer that are built side by side, so that none of them has to change
//! `viewer/mod.rs`. Each has its state, its drawing and what it does once per frame.

use egui::Ui;

use super::{SyncCx, Wake};
use super::{
    compare, context, document_outline, document_text, episodes, go_to, inspect, lyrics,
    model_parts, remember, slideshow, stats, tools,
};
use crate::commands::Contexts;
use crate::screen::{ScreenCx, ScreenOut};
use crate::state::{Mode, WindowState};

// Most are empty until their batch comes.
#[allow(dead_code)]
#[derive(Default)]
pub(crate) struct Parts {
    pub go_to: go_to::State,
    pub context: context::State,
    pub slideshow: slideshow::State,
    pub compare: compare::State,
    pub inspect: inspect::State,
    pub stats: stats::State,
    pub episodes: episodes::State,
    pub lyrics: lyrics::State,
    pub model_parts: model_parts::State,
    pub document_outline: document_outline::State,
    pub document_text: document_text::State,
    pub tools: tools::State,
    #[cfg(feature = "video")]
    pub queue: super::queue::State,
    #[cfg(feature = "video")]
    pub previews: super::previews::State,
    #[cfg(feature = "video")]
    pub subtitles: super::subtitle_room::State,
    pub remember: remember::State,
}

/// The later one is drawn over the one before.
const SHOWN: &[fn(&mut Ui, &ScreenCx<'_>, &mut ScreenOut)] = &[
    stats::show,
    lyrics::show,
    episodes::show,
    inspect::show,
    #[cfg(feature = "model3d")]
    super::model_tools::show,
    model_parts::show,
    document_outline::show,
    document_text::show,
    compare::show,
    slideshow::show,
    #[cfg(feature = "video")]
    super::queue::show,
    tools::show,
    go_to::show,
    context::show,
];

pub(super) fn show(ui: &mut Ui, cx: &ScreenCx<'_>, out: &mut ScreenOut) {
    for show in SHOWN {
        show(ui, cx, out);
    }
}

/// Once per frame, after picture, film and controller are up to date.
pub(super) fn follow(window: &mut WindowState, cx: &SyncCx<'_>, wake: &mut Wake) {
    remember::follow(window, cx);
    #[cfg(feature = "video")]
    super::film_picture::follow(window, cx, wake);
    #[cfg(feature = "video")]
    super::subtitle_room::follow(window, cx, wake);
    #[cfg(feature = "video")]
    super::video::follow_wait(window, cx, wake);
    #[cfg(feature = "video")]
    super::queue::follow(window, cx, wake);
    #[cfg(feature = "video")]
    super::previews::follow(window);
    tools::follow(window, cx, wake);
    episodes::follow(window, cx, wake);
    slideshow::follow(window, cx, wake);
}

/// Contexts of keys besides those of the view.
pub(crate) fn contexts(window: &WindowState) -> Contexts {
    if window.mode == Mode::Browser {
        return Contexts::empty();
    }
    tools::contexts(window) | slideshow::contexts(window) | compare::contexts(window)
}
