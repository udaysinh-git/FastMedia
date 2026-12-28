use std::path::PathBuf;
use std::sync::Arc;

use fm_core::{DecodeError, FirstScreen, ItemId, Location, Quality, SetId, Sort, VfsError};
use fm_vfs::FolderView;

use crate::ops::{Answer, Conflict, FileOp, FileProgress, FileReport};

/// Names one [`Command`] that was sent. Never used twice in a session.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct OpId(pub u64);

/// What the interface asks for besides demands.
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
        /// What the grid is going to show, so that its thumbnails start before the first frame.
        first: Option<FirstScreen>,
    },
    /// An address of a server, such as `sftp://user@host/path`. A file opens its folder like
    /// `OpenFiles` does, anything else opens as a folder with `view`. See
    /// [`crate::is_remote_file`].
    OpenUrl {
        url: String,
        view: FolderView,
        first: Option<FirstScreen>,
    },
    /// Order, filter, kinds and everything else about how a set is shown. Lists again only when the
    /// folders below come or go.
    SetView {
        set: SetId,
        view: FolderView,
    },
    /// Makes a set of these items of another one, in this order. The answer is
    /// [`Event::SetOpened`] with the item at `focus`.
    OpenItems {
        set: SetId,
        items: Vec<ItemId>,
        focus: usize,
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
    /// Whether new files have to wait for `AcceptPending`, because the user has scrolled or selected.
    HoldAdditions {
        set: SetId,
        hold: bool,
    },
    /// Whether the folders of all sets are watched, which they are not at the start.
    Watch(bool),
    /// Changes files, one operation after the other. See [`Event::FilesDone`].
    File(FileOp),
    /// The answer to [`Event::FileConflict`].
    AnswerConflict {
        op: OpId,
        answer: Answer,
    },
    CloseSet(SetId),
    /// Ends the listing of a set and keeps the files that it has found.
    StopListing {
        set: SetId,
    },
    /// Stops a command that still runs. Unknown ids are ignored.
    CancelOp(OpId),
    /// Stops a transfer with a server, which can go on later. See [`crate::Servers::unfinished`].
    PauseOp(OpId),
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
    /// Comes a few times per second. Only the last one counts.
    FileProgress {
        op: OpId,
        progress: FileProgress,
    },
    /// The operation waits for `AnswerConflict` or `CancelOp`.
    FileConflict {
        op: OpId,
        conflict: Arc<Conflict>,
    },
    /// The end of every [`Command::File`], also after errors and `CancelOp`.
    FilesDone {
        op: OpId,
        report: Arc<FileReport>,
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
