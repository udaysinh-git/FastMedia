//! What files say about themselves besides their pixels: EXIF, the names of colour profiles, and
//! the histogram of a decoded picture. Audio tags too. XMP follows.
//!
//! Everything here reads files or many pixels, so it belongs on a worker thread.

mod boxes;
mod container;
mod exif;
mod histogram;
mod icc;
mod lrc;
mod tags;

pub use container::{exif_block, read_exif};
pub use exif::Exif;
pub use histogram::histogram;
pub use icc::profile_name;
pub use tags::{Tags, read_tags};
