//! What files say about themselves besides their pixels: EXIF, the names of colour profiles, and
//! the histogram of a decoded picture. Audio tags too, and whether a picture or a film covers a
//! sphere or has a view for each eye.
//!
//! Everything here reads files or many pixels, so it belongs on a worker thread.

mod boxes;
mod container;
mod exif;
mod histogram;
mod icc;
mod immersive;
mod lrc;
mod matroska;
mod mp4;
mod tags;
mod xmp;

pub use container::{exif_block, read_exif};
pub use exif::Exif;
pub use histogram::histogram;
pub use icc::profile_name;
pub use immersive::{Clues, Judged};
pub use tags::{Tags, read_tags};
pub use xmp::{property, xmp_packet};
