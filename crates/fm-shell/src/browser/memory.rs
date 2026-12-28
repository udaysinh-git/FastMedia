//! Folders that keep a view of their own.

use std::path::Path;

use fm_engine::FolderView;

/// A folder is about to be opened with this view.
pub(super) fn prepare(_folder: &Path, _view: &mut FolderView) {}
