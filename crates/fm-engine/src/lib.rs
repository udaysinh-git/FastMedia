//! Scheduler, item sets, prefetch, file operations and engine events.
//!
//! The interface sends a [`Demand`] and [`Command`]s, wakes up for [`Event`]s and reads snapshots.
//! No call from the interface waits for a worker thread, a disk or a decoder.

mod catalogue;
mod core;
mod details;
mod edit;
mod engine;
#[cfg(test)]
mod fake;
mod folder_facts;
mod front;
#[cfg(feature = "worker")]
mod isolate;
mod job;
mod media_thumbs;
mod memory;
mod message;
mod ops;
mod policy;
mod remotes;
mod runtime;
#[cfg(test)]
mod tests;
mod thumbs;
mod view;

pub use edit::crop::Crop;
pub use edit::encode::{encode_jpeg, encode_png};
pub use edit::pixels::{Original, frame_pixels};
pub use edit::save::{Edit, SaveOptions};
pub use engine::{Engine, EngineConfig, Wake};
pub use folder_facts::FolderFacts;
#[cfg(feature = "worker")]
pub use isolate::{film, isolate, isolate_with, use_libmpv};
pub use media_thumbs::{MediaPicture, MediaThumbs};
pub use memory::{Memory, MemoryProbe, system_memory};
pub use message::{Command, Event, Notice, OpId, SetChange};
pub use ops::{
    Answer, Choice, Conflict, FileOp, FileProgress, FileReport, Transfer, is_valid_name,
};
pub use remotes::{AskTrust, Servers, is_remote_file, is_remote_url};
pub use thumbs::ThumbKinds;
pub use thumbs::index::{IndexHost, IndexPower, IndexRules, IndexScope, IndexStatus};
pub use view::{FileTrouble, ItemView, ThumbFacts, ThumbHint, ThumbState};

pub use fm_core::{Demand, SetSnapshot, ViewId};
/// The shell has no decoders of its own.
pub use fm_decode::{Animation, Opened, Prepared, open, resize, turned};
pub use fm_vfs::{FolderView, Kinds};
