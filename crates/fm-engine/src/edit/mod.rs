//! Saves changes to pictures: a temporary file first, then a swap. Batches 8 and 20 of
//! docs/research/09-viewer-gaps.md.

mod adjust;
mod crop;
mod draw;
pub(crate) mod encode;
pub(crate) mod pixels;
