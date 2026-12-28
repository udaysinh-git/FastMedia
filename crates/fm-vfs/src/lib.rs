//! Local files, listing, sorting and the common part of all remote places.

mod list;
mod local;
mod natural;
mod open;
mod peek;
mod remote;
mod sort;
mod storage;
mod store;

pub use list::{
    FolderView, ListRequest, ListSource, Lister, LocalLister, arrange, known_files, list_storage,
};
pub use local::LocalStorage;
pub use open::open_local;
pub use peek::{Peeked, peek};
pub use remote::{BlockFile, Originals, Places, Remote, RemoteStorage, Tuning};
pub use storage::{Caps, Entry, ListOpts, ListPage, Name, Stat, Storage};
