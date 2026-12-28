//! Files with pages: comic archives, whose pages are the pictures inside, and PDF.

mod comic;
mod file;
mod names;
mod pdf;
mod rar;
mod sevenz;
mod shelf;
mod tar;
mod zip;

pub use comic::Comic;
pub use pdf::PdfPages;

use fm_core::{DecodeError, Limits};

use file::File;

/// More are not listed.
const MAX_MEMBERS: usize = 100_000;

/// A file in an archive.
struct Member {
    name: String,
    /// Unpacked. 0 for folders, links and empty files.
    size: u64,
    /// Encrypted.
    locked: bool,
}

/// What an archive holds. The numbers of members are places in `members`.
trait Members: Send {
    fn members(&self) -> &[Member];

    /// Unpacks a member and gives it to `take`. Where members cannot be unpacked on their own, the
    /// pages before it are given as well, and with `ahead` some behind it. Never unpacks more than
    /// `most` bytes in total.
    fn read(
        &self,
        file: &File,
        wanted: usize,
        ahead: bool,
        most: u64,
        take: &mut dyn FnMut(usize, Vec<u8>),
    ) -> Result<(), DecodeError>;
}

/// Memory for the dictionary of an unpacker.
const DICTIONARY: u64 = 256 << 20;

/// All bytes that one call may unpack.
fn most(limits: &Limits) -> u64 {
    limits.max_output_bytes
}

fn no_page(page: u32) -> DecodeError {
    DecodeError::damaged(format!("there is no page {}", u64::from(page) + 1))
}
