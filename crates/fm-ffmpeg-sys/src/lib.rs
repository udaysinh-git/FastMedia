//! Binding to the libraries of FFmpeg, loaded at run time.
//!
//! Written against the headers of FFmpeg 9.1, the version of the Windows package. The structs of
//! FFmpeg change with every major version, so the few fields that are read have a table of places
//! for each supported one, 6.1 to 9, in [`layout`]. Any other version is refused. [`sys`] holds the
//! names of C, everything else is safe to use.

#![allow(unsafe_code)]

mod decoder;
mod input;
mod layout;
mod library;
mod still;
pub mod sys;

pub use decoder::{Decoder, Frame, Scaled};
pub use input::{Input, Kind, Packet, Source, Stream};
pub use library::{Error, Library, LoadError};
pub use still::{Colors, StillCodec, StillDecoder};
