use toml_edit::Table;

use crate::file;

/// Folders that files were copied or moved to, as paths, the newest first.
/// `None` leaves the list in the file alone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Targets(pub Option<Vec<String>>);

impl Targets {
    pub(crate) fn read(root: &Table) -> Self {
        Self(file::texts(root, "files", "recent_targets"))
    }

    pub(crate) fn write(&self, root: &mut Table) {
        if let Some(list) = &self.0 {
            file::set_texts(root, "files", "recent_targets", list);
        }
    }
}
