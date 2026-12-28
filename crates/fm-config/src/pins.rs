use toml_edit::Table;

use crate::file;

/// Folders at the top of the sidebar, as paths or addresses, in the order of the user.
/// `None` leaves the list in the file alone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pins(pub Option<Vec<String>>);

impl Pins {
    pub(crate) fn read(root: &Table) -> Self {
        Self(file::texts(root, "places", "pinned"))
    }

    pub(crate) fn write(&self, root: &mut Table) {
        if let Some(list) = &self.0 {
            file::set_texts(root, "places", "pinned", list);
        }
    }
}
