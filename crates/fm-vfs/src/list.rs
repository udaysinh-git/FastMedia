use std::sync::Arc;

use fm_core::{Cancel, ListState, Location, SetId, SetSnapshot, Sort, VfsError, VfsErrorKind};

/// Reads the entries of a set. The engine runs it on a listing thread of the volume, and tests put
/// a fake in its place.
pub trait Lister: Send + Sync {
    /// Blocks until the listing is complete, has failed or `cancel` fires.
    ///
    /// `publish` gets a snapshot after each batch: the first after 256 entries or 10 ms, then in
    /// growing steps, the last with `ListState::Complete`. Each has a higher `rev` and keeps the
    /// slots of the one before. An error after the first entries is published as
    /// `ListState::Partial` and is not returned.
    fn list(
        &self,
        request: &ListRequest,
        cancel: &Cancel,
        publish: &mut dyn FnMut(SetSnapshot),
    ) -> Result<(), VfsError>;
}

#[derive(Clone, Debug)]
pub struct ListRequest {
    pub set: SetId,
    pub source: ListSource,
    pub view: FolderView,
    /// What is already on screen, from [`known_files`] or an older listing. Its items keep their
    /// slots, and new revisions count on from it.
    pub known: Option<SetSnapshot>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ListSource {
    Folder(Location),
    /// Several files opened together. The set holds these and nothing else, in this order.
    Files(Vec<Location>),
}

/// What of a folder is shown, and in which order.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct FolderView {
    pub sort: Sort,
    /// Part of a name, compared without case. Empty shows everything.
    pub filter: String,
    /// List the folders below as well.
    pub subfolders: bool,
    pub hidden: bool,
    /// Leave out folders and files that no viewer opens. Set for a file opened from the system.
    pub media_only: bool,
}

/// Lists local folders.
#[derive(Clone, Copy, Debug, Default)]
pub struct LocalLister;

impl Lister for LocalLister {
    fn list(
        &self,
        _: &ListRequest,
        _: &Cancel,
        _: &mut dyn FnMut(SetSnapshot),
    ) -> Result<(), VfsError> {
        Err(VfsErrorKind::Unsupported.into())
    }
}

/// A set of files whose names are known, without any disk access. The file at index `n` gets slot
/// `n`. The engine uses it to show a picture before the listing of its folder has begun.
pub fn known_files(set: SetId, _files: &[Location]) -> SetSnapshot {
    SetSnapshot {
        id: set,
        rev: 1,
        state: ListState::Listing { found: 0 },
        store: Arc::new(NoEntries),
        order: Arc::default(),
        rank: Arc::default(),
    }
}

/// The same entries in another order or with another filter, with the next `rev`. Can take tens of
/// milliseconds for a large folder, so it does not belong on the interface thread.
pub fn arrange(snapshot: &SetSnapshot, _view: &FolderView) -> SetSnapshot {
    SetSnapshot {
        rev: snapshot.rev + 1,
        ..snapshot.clone()
    }
}

struct NoEntries;

impl fm_core::StoreView for NoEntries {
    fn row(&self, _: u32) -> Option<fm_core::Row<'_>> {
        None
    }

    fn location(&self, _: u32) -> Option<Location> {
        None
    }

    fn version(&self, _: u32) -> Option<fm_core::Version> {
        None
    }

    fn details(&self, _: u32) -> Option<Arc<fm_core::ItemDetails>> {
        None
    }
}
