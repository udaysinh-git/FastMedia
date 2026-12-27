use std::path::PathBuf;
use std::sync::Arc;

use fm_core::{DecodeError, ItemId, Location, Quality, SetId, Sort, VfsError};
use fm_vfs::FolderView;

/// Names one [`Command`] that was sent. Never used twice in a session.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct OpId(pub u64);

/// What the interface asks for besides demands. File operations join in M2, places in M4.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Command {
    /// One file opens its folder, with the file as first item. Several files become a set of their
    /// own. Paths are absolute. The answer is [`Event::SetOpened`] at once, before any listing.
    OpenFiles {
        files: Vec<PathBuf>,
        focus: usize,
    },
    OpenFolder {
        at: Location,
        view: FolderView,
    },
    /// An address of a server, such as `sftp://user@host/path`. A file opens its folder like
    /// `OpenFiles` does, anything else opens as a folder with `view`. See
    /// [`crate::is_remote_file`].
    OpenUrl {
        url: String,
        view: FolderView,
    },
    SetSort {
        set: SetId,
        sort: Sort,
    },
    /// Part of a name. Empty shows everything.
    SetFilter {
        set: SetId,
        query: String,
    },
    /// Lists the folder again and keeps the slots.
    Refresh {
        set: SetId,
    },
    /// Takes in the entries that [`Event::PendingAdditions`] has announced.
    AcceptPending {
        set: SetId,
    },
    CloseSet(SetId),
    /// Stops a command that still runs. Unknown ids are ignored.
    CancelOp(OpId),
}

/// Says that something has changed. The data itself is in `Engine::snapshot`, `Engine::view` and
/// `Engine::thumb`, so events of the same kind may be merged and none carries state.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Event {
    /// The answer to `OpenFiles` and `OpenFolder`. The snapshot exists. `focus` is the opened file
    /// and stays valid while the listing goes on. A folder has none.
    SetOpened {
        op: OpId,
        set: SetId,
        focus: Option<ItemId>,
    },
    OpenFailed {
        op: OpId,
        error: Arc<VfsError>,
    },
    SetChanged {
        set: SetId,
        rev: u64,
        change: SetChange,
    },
    /// `Engine::view` has something better than before.
    ItemReady {
        item: ItemId,
        quality: Quality,
    },
    /// `Engine::view` keeps the error, and the picture if there was an earlier stage.
    ItemFailed {
        item: ItemId,
        error: Arc<DecodeError>,
    },
    ThumbsReady {
        set: SetId,
    },
    DetailsReady {
        set: SetId,
    },
    /// New files that wait because the user has scrolled or selected. `count` is the total.
    PendingAdditions {
        set: SetId,
        count: u32,
    },
    Notice(Notice),
}

/// What is different in the new snapshot. Merged events carry the strongest change.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum SetChange {
    /// Only `SetSnapshot::state`.
    State,
    /// Rows or details of items that were there before.
    Patched,
    /// New items. Known items may have new positions.
    Appended,
    Reordered,
}

/// Something to tell the user that belongs to no item. The interface owns the wording.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Notice {
    /// A part of the engine has crashed twice and stays off.
    SubsystemFailed { name: &'static str },
}
