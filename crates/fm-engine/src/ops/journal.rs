//! What was done, so that it can be taken back.

use fm_core::{VfsError, VfsErrorKind};

use super::{FileReport, OpCx};

/// The operations of this run that can be undone, the last one at the end.
#[derive(Default)]
pub(crate) struct Journal {}

pub(super) fn undo(_cx: &OpCx<'_>, _report: &mut FileReport) -> Result<(), VfsError> {
    Err(VfsErrorKind::Unsupported.into())
}
