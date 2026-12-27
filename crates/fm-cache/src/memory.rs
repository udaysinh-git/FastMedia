//! Decoded pictures in main memory.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::Arc;

use fm_core::{Decoded, SurfaceKey};

const MIB: u64 = 1 << 20;

/// How much an entry is worth, best first. The caller knows the focus, the cache does not.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Standing {
    /// Never evicted, also when the cache is over its limit.
    Pinned,
    /// Steps away from the focus in the set on screen.
    Near(u32),
    /// Not in the set on screen.
    Other,
    /// Another copy exists, normally a texture.
    Spare,
}

/// Keeps decoded pictures up to a number of bytes. When room is needed, the entry with the worst
/// [`Standing`] goes first, and among equals the one that was used longest ago.
#[derive(Debug)]
pub struct DecodedCache {
    entries: HashMap<SurfaceKey, Entry>,
    used: u64,
    capacity: u64,
    squeezed: bool,
    clock: u64,
}

#[derive(Debug)]
struct Entry {
    picture: Arc<Decoded>,
    bytes: u64,
    standing: Standing,
    used_at: u64,
}

impl DecodedCache {
    pub fn new(capacity: u64) -> Self {
        Self {
            entries: HashMap::new(),
            used: 0,
            capacity,
            squeezed: false,
            clock: 0,
        }
    }

    /// Without the cut for low memory.
    pub fn capacity(&self) -> u64 {
        self.capacity
    }

    pub fn set_capacity(&mut self, bytes: u64) {
        self.capacity = bytes;
        self.evict();
    }

    /// What the entries may use now.
    pub fn limit(&self) -> u64 {
        if self.squeezed {
            self.capacity / 2
        } else {
            self.capacity
        }
    }

    pub fn used(&self) -> u64 {
        self.used
    }

    /// Halves the limit when less than 10% of the memory is free, until 20% are free again.
    pub fn check_pressure(&mut self, available: u64, total: u64) {
        let tenths = available.saturating_mul(10) / total.max(1);
        self.squeezed = tenths < if self.squeezed { 2 } else { 1 };
        self.evict();
    }

    /// Replaces an entry with the same key. The new entry can be the one that has to go, so it is
    /// not always there afterwards.
    pub fn insert(
        &mut self,
        key: SurfaceKey,
        picture: Arc<Decoded>,
        bytes: u64,
        standing: Standing,
    ) {
        self.remove(&key);
        self.clock += 1;
        self.used += bytes;
        let entry = Entry {
            picture,
            bytes,
            standing,
            used_at: self.clock,
        };
        self.entries.insert(key, entry);
        self.evict();
    }

    /// Counts as a use.
    pub fn get(&mut self, key: &SurfaceKey) -> Option<&Arc<Decoded>> {
        let entry = self.entries.get_mut(key)?;
        self.clock += 1;
        entry.used_at = self.clock;
        Some(&entry.picture)
    }

    /// Does not count as a use.
    pub fn peek(&self, key: &SurfaceKey) -> Option<&Arc<Decoded>> {
        self.entries.get(key).map(|entry| &entry.picture)
    }

    pub fn contains(&self, key: &SurfaceKey) -> bool {
        self.entries.contains_key(key)
    }

    pub fn remove(&mut self, key: &SurfaceKey) {
        if let Some(entry) = self.entries.remove(key) {
            self.used -= entry.bytes;
        }
    }

    /// Judges all entries again, for example after a new focus.
    pub fn rank(&mut self, standing: impl Fn(&SurfaceKey) -> Standing) {
        for (key, entry) in &mut self.entries {
            entry.standing = standing(key);
        }
        self.evict();
    }

    fn evict(&mut self) {
        while self.used > self.limit() {
            let worst = self
                .entries
                .iter()
                .filter(|(_, entry)| entry.standing != Standing::Pinned)
                .max_by_key(|(_, entry)| (entry.standing, Reverse(entry.used_at)));
            let Some((&key, _)) = worst else { return };
            self.remove(&key);
        }
    }
}

/// The default limit: a sixteenth of the memory, between 128 MiB and 1 GiB.
pub fn budget_for(total_memory: u64) -> u64 {
    (total_memory / 16).clamp(128 * MIB, 1024 * MIB)
}

/// Bytes that a decoded picture holds.
pub fn decoded_bytes(picture: &Decoded) -> u64 {
    let gain_map = picture.gain_map.as_ref().map(|map| &map.pixels);
    [Some(&picture.base), gain_map, picture.second_eye.as_ref()]
        .into_iter()
        .flatten()
        .map(|pixels| pixels.bytes().len() as u64)
        .sum()
}

#[cfg(test)]
mod tests {
    use fm_core::{
        Alpha, Orientation, PixelBuf, PixelFormat, Quality, Size, SourceKey, SurfaceStage,
    };

    use super::*;

    fn picture() -> Arc<Decoded> {
        let size = Size::new(2, 1);
        Arc::new(Decoded {
            base: Arc::new(PixelBuf::new(PixelFormat::Rgba8, size, Alpha::Opaque).unwrap()),
            gain_map: None,
            second_eye: None,
            orientation: Orientation::Normal,
            full_size: size,
            quality: Quality::Full,
        })
    }

    fn key(n: u8) -> SurfaceKey {
        SurfaceKey {
            source: SourceKey([n; 16]),
            page: 0,
            stage: SurfaceStage::Full,
        }
    }

    fn filled(standings: &[Standing]) -> DecodedCache {
        let mut cache = DecodedCache::new(10 * standings.len() as u64);
        for (n, standing) in (0..).zip(standings) {
            cache.insert(key(n), picture(), 10, *standing);
        }
        cache
    }

    fn left(cache: &DecodedCache) -> Vec<u8> {
        let mut left: Vec<u8> = cache.entries.keys().map(|key| key.source.0[0]).collect();
        left.sort_unstable();
        left
    }

    #[test]
    fn the_worst_standing_goes_first() {
        use Standing::{Near, Other, Pinned, Spare};
        let mut cache = filled(&[Near(1), Spare, Near(7), Other, Pinned]);
        for gone in [1, 3, 2, 0] {
            assert!(cache.contains(&key(gone)));
            cache.set_capacity(cache.capacity() - 10);
            assert!(!cache.contains(&key(gone)), "{gone}");
        }
        cache.set_capacity(0);
        assert_eq!(left(&cache), [4]);
        assert_eq!(cache.used(), 10);
    }

    #[test]
    fn equal_entries_go_by_their_last_use() {
        let mut cache = filled(&[Standing::Other; 3]);
        assert!(cache.get(&key(0)).is_some());
        assert!(cache.peek(&key(1)).is_some());
        cache.insert(key(9), picture(), 10, Standing::Other);
        assert_eq!(left(&cache), [0, 2, 9]);
    }

    #[test]
    fn an_entry_that_is_worth_less_than_all_others_does_not_stay() {
        let mut cache = filled(&[Standing::Near(1), Standing::Near(2)]);
        cache.insert(key(9), picture(), 10, Standing::Near(3));
        assert_eq!(left(&cache), [0, 1]);
        cache.insert(key(9), picture(), 1000, Standing::Pinned);
        assert_eq!(left(&cache), [9]);
    }

    #[test]
    fn a_new_focus_turns_the_order_around() {
        let mut cache = filled(&[Standing::Near(0), Standing::Near(1), Standing::Near(2)]);
        cache.rank(|key| Standing::Near(2 - u32::from(key.source.0[0])));
        cache.set_capacity(20);
        assert_eq!(left(&cache), [1, 2]);
    }

    #[test]
    fn replacing_an_entry_counts_its_bytes_once() {
        let mut cache = filled(&[Standing::Other; 2]);
        cache.insert(key(1), picture(), 4, Standing::Other);
        assert_eq!(cache.used(), 14);
        cache.remove(&key(1));
        cache.remove(&key(1));
        assert_eq!(cache.used(), 10);
    }

    #[test]
    fn low_memory_halves_the_limit_until_there_is_enough_again() {
        let mut cache = filled(&[Standing::Other; 4]);
        cache.check_pressure(10, 100);
        assert_eq!(cache.limit(), 40);
        cache.check_pressure(9, 100);
        assert_eq!((cache.limit(), cache.used()), (20, 20));
        cache.check_pressure(19, 100);
        assert_eq!(cache.limit(), 20);
        cache.check_pressure(20, 100);
        assert_eq!(cache.limit(), 40);
    }

    #[test]
    fn the_budget_follows_the_memory() {
        assert_eq!(budget_for(1 << 30), 128 * MIB);
        assert_eq!(budget_for(8 << 30), 512 * MIB);
        assert_eq!(budget_for(64 << 30), 1024 * MIB);
        assert_eq!(decoded_bytes(&picture()), 8);
    }
}
