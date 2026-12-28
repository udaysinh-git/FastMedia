use toml_edit::Table;

use crate::file;

/// The commands that the user has run by name, the newest first, as `keys.toml` writes them.
/// `None` leaves the list in the file alone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LastCommands(pub Option<Vec<String>>);

impl LastCommands {
    pub(crate) fn read(root: &Table) -> Self {
        Self(file::texts(root, "palette", "recent"))
    }

    pub(crate) fn write(&self, root: &mut Table) {
        if let Some(list) = &self.0 {
            file::set_texts(root, "palette", "recent", list);
        }
    }
}
