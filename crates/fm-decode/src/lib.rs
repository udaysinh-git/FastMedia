//! Still picture decoders and resizing.
//!
//! [`open`] finds the format and the decoder. Decoders return the file's own colour values with
//! straight alpha and leave the orientation to the renderer.

mod exif;
mod input;
mod jpeg;
mod png;
mod registry;

pub use registry::{Opened, decoders, open};
