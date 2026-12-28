//! Colour curves, matrices, ICC conversion and tone curves on the CPU.
//!
//! The working space is linear light with Rec.2020 primaries, where 1.0 is SDR white.
//! This crate knows no other crate of ours, so `fm-decode` translates between its types and
//! `fm_core::ColorInfo`.

mod convert;
mod curve;
mod half;
mod ink;
mod primaries;
mod source;

pub use convert::{ColorError, ColorSource, Converter, Layout, Mat3, Output, roll_off};
pub use ink::Ink;
