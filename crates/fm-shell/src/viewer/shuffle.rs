//! A random order in which each item comes once before any comes back.

use std::collections::HashSet;
use std::hash::{BuildHasher as _, Hash, RandomState};

#[derive(Debug)]
pub(super) struct Shuffle<T> {
    /// What was shown, oldest first.
    seen: Vec<T>,
    /// The present one in `seen`.
    at: usize,
    state: u64,
}

impl<T: Copy + Eq + Hash> Default for Shuffle<T> {
    fn default() -> Self {
        Self::new(RandomState::new().hash_one(0_u8))
    }
}

impl<T: Copy + Eq + Hash> Shuffle<T> {
    fn new(seed: u64) -> Self {
        Self {
            seen: Vec::new(),
            at: 0,
            state: seed,
        }
    }

    /// Tells which item is there now, however it came.
    pub fn note(&mut self, now: T) {
        if self.seen.get(self.at) == Some(&now) {
            return;
        }
        if self.seen.get(self.at + 1) == Some(&now) {
            self.at += 1;
        } else if self.at > 0 && self.seen[self.at - 1] == now {
            self.at -= 1;
        } else {
            self.seen.push(now);
            self.at = self.seen.len() - 1;
        }
    }

    /// The one after the present one. `around` starts anew when all have been there.
    pub fn next(&mut self, all: &[T], around: bool) -> Option<T> {
        let is_known = |item: &&T| all.contains(item);
        if let Some(next) = self.seen.get(self.at + 1).filter(is_known) {
            return Some(*next);
        }
        let now = self.seen.get(self.at).copied();
        if let Some(next) = self.pick(all) {
            return Some(next);
        }
        if !around {
            return None;
        }
        self.seen = now.into_iter().collect();
        self.at = 0;
        self.pick(all).or(now)
    }

    /// The one that was there before.
    #[cfg_attr(not(feature = "video"), allow(dead_code))]
    pub fn previous(&self, all: &[T]) -> Option<T> {
        let before = self.seen.get(self.at.checked_sub(1)?);
        before.copied().filter(|item| all.contains(item))
    }

    fn pick(&mut self, all: &[T]) -> Option<T> {
        let seen: HashSet<_> = self.seen.iter().collect();
        let left: Vec<_> = all.iter().filter(|item| !seen.contains(item)).collect();
        if left.is_empty() {
            return None;
        }
        // The steps of SplitMix64.
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.state;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^= mixed >> 31;
        Some(*left[(mixed % left.len() as u64) as usize])
    }
}

#[cfg(test)]
mod tests {
    use fm_core::{ItemId, SetId};

    use super::*;

    #[test]
    fn each_comes_once_and_the_way_back_is_the_same() {
        let all: Vec<_> = (0..20)
            .map(|slot| ItemId {
                set: SetId(1),
                slot,
            })
            .collect();
        for seed in 0..50 {
            let mut shuffle = Shuffle::new(seed);
            let mut way = vec![all[7]];
            shuffle.note(all[7]);
            while let Some(next) = shuffle.next(&all, false) {
                shuffle.note(next);
                way.push(next);
            }
            let once: HashSet<_> = way.iter().collect();
            assert_eq!((way.len(), once.len()), (20, 20));
            for before in way.iter().rev().skip(1) {
                assert_eq!(shuffle.previous(&all), Some(*before));
                shuffle.note(*before);
            }
            assert_eq!(shuffle.previous(&all), None);
            assert_eq!(shuffle.next(&all, false), Some(way[1]));
            shuffle.note(way[19]);
            let again = shuffle.next(&all, true);
            assert!(again.is_some_and(|next| next != way[19]));
        }
    }
}
