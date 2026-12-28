//! New names for many files at once.

use fm_core::{Location, VfsError, VfsErrorKind};

use super::{FileReport, OpCx};

pub(super) fn rename(
    _items: &[(Location, String)],
    _cx: &OpCx<'_>,
    _report: &mut FileReport,
) -> Result<(), VfsError> {
    Err(VfsErrorKind::Unsupported.into())
}
