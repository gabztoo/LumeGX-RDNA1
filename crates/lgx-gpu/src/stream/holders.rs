//! The holder map: which title view slots hold a view of which handle.
//!
//! A title view of a handle is written into a 32-byte slot of one of the title's descriptor heaps, and the card reads
//! the words there in place. When the handle's texture changes (a show) or the handle is released, every slot that
//! holds a view of it must be rewritten: this map finds them.
//!
//! **Fed by** (1) our publish of a view at a handle ([`Holders::set`]); (2) a write of anything else into a slot
//! ([`Holders::forget`]: the slot no longer holds a handle's view); (3) descriptor copies, which move slot bytes
//! position-free (`desc/create.rs` `copy`, `copy_simple`; [`Holders::carry`]).
//!
//! A copy of slot words by memcpy, outside the device copy calls, is not seen here. It shows as a miss: a show finds
//! the slot's words differ from what we wrote ([`MISSES`], [`Holders::of`] is checked against the memory by the
//! caller).
//!
//! **The rule that keeps it true:** a slot's entry and its bytes change together, under the registry lock (`views.rs`)
//! of the shard of every handle concerned ([`Holders::shard_of`]): the one the slot holds, and the one it will hold.
//! A show or release has that lock too, so a copy or a write lies wholly before or after it. A slot that holds no
//! handle's view needs no lock.
//!
//! **Two maps, never nested.** `slots` (by slot address, 64 shards by Fibonacci hash) is the authority; `by_handle`
//! (64 shards by the handle's shard) is the index a show reads, and is only a hint: [`Holders::of`] keeps an entry
//! only if its slot still names the handle. No lock is held while taking another of this module, so there is no order
//! to keep; both are leaves under the views registry's shard lock (`views.rs`).
//!
//! No allocation on the common write path: with the map empty, [`Holders::shard_of`] is one atomic load.
//!
//! **Slots by number** ([`SlotTable`], `LGX_SLOT_TABLE=1`, off by default): nearly all slots are of the title's one big
//! view heap and hold no handle's view, and with the map each of them costs a lock and a hash when it is written. The
//! table has one word a slot of that heap, 0 for those: one load. The others name a node, chained with those of the
//! same handle. Slots of other heaps stay in the map.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Acquire, Ordering::Relaxed, Ordering::Release};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC};

use super::locked;

/// What a title asked of a view at a handle (the shader resource view description).
pub type Want = D3D12_SHADER_RESOURCE_VIEW_DESC;

/// Slots a show found no longer holding what we wrote (the title wrote them by a path we do not see: U3).
pub static MISSES: AtomicU64 = AtomicU64::new(0);

pub(super) const SHARDS: usize = 64;
/// Bytes of a view slot.
pub const SLOT: u64 = 32;
/// Slots of a descriptor copy handled in one pass (a stack array of that many holders).
const CHUNK: usize = 32;

/// A slot's view of a handle: the words we wrote, and what is needed to write it again for another texture.
#[derive(Clone, Copy)]
pub struct Holder {
    pub handle: u64,
    pub words: [u8; 32],
    pub want: Want,
    /// The title texture's description (a placeholder is shaped by it).
    pub resource: D3D12_RESOURCE_DESC,
}

/// The shard of a handle, here and in the views registry.
pub(super) fn fib(x: u64) -> usize {
    (x.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 58) as usize
}

fn slot_shard(at: u64) -> usize {
    // Slots are 32-byte aligned: the low five bits carry nothing.
    fib(at >> 5)
}

/// The passes of a copy of `count` slots, as (first slot, slots), in a memmove's order: from the end when the
/// destination begins inside the source.
pub(super) fn passes(dst: u64, src: u64, count: u64, stride: u64) -> impl Iterator<Item = (u64, u64)> {
    let backward = dst > src && dst < src + count * stride;
    let each = CHUNK as u64;
    (0..count.div_ceil(each)).map(move |i| {
        let n = (count - i * each).min(each);
        (if backward { count - i * each - n } else { i * each }, n)
    })
}

/// Bits of a node's place in its shard in a slot's word; the shard is above them.
const PLACE_BITS: u32 = 26;

/// A slot of the table that holds a handle's view, between its neighbours in the handle's chain.
#[derive(Clone, Copy)]
struct Node {
    at: u64,
    holder: Holder,
    /// Places in the same shard; 0: none.
    next: u32,
    prev: u32,
}

/// The nodes of the handles of one shard. Places count from 1. There are never more nodes than the shard's handles have
/// had slots at one time.
#[derive(Default)]
struct Chains {
    nodes: Vec<Node>,
    free: Vec<u32>,
    /// The first node of a handle.
    first: HashMap<u64, u32>,
}

impl Chains {
    fn node(&mut self, place: u32) -> &mut Node {
        &mut self.nodes[place as usize - 1]
    }

    fn link(&mut self, at: u64, holder: Holder) -> u32 {
        let next = self.first.get(&holder.handle).copied().unwrap_or(0);
        let node = Node { at, holder, next, prev: 0 };
        let place = match self.free.pop() {
            Some(place) => {
                *self.node(place) = node;
                place
            }
            None => {
                self.nodes.push(node);
                self.nodes.len() as u32
            }
        };
        if next != 0 {
            self.node(next).prev = place;
        }
        self.first.insert(holder.handle, place);
        place
    }

    fn unlink(&mut self, place: u32) {
        let Node { holder, next, prev, .. } = *self.node(place);
        if next != 0 {
            self.node(next).prev = prev;
        }
        if prev != 0 {
            self.node(prev).next = next;
        } else if next != 0 {
            self.first.insert(holder.handle, next);
        } else {
            self.first.remove(&holder.handle);
        }
        self.free.push(place);
    }
}

/// The slots of the title's big view heap by number (module doc). A slot's word changes only with its node, under
/// the lock of the node's shard.
struct SlotTable {
    first: u64,
    /// 0: no handle's view. Else the node: its shard, then its place.
    slots: Box<[AtomicU32]>,
    shards: Box<[Mutex<Chains>]>,
}

impl SlotTable {
    fn new(first: u64, count: u32) -> SlotTable {
        SlotTable { first, slots: (0..count).map(|_| AtomicU32::new(0)).collect(), shards: (0..SHARDS).map(|_| Mutex::default()).collect() }
    }

    /// The word of slot `at`, if it is one of the heap's.
    fn word(&self, at: u64) -> Option<&AtomicU32> {
        let off = at.checked_sub(self.first).filter(|off| off.is_multiple_of(SLOT))?;
        self.slots.get((off / SLOT) as usize)
    }

    /// Runs `f` on the node of the slot `word` is of, if it has one, under its shard's lock.
    fn with<R>(&self, word: &AtomicU32, f: impl FnOnce(&mut Chains, u32) -> R) -> Option<R> {
        loop {
            let w = word.load(Acquire);
            if w == 0 {
                return None;
            }
            let mut chains = locked(&self.shards[(w >> PLACE_BITS) as usize]);
            // (Without the registry's lock another thread may have changed it before this one was there.)
            if word.load(Acquire) == w {
                return Some(f(&mut chains, w & ((1 << PLACE_BITS) - 1)));
            }
        }
    }

    /// Takes the slot out of its handle's chain; whether it was in one.
    fn remove(&self, word: &AtomicU32) -> bool {
        self.with(word, |chains, place| {
            chains.unlink(place);
            word.store(0, Release);
        })
        .is_some()
    }

    /// Puts `holder` at `at`; whether the slot held none before.
    fn set(&self, word: &AtomicU32, at: u64, holder: Holder) -> bool {
        let kept = self.with(word, |chains, place| {
            let node = chains.node(place);
            let same = node.holder.handle == holder.handle;
            if same {
                node.holder = holder;
            }
            same
        });
        if kept == Some(true) {
            return false;
        }
        let held = self.remove(word);
        let shard = fib(holder.handle);
        let mut chains = locked(&self.shards[shard]);
        word.store((shard as u32) << PLACE_BITS | chains.link(at, holder), Release);
        !held
    }

    /// The slots of `handle`'s chain.
    fn of(&self, handle: u64) -> Vec<(u64, Holder)> {
        let mut chains = locked(&self.shards[fib(handle)]);
        let mut place = chains.first.get(&handle).copied().unwrap_or(0);
        let mut slots = Vec::new();
        while place != 0 {
            let node = chains.node(place);
            slots.push((node.at, node.holder));
            place = node.next;
        }
        slots
    }
}

pub struct Holders {
    /// The title's big view heap, once it is made and `LGX_SLOT_TABLE` is on.
    table: OnceLock<SlotTable>,
    slots: Box<[Mutex<HashMap<u64, Holder>>]>,
    by_handle: Box<[Mutex<HashMap<u64, Vec<u64>>>]>,
    count: AtomicUsize,
}

impl Default for Holders {
    fn default() -> Self {
        Self::new()
    }
}

impl Holders {
    pub fn new() -> Holders {
        Holders {
            table: OnceLock::new(),
            slots: (0..SHARDS).map(|_| Mutex::default()).collect(),
            by_handle: (0..SHARDS).map(|_| Mutex::default()).collect(),
            count: AtomicUsize::new(0),
        }
    }

    /// Keeps the `count` slots from `first` on by number from here on: once, before any of them holds a handle's view.
    pub fn number(&self, first: u64, count: u32) {
        if !self.is_empty() || count >= 1 << PLACE_BITS || self.table.set(SlotTable::new(first, count)).is_err() {
            crate::obj::once!(warn, first = format_args!("{first:#x}"), count, "lgx stream: a view heap whose slots are not kept by number");
            return;
        }
        tracing::info!(first = format_args!("{first:#x}"), count, "lgx stream: the slots of the title's view heap are kept by number");
    }

    /// The table and the slot's word in it, if `at` is one of its slots.
    fn numbered(&self, at: u64) -> Option<(&SlotTable, &AtomicU32)> {
        let table = self.table.get()?;
        Some((table, table.word(at)?))
    }

    /// Slots held.
    pub fn len(&self) -> usize {
        self.count.load(Relaxed)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn index_add(&self, handle: u64, at: u64) {
        locked(&self.by_handle[fib(handle)]).entry(handle).or_default().push(at);
    }

    fn index_remove(&self, handle: u64, at: u64) {
        let mut shard = locked(&self.by_handle[fib(handle)]);
        if let Some(list) = shard.get_mut(&handle) {
            if let Some(i) = list.iter().position(|&a| a == at) {
                list.swap_remove(i);
            }
            if list.is_empty() {
                shard.remove(&handle);
            }
        }
    }

    /// Slot `at` now holds `holder` (a new entry, or the entry replaced).
    pub fn set(&self, at: u64, holder: Holder) {
        if let Some((table, word)) = self.numbered(at) {
            self.count.fetch_add(usize::from(table.set(word, at, holder)), Relaxed);
            return;
        }
        let old = locked(&self.slots[slot_shard(at)]).insert(at, holder);
        match old {
            None => {
                self.count.fetch_add(1, Relaxed);
                self.index_add(holder.handle, at);
            }
            Some(o) if o.handle != holder.handle => {
                self.index_remove(o.handle, at);
                self.index_add(holder.handle, at);
            }
            Some(_) => {}
        }
    }

    /// Something other than a handle's view was written into `at`.
    pub fn forget(&self, at: u64) {
        if let Some((table, word)) = self.numbered(at) {
            self.count.fetch_sub(usize::from(table.remove(word)), Relaxed);
            return;
        }
        if self.is_empty() {
            return;
        }
        if let Some(o) = locked(&self.slots[slot_shard(at)]).remove(&at) {
            self.count.fetch_sub(1, Relaxed);
            self.index_remove(o.handle, at);
        }
    }

    /// `at` holds `handle`'s view no more (a show or release found it overwritten, or put a placeholder in).
    pub fn drop_slot(&self, at: u64, handle: u64) {
        if self.numbered(at).is_some() {
            if self.get(at).is_some_and(|h| h.handle == handle) {
                self.forget(at);
            }
            return;
        }
        let mut shard = locked(&self.slots[slot_shard(at)]);
        if shard.get(&at).is_some_and(|h| h.handle == handle) {
            shard.remove(&at);
            drop(shard);
            self.count.fetch_sub(1, Relaxed);
            self.index_remove(handle, at);
        }
    }

    /// The shard of the handle whose view slot `at` holds, if it holds one.
    pub fn shard_of(&self, at: u64) -> Option<usize> {
        if let Some((_, word)) = self.numbered(at) {
            let w = word.load(Acquire);
            return (w != 0).then_some((w >> PLACE_BITS) as usize);
        }
        if self.is_empty() {
            return None;
        }
        locked(&self.slots[slot_shard(at)]).get(&at).map(|h| fib(h.handle))
    }

    /// The slot's entry, if it holds a view of a handle.
    pub fn get(&self, at: u64) -> Option<Holder> {
        if let Some((table, word)) = self.numbered(at) {
            return table.with(word, |chains, place| chains.node(place).holder);
        }
        locked(&self.slots[slot_shard(at)]).get(&at).copied()
    }

    /// The slots that hold a view of `handle` (each entry of the map checked against the slot: its index is a hint).
    pub fn of(&self, handle: u64) -> Vec<(u64, Holder)> {
        let ats: Vec<u64> = locked(&self.by_handle[fib(handle)]).get(&handle).cloned().unwrap_or_default();
        let mut slots = self.table.get().map(|t| t.of(handle)).unwrap_or_default();
        slots.extend(ats.into_iter().filter_map(|at| self.get(at).filter(|h| h.handle == handle).map(|h| (at, h))));
        slots
    }

    /// The slot holds `words` now (a show rewrote it), if it still holds a view of `handle`.
    pub fn rewritten(&self, at: u64, handle: u64, words: [u8; 32]) {
        if let Some((table, word)) = self.numbered(at) {
            table.with(word, |chains, place| {
                let holder = &mut chains.node(place).holder;
                if holder.handle == handle {
                    holder.words = words;
                }
            });
            return;
        }
        if let Some(h) = locked(&self.slots[slot_shard(at)]).get_mut(&at).filter(|h| h.handle == handle) {
            h.words = words;
        }
    }

    /// A descriptor copy of `count` slots, `stride` bytes apart, from `src` to `dst` (the bytes move as they are):
    /// each destination slot holds what its source held, or nothing if its source held nothing of ours. Ranges may
    /// overlap (memmove): as a memmove, from the end when the destination is after the source.
    pub fn carry(&self, dst: u64, src: u64, count: u64, stride: u64) {
        if self.is_empty() || stride == 0 {
            return;
        }
        for (from, take) in passes(dst, src, count, stride) {
            let mut held: [Option<Holder>; CHUNK] = [None; CHUNK];
            for (i, h) in held.iter_mut().enumerate().take(take as usize) {
                *h = self.get(src + (from + i as u64) * stride);
            }
            for (i, h) in held.iter().enumerate().take(take as usize) {
                let at = dst + (from + i as u64) * stride;
                match h {
                    Some(h) => self.set(at, *h),
                    None => self.forget(at),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn holder(handle: u64, tag: u8) -> Holder {
        Holder { handle, words: [tag; 32], want: Want::default(), resource: D3D12_RESOURCE_DESC::default() }
    }

    fn handles_of(h: &Holders, handle: u64) -> Vec<u64> {
        let mut v: Vec<u64> = h.of(handle).into_iter().map(|(at, _)| at).collect();
        v.sort_unstable();
        v
    }

    /// Each of these runs over the map, and over a table that has nearly all the slots they use.
    macro_rules! over_both {
        ($($name:ident)+) => {
            mod in_the_map {
                $(#[test] fn $name() { super::$name(super::Holders::new()) })+
            }
            mod by_number {
                $(#[test] fn $name() { super::$name(super::numbered()) })+
            }
        };
    }
    over_both! {
        a_published_view_is_found_by_its_handle_and_a_second_at_a_slot_replaces_the_first
        a_write_of_anything_else_into_a_slot_removes_its_entry
        a_descriptor_copy_carries_the_sources_entries_and_clears_the_destinations_the_source_lacks
        an_overlapping_copy_goes_as_a_memmove
        the_index_is_a_hint_and_an_entry_that_moved_is_not_returned
        a_rewrite_changes_the_words_only_while_the_slot_holds_the_handle
    }

    fn numbered() -> Holders {
        let h = Holders::new();
        h.number(0x1000, 0x1000);
        h
    }

    /// A slot between two others of its handle goes: the chain holds, its node is used again, and slots outside the heap
    /// or between two slots are the map's.
    #[test]
    fn the_table_keeps_a_chain_a_handle_and_the_map_the_other_heaps() {
        let h = numbered();
        for i in 0..3 {
            h.set(0x1000 + i * SLOT, holder(7, i as u8));
        }
        h.set(0x8000_0000, holder(7, 9));
        h.set(0x1010, holder(7, 8));
        assert_eq!(handles_of(&h, 7), vec![0x1000, 0x1010, 0x1020, 0x1040, 0x8000_0000]);
        assert_eq!(h.shard_of(0x1020), Some(fib(7)));
        h.forget(0x1020);
        assert_eq!(h.shard_of(0x1020), None);
        assert_eq!(handles_of(&h, 7), vec![0x1000, 0x1010, 0x1040, 0x8000_0000]);
        h.set(0x2000, holder(7, 5));
        let table = h.table.get().unwrap();
        assert_eq!(locked(&table.shards[fib(7)]).nodes.len(), 3, "the node let go is used again");
        assert_eq!(h.len(), 5);
        for at in [0x1000, 0x1010, 0x1040, 0x2000, 0x8000_0000] {
            h.drop_slot(at, 7);
        }
        assert!(h.is_empty() && h.of(7).is_empty());
    }

    fn a_published_view_is_found_by_its_handle_and_a_second_at_a_slot_replaces_the_first(h: Holders) {
        h.set(0x1000, holder(7, 1));
        h.set(0x1020, holder(7, 2));
        h.set(0x2000, holder(8, 3));
        assert_eq!(handles_of(&h, 7), vec![0x1000, 0x1020]);
        assert_eq!(handles_of(&h, 8), vec![0x2000]);
        assert_eq!(h.len(), 3);
        // The same slot, the same handle, other words: replaced, not added.
        h.set(0x1000, holder(7, 9));
        assert_eq!(h.len(), 3);
        assert_eq!(h.get(0x1000).map(|x| x.words[0]), Some(9));
        // The same slot for another handle: moves from the one to the other.
        h.set(0x1020, holder(8, 4));
        assert_eq!(handles_of(&h, 7), vec![0x1000]);
        assert_eq!(handles_of(&h, 8), vec![0x1020, 0x2000]);
        assert_eq!(h.len(), 3);
    }

    fn a_write_of_anything_else_into_a_slot_removes_its_entry(h: Holders) {
        h.set(0x1000, holder(7, 1));
        h.set(0x1020, holder(7, 1));
        h.forget(0x1000);
        assert_eq!(handles_of(&h, 7), vec![0x1020]);
        assert_eq!(h.len(), 1);
        h.forget(0x1000);
        h.forget(0x9999_0000);
        assert_eq!(h.len(), 1, "forgetting a slot with no entry changes nothing");
        h.forget(0x1020);
        assert!(h.is_empty() && h.of(7).is_empty());
    }

    fn a_descriptor_copy_carries_the_sources_entries_and_clears_the_destinations_the_source_lacks(h: Holders) {
        h.set(0x1000, holder(7, 1));
        h.set(0x1040, holder(8, 2)); // 0x1020 holds nothing of ours
        h.set(0x5020, holder(9, 3)); // the destination's middle slot held a handle's view: overwritten by the copy
        h.carry(0x5000, 0x1000, 3, 32);
        assert_eq!(h.get(0x5000).map(|x| x.handle), Some(7));
        assert_eq!(h.get(0x5020).map(|x| x.handle), None, "its source held nothing: the stale entry goes");
        assert_eq!(h.get(0x5040).map(|x| x.handle), Some(8));
        assert_eq!(handles_of(&h, 7), vec![0x1000, 0x5000], "the source keeps its own");
        assert!(h.of(9).is_empty());
    }

    fn an_overlapping_copy_goes_as_a_memmove(h: Holders) {
        for i in 0..40u64 {
            h.set(0x10000 + i * 32, holder(100 + i, i as u8));
        }
        // Forward by 5 slots over a range longer than a pass: 0..40 to 5..45.
        h.carry(0x10000 + 5 * 32, 0x10000, 40, 32);
        for i in 0..40u64 {
            assert_eq!(h.get(0x10000 + (i + 5) * 32).map(|x| x.handle), Some(100 + i), "slot {}", i + 5);
        }
        for i in 0..5u64 {
            assert_eq!(h.get(0x10000 + i * 32).map(|x| x.handle), Some(100 + i), "slots before the destination stay");
        }
        // And backward: 5..45 to 0..40.
        h.carry(0x10000, 0x10000 + 5 * 32, 40, 32);
        for i in 0..40u64 {
            assert_eq!(h.get(0x10000 + i * 32).map(|x| x.handle), Some(100 + i), "slot {i}");
        }
        assert_eq!(h.len(), 45);
    }

    fn the_index_is_a_hint_and_an_entry_that_moved_is_not_returned(h: Holders) {
        h.set(0x1000, holder(7, 1));
        // Another handle's view replaces it; the index of 7 must not name the slot.
        h.set(0x1000, holder(8, 2));
        assert!(h.of(7).is_empty());
        assert_eq!(handles_of(&h, 8), vec![0x1000]);
        h.drop_slot(0x1000, 7);
        assert_eq!(h.len(), 1, "a slot dropped for a handle that does not hold it stays");
        h.drop_slot(0x1000, 8);
        assert!(h.is_empty());
    }

    fn a_rewrite_changes_the_words_only_while_the_slot_holds_the_handle(h: Holders) {
        h.set(0x1000, holder(7, 1));
        h.rewritten(0x1000, 8, [5; 32]);
        assert_eq!(h.get(0x1000).map(|x| x.words[0]), Some(1));
        h.rewritten(0x1000, 7, [5; 32]);
        assert_eq!(h.get(0x1000).map(|x| x.words[0]), Some(5));
    }
}
