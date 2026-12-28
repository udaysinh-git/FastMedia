//! What is inside a folder, counted in the background.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use fm_core::{Location, SetId};

use crate::Event;
use crate::front::Outbox;
use crate::runtime::Shared;

/// A question that comes later counts the folder again.
const FRESH: Duration = Duration::from_secs(10);
/// Answers that are kept. Then all of them are forgotten.
const MOST: usize = 10_000;
/// Folders that wait. A fast scroll asks for more, and those that have left the screen go first.
const WAITING: usize = 400;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FolderFacts {
    pub items: u32,
    /// Of all files below, when somebody has counted them.
    pub bytes: Option<u64>,
}

/// The answers so far. `shared` has the threads and the places.
#[derive(Default)]
pub(crate) struct Facts(Arc<Mutex<Counted>>);

#[derive(Default)]
struct Counted {
    known: HashMap<Location, Answer>,
    /// The last question is answered first.
    waiting: VecDeque<(SetId, Location)>,
    /// A thread is at work.
    is_running: bool,
}

struct Answer {
    /// `None` while it is counted for the first time, and for a folder that cannot be read.
    facts: Option<FolderFacts>,
    asked: Instant,
}

fn lock(counted: &Mutex<Counted>) -> MutexGuard<'_, Counted> {
    counted.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Facts {
    /// `None` until it is known. The first question starts the work. A folder on a server is not
    /// counted, since that costs a request.
    pub fn ask(&self, set: SetId, folder: &Location, shared: &Arc<Shared>) -> Option<FolderFacts> {
        folder.path.as_local()?;
        let now = Instant::now();
        let mut all = lock(&self.0);
        let known = all.known.get(folder).map(|answer| answer.facts);
        let is_fresh = all
            .known
            .get(folder)
            .is_some_and(|answer| now.saturating_duration_since(answer.asked) < FRESH);
        if is_fresh {
            return known.flatten();
        }
        if all.known.len() >= MOST {
            all.known.clear();
        }
        let facts = known.flatten();
        let answer = Answer { facts, asked: now };
        all.known.insert(folder.clone(), answer);
        all.waiting.push_back((set, folder.clone()));
        if all.waiting.len() > WAITING
            && let Some((_, left)) = all.waiting.pop_front()
        {
            // Asked again when it comes back on screen.
            all.known.remove(&left);
        }
        if !std::mem::replace(&mut all.is_running, true) {
            drop(all);
            let counted = Arc::clone(&self.0);
            if !shared.spawn("folder counts", move |shared| work(&counted, shared)) {
                lock(&self.0).is_running = false;
            }
        }
        facts
    }
}

fn work(counted: &Mutex<Counted>, shared: &Shared) {
    loop {
        let mut all = lock(counted);
        let next = all.waiting.pop_back().filter(|_| !shared.is_stopped());
        let Some((set, folder)) = next else {
            all.is_running = false;
            return;
        };
        drop(all);
        let items = folder.path.as_local().and_then(count);
        let facts = items.map(|items| FolderFacts { items, bytes: None });
        let mut all = lock(counted);
        let is_new = all.known.get_mut(&folder).is_some_and(|answer| {
            let old = std::mem::replace(&mut answer.facts, facts);
            old != facts
        });
        drop(all);
        if is_new {
            let mut changes = Outbox::default();
            changes.push(Event::DetailsReady { set });
            shared.post(changes);
        }
    }
}

/// Without the hidden ones, as the browser shows a folder.
fn count(folder: &Path) -> Option<u32> {
    let entries = fs::read_dir(folder).ok()?;
    let shown = entries.flatten().filter(|entry| !is_hidden(entry));
    Some(shown.count().try_into().unwrap_or(u32::MAX))
}

fn is_hidden(entry: &fs::DirEntry) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const HIDDEN: u32 = 2;
        // Comes with the listing.
        let about = entry.metadata();
        if about.is_ok_and(|about| about.file_attributes() & HIDDEN != 0) {
            return true;
        }
    }
    entry.file_name().as_encoded_bytes().starts_with(b".")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_files_do_not_count() {
        let folder = tempfile::tempdir().unwrap();
        for name in ["a.jpg", "b.jpg", ".hidden"] {
            fs::write(folder.path().join(name), "").unwrap();
        }
        fs::create_dir(folder.path().join("inside")).unwrap();
        assert_eq!(count(folder.path()), Some(3));
        assert_eq!(count(&folder.path().join("nowhere")), None);
    }
}
