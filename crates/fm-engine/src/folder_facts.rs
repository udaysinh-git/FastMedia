//! What is inside a folder, counted in the background.

use std::sync::Arc;

use fm_core::Location;

use crate::runtime::Shared;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FolderFacts {
    pub items: u32,
    /// Of all files below, when somebody has counted them.
    pub bytes: Option<u64>,
}

/// The answers so far. `shared` has the threads and the places.
#[derive(Default)]
pub(crate) struct Facts {}

impl Facts {
    /// `None` until it is known. The first question starts the work.
    pub fn ask(&self, _folder: &Location, _shared: &Arc<Shared>) -> Option<FolderFacts> {
        None
    }
}
