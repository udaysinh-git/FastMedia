//! Folders that change while they are open.

use fm_core::{Location, PlaceId, SetId, SetSnapshot};
use fm_vfs::ListSource;

use super::Core;

#[derive(Default)]
pub(super) struct State {
    on: bool,
    /// As the watcher knows them.
    folders: Vec<Location>,
}

impl Core {
    pub(super) fn set_watching(&mut self, on: bool) {
        self.watch.on = on;
    }

    /// The local folders of all open sets, when they are other ones than before.
    pub(super) fn folders_to_watch(&mut self) -> Option<Vec<Location>> {
        let mut folders = Vec::new();
        if self.watch.on {
            for set in self.sets.values() {
                if let ListSource::Folder(folder) = &set.source
                    && folder.place == PlaceId::LOCAL
                    && !folders.contains(folder)
                {
                    folders.push(folder.clone());
                }
            }
            folders.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
        }
        if folders == self.watch.folders {
            return None;
        }
        self.watch.folders.clone_from(&folders);
        Some(folders)
    }

    /// Lists the sets of these folders again. A file operation calls it too when it ends.
    pub(super) fn folders_changed(&mut self, changed: &[Location]) {
        let shows = |source: &ListSource| match source {
            ListSource::Folder(folder) => changed.contains(folder),
            ListSource::Files(_) => false,
        };
        let sets = self.sets.iter().filter(|(_, set)| shows(&set.source));
        let sets: Vec<SetId> = sets.map(|(id, _)| *id).collect();
        for set in sets {
            self.list(set);
        }
        self.index_again(changed);
    }

    /// Whether new files of a set wait for [`Core::accept_pending`].
    pub(super) fn hold_additions(&mut self, _set: SetId, _hold: bool) {}

    pub(super) fn accept_pending(&mut self, _set: SetId) {}

    /// Every new listing of a set goes through here before anybody sees it. `None` keeps it back,
    /// and what is given out can leave the additions out.
    pub(super) fn hold_back(&mut self, _set: SetId, new: SetSnapshot) -> Option<SetSnapshot> {
        Some(new)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use fm_core::VPath;

    use super::*;

    #[test]
    fn folders_are_told_once() {
        let outside = Arc::new(crate::job::RealOutside(Arc::default()));
        let mut core = Core::new(fm_core::Size::new(9, 9), None, 1, outside);
        let at = Location {
            place: PlaceId::LOCAL,
            path: VPath::local(PathBuf::from("photos")),
            member: None,
        };
        let open = crate::Command::OpenFolder {
            at: at.clone(),
            view: fm_vfs::FolderView::default(),
            first: None,
        };
        core.command(std::time::Duration::ZERO, crate::OpId(1), open);
        assert_eq!(core.folders_to_watch(), None);
        core.set_watching(true);
        assert_eq!(core.folders_to_watch(), Some(vec![at.clone()]));
        assert_eq!(core.folders_to_watch(), None);
        let lists = core.out.lists.len();
        core.folders_changed(&[at]);
        assert_eq!(core.out.lists.len(), lists + 1);
        core.set_watching(false);
        assert_eq!(core.folders_to_watch(), Some(Vec::new()));
    }
}
