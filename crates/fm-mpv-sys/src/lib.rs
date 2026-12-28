//! Binding to libmpv, loaded at run time.
//!
//! Written against `client.h`, `render.h`, `render_d3d11.h` and `stream_cb.h` of mpv 0.42.0, client
//! API 2.6. Only functions that exist since API 2.0 are used, so the libraries of the distributions
//! work too. An older one refuses Direct3D 11 with an error. [`sys`] holds the
//! names of C, everything else is safe to use.

#![allow(unsafe_code)]

mod handle;
mod library;
mod render;
mod stream;
pub mod sys;

pub use handle::{Error, Event, Format, Handle, Mpv, Value};
pub use library::{Library, LoadError, NAME, use_library};
pub use render::RenderContext;
pub use stream::{OpenStream, Stream};
