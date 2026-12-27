//! Explorer starts one process for each selected file. This turns them back into one selection.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::Request;

/// Files that arrive within this time of each other belong together.
pub const GAP: Duration = Duration::from_millis(150);
/// A selection ends after this time even if files keep coming.
const LONGEST: Duration = Duration::from_secs(3);

/// Something to open.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Opening {
    pub request: Request,
    /// The only path is a folder.
    pub is_folder: bool,
    /// The files of the opening before with the rest of the selection. They belong in the window
    /// that got the first one.
    pub joins: bool,
}

/// Lets the first file through at once. The whole selection follows when no more files come, with
/// the first file still in front.
#[derive(Debug, Default)]
pub struct Collector {
    batch: Option<Batch>,
}

#[derive(Debug)]
struct Batch {
    request: Request,
    known: HashSet<PathBuf>,
    /// With the starts of their processes, since these do not arrive in order.
    rest: Vec<(u64, PathBuf)>,
    first: Instant,
    last: Instant,
}

impl Batch {
    fn due(&self) -> Instant {
        (self.last + GAP).min(self.first + LONGEST)
    }
}

impl Collector {
    /// Takes a request that arrived at `at` and returns what to open now. Folders, starts without
    /// files and requests for a new window stay by themselves.
    pub fn add(&mut self, request: Request, at: Instant, is_folder: bool) -> Vec<Opening> {
        let alone = is_folder || request.files.is_empty() || request.new_window;
        let before = if alone {
            self.finish()
        } else {
            self.take_due(at)
        };
        let mut openings = Vec::from_iter(before);
        if let Some(batch) = &mut self.batch {
            batch.last = at;
            for file in request.files {
                if batch.known.insert(file.clone()) {
                    batch.rest.push((request.started, file));
                }
            }
            return openings;
        }
        if !alone {
            self.batch = Some(Batch {
                known: request.files.iter().cloned().collect(),
                request: request.clone(),
                rest: Vec::new(),
                first: at,
                last: at,
            });
        }
        openings.push(Opening {
            request,
            is_folder,
            joins: false,
        });
        openings
    }

    /// When to call [`Self::take_due`].
    pub fn due(&self) -> Option<Instant> {
        self.batch.as_ref().map(Batch::due)
    }

    pub fn take_due(&mut self, now: Instant) -> Option<Opening> {
        if self.due()? > now {
            return None;
        }
        self.finish()
    }

    /// Ends the selection without waiting for more.
    pub fn finish(&mut self) -> Option<Opening> {
        let mut batch = self.batch.take()?;
        if batch.rest.is_empty() {
            return None;
        }
        batch.rest.sort_by_key(|(started, _)| *started);
        let rest = batch.rest.into_iter().map(|(_, file)| file);
        batch.request.files.extend(rest);
        Some(Opening {
            request: batch.request,
            is_folder: false,
            joins: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(files: &[&str], started: u64) -> Request {
        Request {
            files: files.iter().map(PathBuf::from).collect(),
            started,
            ..Request::default()
        }
    }

    fn names(opening: &Opening) -> Vec<&str> {
        let files = opening.request.files.iter();
        files.map(|file| file.to_str().unwrap()).collect()
    }

    fn ms(count: u64) -> Duration {
        Duration::from_millis(count)
    }

    #[test]
    fn five_files_become_one_set() {
        let mut collector = Collector::default();
        let start = Instant::now();
        let first = collector.add(request(&["c"], 3), start, false);
        assert_eq!(first.len(), 1);
        assert!(!first[0].joins);
        for (index, (name, started)) in [("e", 5), ("a", 1), ("d", 4), ("b", 2)].iter().enumerate()
        {
            let at = start + ms(140) * (index as u32 + 1);
            assert_eq!(collector.add(request(&[name], *started), at, false), []);
        }
        let last = start + ms(560);
        assert_eq!(collector.due(), Some(last + GAP));
        assert_eq!(collector.take_due(last + ms(149)), None);
        let set = collector.take_due(last + GAP).unwrap();
        assert!(set.joins);
        assert_eq!(names(&set), ["c", "a", "b", "d", "e"]);
        assert_eq!(collector.due(), None);
    }

    #[test]
    fn a_single_file_opens_once() {
        let mut collector = Collector::default();
        let start = Instant::now();
        assert_eq!(collector.add(request(&["a"], 1), start, false).len(), 1);
        // A double click too many.
        let again = collector.add(request(&["a"], 2), start + ms(20), false);
        assert_eq!(again, []);
        assert_eq!(collector.take_due(start + ms(500)), None);
        assert_eq!(collector.due(), None);
    }

    #[test]
    fn a_pause_starts_the_next_set() {
        let mut collector = Collector::default();
        let start = Instant::now();
        collector.add(request(&["a"], 1), start, false);
        collector.add(request(&["b"], 2), start, false);
        let openings = collector.add(request(&["c"], 3), start + GAP, false);
        assert_eq!(openings.len(), 2);
        assert_eq!(names(&openings[0]), ["a", "b"]);
        assert_eq!(names(&openings[1]), ["c"]);
        assert!(!openings[1].joins);
    }

    #[test]
    fn folders_and_new_windows_stay_alone() {
        let mut collector = Collector::default();
        let start = Instant::now();
        collector.add(request(&["a"], 1), start, false);
        assert_eq!(collector.add(request(&["folder"], 2), start, true).len(), 1);
        assert_eq!(collector.add(request(&["b"], 3), start, false).len(), 1);
        assert_eq!(collector.add(request(&[], 4), start, false).len(), 1);
        let window = Request {
            new_window: true,
            ..request(&["c"], 5)
        };
        assert_eq!(collector.add(window, start, false).len(), 1);
        assert_eq!(collector.due(), None);
    }

    #[test]
    fn a_flood_does_not_keep_a_set_open() {
        let mut collector = Collector::default();
        let start = Instant::now();
        let mut sets = 0;
        for index in 0..100 {
            let file = index.to_string();
            let at = start + ms(100) * index;
            let openings = collector.add(request(&[&file], 1), at, false);
            sets += openings.iter().filter(|opening| opening.joins).count();
        }
        assert_eq!(sets, 3);
    }
}
