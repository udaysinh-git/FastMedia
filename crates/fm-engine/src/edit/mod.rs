//! Saves changes to pictures: a temporary file first, then a swap. Batches 8 and 20 of
//! docs/research/09-viewer-gaps.md.

mod adjust;
pub(crate) mod crop;
mod draw;
pub(crate) mod encode;
mod jpeg;
pub(crate) mod pixels;
mod png;
pub(crate) mod save;
mod tags;
