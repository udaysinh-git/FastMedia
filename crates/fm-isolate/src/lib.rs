//! Worker protocol, shared memory and sandbox for the decoder process.
//!
//! The program is the host. It starts `fm-worker` for the first file that needs it, keeps a few of
//! them, and gives each one job at a time: open a file, and then decode it in one or more calls.
//! Requests and answers are short messages in a pipe. The bytes of files and the pixels are in memory
//! that both share, whose size a worker cannot change. A worker never gets a path or a handle of a
//! file. It asks for bytes and the host reads them.
//!
//! The worker is not trusted. The host checks every size it names, ends it when it is late, and takes
//! its death for the failure of that one file.

#![allow(unsafe_code)]

mod host;
#[cfg(windows)]
mod job;
mod section;
mod system;
mod wire;
mod worker;

pub use host::{Film, Host, Remote};
#[cfg(windows)]
pub use job::Job;
#[cfg(target_os = "macos")]
pub use system::Capped;
pub use wire::FilmAsk;
pub use worker::{Service, run};
