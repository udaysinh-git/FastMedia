//! New names for one file, and new folders.

use fm_core::{Location, VfsError, VfsErrorKind};

use super::{FileReport, OpCx};

/// Whether a system takes this as the name of a file. Does not look at the disk, so the interface
/// can ask with every key.
pub fn is_valid_name(name: &str) -> bool {
    !name.is_empty()
}

pub(super) fn rename(
    _item: &Location,
    _name: &str,
    _cx: &OpCx<'_>,
    _report: &mut FileReport,
) -> Result<(), VfsError> {
    Err(VfsErrorKind::Unsupported.into())
}

pub(super) fn new_folder(
    _parent: &Location,
    _name: &str,
    _items: &[Location],
    _cx: &OpCx<'_>,
    _report: &mut FileReport,
) -> Result<(), VfsError> {
    Err(VfsErrorKind::Unsupported.into())
}
