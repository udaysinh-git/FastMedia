//! A short look into a folder, for its thumbnail.

use fm_core::{Cancel, Location, VfsError, VfsErrorKind};

use crate::natural::Keys;
use crate::storage::{ListOpts, Stat, Storage, join};

/// An entry of a folder with its place.
#[derive(Clone, Debug)]
pub struct Peeked {
    pub location: Location,
    /// For display.
    pub name: String,
    pub stat: Stat,
}

/// The entries of a folder, sorted by name. Stops reading when there are `most`, so in a larger
/// folder they are the ones that the place gives first. All that came until then are there.
pub fn peek(
    storage: &dyn Storage,
    folder: &Location,
    most: usize,
    cancel: &Cancel,
) -> Result<Vec<Peeked>, VfsError> {
    let mut entries = Vec::new();
    let listed = storage.list(&folder.path, ListOpts::default(), cancel, &mut |page| {
        entries.extend(page.entries);
        if entries.len() < most {
            return Ok(());
        }
        // Any error ends the listing.
        Err(VfsErrorKind::Cancelled.into())
    });
    if entries.len() < most || cancel.is_cancelled() {
        listed?;
    }
    let mut keys = Keys::default();
    let mut found: Vec<(u32, Peeked)> = Vec::with_capacity(entries.len());
    for (at, entry) in (0..).zip(entries) {
        let name = entry.name.display().into_owned();
        keys.push(&name);
        let location = Location {
            place: folder.place,
            path: join(&folder.path, &entry.name),
            member: None,
        };
        let stat = entry.stat;
        found.push((
            at,
            Peeked {
                location,
                name,
                stat,
            },
        ));
    }
    found.sort_by(|(a, _), (b, _)| keys.get(*a).cmp(keys.get(*b)));
    Ok(found.into_iter().map(|(_, entry)| entry).collect())
}
