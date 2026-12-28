//! Commands of the viewer that are to come, one file per batch of docs/research/09-viewer-gaps.md.
//! Those of films are in `commands/playback`. A batch replaces the [`super::not_yet`] of its command.

use super::CommandDef;

mod animation;
pub(crate) mod clip;
mod compare;
mod context;
mod document;
mod document_find;
mod edit;
mod go_to;
mod inspect;
mod later;
mod mini;
#[cfg(feature = "model3d")]
mod model_clips;
#[cfg(feature = "model3d")]
mod model_look;
#[cfg(feature = "model3d")]
mod model_tools;
mod nav_folder;
mod print;
mod raw;
mod slideshow;
mod wallpaper;

/// Unlike [`super::AREAS`] a slice may have commands of several areas.
pub(super) static COMMANDS: &[&[CommandDef]] = &[
    context::COMMANDS,
    animation::COMMANDS,
    go_to::COMMANDS,
    clip::COMMANDS,
    wallpaper::COMMANDS,
    slideshow::COMMANDS,
    edit::COMMANDS,
    compare::COMMANDS,
    inspect::COMMANDS,
    raw::COMMANDS,
    nav_folder::COMMANDS,
    print::COMMANDS,
    mini::COMMANDS,
    document::COMMANDS,
    document_find::COMMANDS,
    #[cfg(feature = "model3d")]
    model_tools::COMMANDS,
    #[cfg(feature = "model3d")]
    model_look::COMMANDS,
    #[cfg(feature = "model3d")]
    model_clips::COMMANDS,
    later::COMMANDS,
];
