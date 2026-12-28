//! The unpacked pages of the archive that was read last. Unpacking a page of a solid archive means
//! unpacking all before it, so what came along is kept.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use bytes::Bytes;

const ROOM: usize = 128 << 20;

pub type Key = [u8; 32];

static SHELF: Mutex<Shelf> = Mutex::new(Shelf::new());

struct Shelf {
    key: Key,
    pages: BTreeMap<usize, Bytes>,
    bytes: usize,
}

fn lock() -> MutexGuard<'static, Shelf> {
    SHELF.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn get(key: &Key, member: usize) -> Option<Bytes> {
    let shelf = lock();
    let page = shelf.pages.get(&member).filter(|_| shelf.key == *key);
    page.cloned()
}

/// With `is_reading` the shelf goes to this archive. A thumbnail does not take it from another.
pub fn put(key: &Key, pages: &[(usize, Bytes)], near: usize, is_reading: bool) {
    let mut shelf = lock();
    if shelf.key != *key {
        if !is_reading {
            return;
        }
        *shelf = Shelf::new();
        shelf.key = *key;
    }
    shelf.put(pages, near, ROOM);
}

impl Shelf {
    const fn new() -> Self {
        Self {
            key: [0; 32],
            pages: BTreeMap::new(),
            bytes: 0,
        }
    }

    fn put(&mut self, pages: &[(usize, Bytes)], near: usize, room: usize) {
        for (member, bytes) in pages {
            self.bytes += bytes.len();
            if let Some(old) = self.pages.insert(*member, bytes.clone()) {
                self.bytes -= old.len();
            }
        }
        while self.bytes > room {
            let farthest = self.pages.keys().max_by_key(|page| page.abs_diff(near));
            let Some(bytes) = farthest.copied().and_then(|page| self.pages.remove(&page)) else {
                break;
            };
            self.bytes -= bytes.len();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_farthest_pages_go_first() {
        let mut shelf = Shelf::new();
        let page = |member| (member, Bytes::from_static(&[0; 10]));
        shelf.put(&[page(0), page(1), page(2), page(3)], 2, 100);
        assert_eq!(shelf.bytes, 40);
        shelf.put(&[page(3), page(4)], 4, 30);
        let left: Vec<usize> = shelf.pages.keys().copied().collect();
        assert_eq!((left, shelf.bytes), (vec![2, 3, 4], 30));
    }
}
