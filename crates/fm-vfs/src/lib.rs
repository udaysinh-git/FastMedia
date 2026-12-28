//! Local files, archives, listing, sorting and the common part of all remote places.

mod archive;
mod companions;
mod list;
mod local;
mod natural;
mod open;
mod peek;
mod remote;
mod search;
mod sort;
mod storage;
mod store;
mod watch;

pub use archive::is_archive;
pub use list::{
    FolderView, ListRequest, ListSource, Lister, LocalLister, OnScreen, arrange, known_files,
    list_storage,
};
pub use local::{LocalStorage, is_in_local_archive, is_local_folder};
pub use open::{open_head, open_local, open_pieces};
pub use peek::{Peeked, peek};
pub use remote::{
    BlockFile, Listings, NewShare, Offline, Originals, Places, Remote, RemoteStorage, RemoteWrite,
    Share, Tuning, Upload,
};
pub use sort::Kinds;
pub use storage::{Caps, Entry, ListOpts, ListPage, Name, Stat, Storage, child};
pub use watch::{Changes, Watched, Watcher};
