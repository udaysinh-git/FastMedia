//! Deleting: to the trash of the system, or for good.

use fm_core::{Location, VfsError, VfsErrorKind};

use super::{FileReport, OpCx};

/// `Unsupported` when the drive has no trash. The interface then asks whether to delete for good.
pub(super) fn trash(
    _items: &[Location],
    _cx: &OpCx<'_>,
    _report: &mut FileReport,
) -> Result<(), VfsError> {
    Err(VfsErrorKind::Unsupported.into())
}

pub(super) fn delete(
    _items: &[Location],
    _cx: &OpCx<'_>,
    _report: &mut FileReport,
) -> Result<(), VfsError> {
    Err(VfsErrorKind::Unsupported.into())
}
