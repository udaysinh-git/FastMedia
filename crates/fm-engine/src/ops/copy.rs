//! Copies and moves files, with progress and questions about names that exist.

use fm_core::{Location, VfsError, VfsErrorKind};

use super::{FileReport, OpCx, Transfer};

pub(super) fn transfer(
    _items: &[Location],
    _to: &Location,
    _how: Transfer,
    _cx: &OpCx<'_>,
    _report: &mut FileReport,
) -> Result<(), VfsError> {
    Err(VfsErrorKind::Unsupported.into())
}
