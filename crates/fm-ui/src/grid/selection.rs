use fm_core::{GridSource, ItemId, SetId};

/// The chosen items of one set, kept by slot, so that sorting and listing do not change it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Selection {
    set: Option<SetId>,
    /// One bit for each slot.
    bits: Vec<u64>,
    count: usize,
    /// Where a range starts.
    anchor: Option<ItemId>,
}

impl Selection {
    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn contains(&self, item: ItemId) -> bool {
        let word = self.bits.get(item.slot as usize / 64);
        self.set == Some(item.set) && word.is_some_and(|word| word >> (item.slot % 64) & 1 == 1)
    }

    pub fn items(&self) -> impl Iterator<Item = ItemId> + '_ {
        let set = self.set.unwrap_or(SetId(0));
        let words = (0u32..).zip(&self.bits).filter(|(_, word)| **word != 0);
        words.flat_map(move |(index, word)| {
            let bits = (0..64).filter(move |bit| word >> bit & 1 == 1);
            bits.map(move |bit| ItemId {
                set,
                slot: index * 64 + bit,
            })
        })
    }

    pub fn clear(&mut self) {
        self.bits.clear();
        self.count = 0;
    }

    pub fn add(&mut self, item: ItemId) {
        if self.set != Some(item.set) {
            self.clear();
            self.set = Some(item.set);
        }
        let word = item.slot as usize / 64;
        if self.bits.len() <= word {
            self.bits.resize(word + 1, 0);
        }
        if !self.contains(item) {
            self.bits[word] |= 1 << (item.slot % 64);
            self.count += 1;
        }
    }

    /// Chooses this item and no other.
    pub fn only(&mut self, item: ItemId) {
        self.clear();
        self.add(item);
        self.anchor = Some(item);
    }

    pub fn toggle(&mut self, item: ItemId) {
        self.anchor = Some(item);
        if self.contains(item) {
            self.bits[item.slot as usize / 64] &= !(1 << (item.slot % 64));
            self.count -= 1;
        } else {
            self.add(item);
        }
    }

    /// Chooses everything from the last single choice to `to`, in display order. The start stays,
    /// so that the next range can go the other way.
    pub fn extend_to(&mut self, source: &dyn GridSource, to: usize) {
        let anchor = self.anchor.and_then(|item| source.index_of(item));
        let from = anchor.unwrap_or(to);
        self.clear();
        for index in from.min(to)..=from.max(to) {
            if let Some(item) = source.item_at(index) {
                self.add(item);
            }
        }
        self.anchor = source.item_at(from);
    }

    pub fn all(&mut self, source: &dyn GridSource) {
        self.clear();
        for item in (0..source.len()).filter_map(|index| source.item_at(index)) {
            self.add(item);
        }
    }

    /// Drops what is not in the set any more.
    pub fn retain(&mut self, source: &dyn GridSource) {
        let anchor = self.anchor;
        let gone: Vec<_> = self
            .items()
            .filter(|item| source.index_of(*item).is_none())
            .collect();
        for item in gone {
            self.toggle(item);
        }
        self.anchor = anchor.filter(|item| source.index_of(*item).is_some());
    }
}
