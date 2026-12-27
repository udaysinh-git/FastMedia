//! Binding to libmpv, loaded at run time.
//!
//! Written against `client.h` and `render.h` of mpv 0.42.0, client API 2.6. Only functions that
//! exist since API 2.0 are used, so the libraries of the distributions work too. [`sys`] holds the
//! names of C, everything else is safe to use.

#![allow(unsafe_code)]

mod handle;
mod library;
mod render;
pub mod sys;

pub use handle::{Error, Event, Format, Handle, Mpv, Value};
pub use library::{Library, LoadError, NAME};
pub use render::RenderContext;
