//! Scheduler, item sets, prefetch, file operations and engine events.
//!
//! The interface sends a [`Demand`] and [`Command`]s, wakes up for [`Event`]s and reads snapshots.
//! No call from the interface waits for a worker thread, a disk or a decoder.

mod engine;
mod message;
mod view;

pub use engine::{Engine, EngineConfig, Wake};
pub use message::{Command, Event, Notice, OpId, SetChange};
pub use view::{ItemView, ThumbState};

pub use fm_core::{Demand, SetSnapshot, ViewId};
/// The shell has no decoders of its own.
pub use fm_decode::{Opened, open};
pub use fm_vfs::FolderView;
