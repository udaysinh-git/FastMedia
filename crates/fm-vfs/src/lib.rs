//! Local files, listing, sorting and the common part of all remote places.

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

pub use list::{
    FolderView, ListRequest, ListSource, Lister, LocalLister, OnScreen, arrange, known_files,
    list_storage,
};
pub use local::LocalStorage;
pub use open::{open_head, open_local, open_pieces};
pub use peek::{Peeked, peek};
pub use remote::{BlockFile, Listings, Originals, Places, Remote, RemoteStorage, Tuning};
pub use sort::Kinds;
pub use storage::{Caps, Entry, ListOpts, ListPage, Name, Stat, Storage};
pub use watch::{Changes, Watched, Watcher};
