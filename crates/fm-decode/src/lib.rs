//! Still picture decoders and resizing.
//!
//! [`open`] finds the format and the decoder. Decoders return the file's own colour values with
//! straight alpha and leave the orientation to the renderer. [`Prepared`] turns them into rows of a
//! texture.

mod convert;
mod exif;
mod input;
mod jpeg;
mod png;
mod registry;
mod resize;

pub use convert::Prepared;
pub use registry::{Opened, decoders, open};
pub use resize::resize;
