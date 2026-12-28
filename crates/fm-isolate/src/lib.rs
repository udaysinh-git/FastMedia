//! Worker protocol, shared memory and sandbox for the decoder process.

#[cfg(windows)]
#[allow(unsafe_code)] // There is no safe way to it.
mod job;

#[cfg(windows)]
pub use job::Job;
