use toml_edit::Table;

use crate::file;

/// The last folders as paths or addresses, the newest first.
/// `None` leaves the list in the file alone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recent(pub Option<Vec<String>>);

impl Recent {
    pub(crate) fn read(root: &Table) -> Self {
        Self(file::texts(root, "places", "recent"))
    }

    pub(crate) fn write(&self, root: &mut Table) {
        if let Some(list) = &self.0 {
            file::set_texts(root, "places", "recent", list);
        }
    }
}
