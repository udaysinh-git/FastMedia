//! Decoders for still and animated pictures, and resizing.
//!
//! [`open`] finds the format and the decoder. Decoders return the file's own colour values with
//! straight alpha and leave the orientation to the renderer. [`Prepared`] turns them into rows of a
//! texture.

mod anim;
mod blocks;
mod bmp;
mod buffer;
mod coded;
mod convert;
#[cfg(feature = "documents")]
mod document;
mod exif;
mod exr;
mod gif;
mod hdr;
mod heif;
mod ico;
mod input;
mod jpeg;
mod jpeg_small;
mod jxl;
mod linear;
mod mpf;
mod png;
mod pnm;
mod profile;
mod psd;
mod qoi;
mod raw;
mod registry;
mod resize;
mod rows;
mod svg;
mod texture;
mod tga;
mod thumb;
mod tiff;
mod webp;

pub use anim::Animation;
pub use blocks::{TINY_SIDE, Tiny, thumb_blocks, thumb_pixels, tiny_blocks};
pub use coded::allow_native;
pub use convert::Prepared;
pub use registry::{Away, Isolation, Opened, decoders, isolate, open};
pub use resize::resize;
pub use thumb::{
    Thumb, decode_small, decode_thumb, embedded_thumb, frame_to_srgb, pack_thumb, shrink_thumb,
    to_srgb, turned, unpack_thumb,
};
