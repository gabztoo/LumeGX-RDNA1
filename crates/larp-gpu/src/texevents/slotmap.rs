//! What the registry knows of a title slot, by its handle (and which slots show a texture, by its
//! address), in a flat table, or
//! an ordered tree with `LARP_SLOT_BOOKS=0`. Nothing asks for the slots in order: a tree of tens of thousands
//! costs a walk through four or five places of memory that no cache holds, at every look, and the
//! drain looks a dozen times for each slot it makes.

use crate::host::FastMap;
use std::collections::BTreeMap;

/// What holds where `LARP_SLOT_BOOKS` is not set.
const DEFAULT: bool = true;

/// Whether the books of the slots are the short ones: these tables, and `crate::freedtex`'s note of
/// the last slot kept with the texture.
pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = larp_core::switch::on_or("LARP_SLOT_BOOKS", DEFAULT);
        if on {
            tracing::info!("streamed textures' slots: the short books (LARP_SLOT_BOOKS=0 turns them off)");
        }
        on
    })
}

#[cfg(test)]
#[test]
fn the_short_books_are_the_default() {
    assert!(DEFAULT, "on, as the table of the switches says");
}

#[cfg(test)]
thread_local! {
    /// Slots this thread left as they were (`super::Making::same_view`).
    pub(crate) static LEFT: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

pub(super) enum SlotMap<V> {
    Tree(BTreeMap<u64, V>),
    Flat(FastMap<u64, V>),
}

impl<V> Default for SlotMap<V> {
    fn default() -> Self {
        SlotMap::new(on())
    }
}

impl<V> SlotMap<V> {
    fn new(flat: bool) -> Self {
        if flat { SlotMap::Flat(FastMap::default()) } else { SlotMap::Tree(BTreeMap::new()) }
    }

    /// Room for `count`, so that a flat table does not move while the title waits.
    pub(super) fn with_room(mut self, count: usize) -> Self {
        if let SlotMap::Flat(m) = &mut self {
            m.reserve(count);
        }
        self
    }

    pub(super) fn get(&self, slot: &u64) -> Option<&V> {
        match self {
            SlotMap::Tree(m) => m.get(slot),
            SlotMap::Flat(m) => m.get(slot),
        }
    }

    pub(super) fn get_mut(&mut self, slot: &u64) -> Option<&mut V> {
        match self {
            SlotMap::Tree(m) => m.get_mut(slot),
            SlotMap::Flat(m) => m.get_mut(slot),
        }
    }

    pub(super) fn or_default(&mut self, slot: u64) -> &mut V
    where
        V: Default,
    {
        match self {
            SlotMap::Tree(m) => m.entry(slot).or_default(),
            SlotMap::Flat(m) => m.entry(slot).or_default(),
        }
    }

    pub(super) fn contains_key(&self, slot: &u64) -> bool {
        self.get(slot).is_some()
    }

    pub(super) fn insert(&mut self, slot: u64, value: V) -> Option<V> {
        match self {
            SlotMap::Tree(m) => m.insert(slot, value),
            SlotMap::Flat(m) => m.insert(slot, value),
        }
    }

    pub(super) fn remove(&mut self, slot: &u64) -> Option<V> {
        match self {
            SlotMap::Tree(m) => m.remove(slot),
            SlotMap::Flat(m) => m.remove(slot),
        }
    }

    pub(super) fn len(&self) -> usize {
        match self {
            SlotMap::Tree(m) => m.len(),
            SlotMap::Flat(m) => m.len(),
        }
    }
}
