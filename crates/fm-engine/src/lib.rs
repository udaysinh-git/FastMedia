//! Scheduler, item sets, prefetch, file operations and engine events.
//!
//! The interface sends a [`Demand`] and [`Command`]s, wakes up for [`Event`]s and reads snapshots.
//! No call from the interface waits for a worker thread, a disk or a decoder.

mod core;
mod engine;
#[cfg(test)]
mod fake;
mod front;
mod job;
mod memory;
mod message;
mod policy;
mod runtime;
#[cfg(test)]
mod tests;
mod thumbs;
mod view;

pub use engine::{Engine, EngineConfig, Wake};
pub use memory::{Memory, MemoryProbe, system_memory};
pub use message::{Command, Event, Notice, OpId, SetChange};
pub use view::{ItemView, ThumbState};

pub use fm_core::{Demand, SetSnapshot, ViewId};
/// The shell has no decoders of its own.
pub use fm_decode::{Opened, Prepared, open, resize};
pub use fm_vfs::FolderView;
