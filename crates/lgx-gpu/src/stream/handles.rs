//! Handles: the 64-bit values the title stores where it stored a texture's address.
//!
//! Shape: bit 62 set; the slot index in bits 0-23; the generation in bits 24-39; every other bit 0. A value with any
//! other bit set is not a handle. Generation 0 names no record.
//!
//! Records live in [`Handles`]: 64 shards, shard = `handle & 63` (so shard `s` owns indices `s, s+64,...`, the limit
//! split evenly), each its own cache line and its own `Mutex`. Inside a shard a freed index goes to the back of a
//! FIFO and its generation moves on, never to 0; one released at its last generation is retired. An insert takes the
//! first shard with a free index from a rotating start, found by a 64-bit mask of shards with room, then sweeps all
//! shards.
//!
//! Lock order: one shard lock at a time; a record taken out by [`Handles::remove`] is the caller's and is dropped
//! after the lock (module `crate::stream`).

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use super::{Premise, locked};

/// Bit 62: the mark of a handle.
pub const HANDLE: u64 = 1 << 62;

const INDEX_BITS: u32 = 24;
const GENERATION_BITS: u32 = 16;
/// Bits that name a record: index and generation.
pub const RECORD_BITS: u32 = INDEX_BITS + GENERATION_BITS;
const RECORD_MASK: u64 = (1 << RECORD_BITS) - 1;
/// Handle indices: 2^24.
pub const INDICES: usize = 1 << INDEX_BITS;
/// Shards of the record table.
pub const SHARDS: usize = 64;

const _: () = assert!(RECORD_BITS < 62);

/// Whether bit 62 is set (the title's VA space is below 2^37, so no address has it).
pub const fn is_handle(value: u64) -> bool {
    value & HANDLE != 0
}

/// The handle of an index at a generation.
pub const fn handle_of(index: u32, generation: u16) -> u64 {
    HANDLE | (generation as u64) << INDEX_BITS | index as u64
}

/// The index and generation of `value`, if it has a handle's exact shape.
pub const fn parts(value: u64) -> Option<(u32, u16)> {
    if !is_handle(value) || value & !(HANDLE | RECORD_MASK) != 0 {
        return None;
    }
    Some(((value & (INDICES as u64 - 1)) as u32, (value >> INDEX_BITS) as u16))
}

/// The bits a view keeps of a handle (a placed view has 40 bits of address; the title's bit 62 is the 41st).
pub const fn to_record(value: u64) -> u64 {
    match parts(value) {
        Some(_) => value & RECORD_MASK,
        None => value & (INDICES as u64 - 1),
    }
}

/// The handle those bits name (other bits of the source are dropped).
pub const fn from_record(bits: u64) -> u64 {
    HANDLE | bits & RECORD_MASK
}

/// The shard that owns `handle`.
pub const fn shard_of(handle: u64) -> usize {
    handle as usize & (SHARDS - 1)
}

struct Slot<R> {
    generation: u16,
    record: Option<R>,
}

/// One shard's slots: indices `base, base+stride, ...` up to `limit` of them.
pub struct Slots<R> {
    slots: Vec<Slot<R>>,
    free: VecDeque<u32>,
    base: u32,
    stride: u32,
    limit: usize,
}

impl<R> Slots<R> {
    /// A shard of `stride` that owns `base`; at most `limit` slots, and never past the 2^24 indices.
    pub fn with_shard(base: u32, stride: u32, limit: usize) -> Self {
        debug_assert!(stride > 0 && base < stride);
        let max_index = INDICES - 1;
        let max_local = if base as usize > max_index { 0 } else { (max_index - base as usize) / stride as usize + 1 };
        Self { slots: Vec::new(), free: VecDeque::new(), base, stride, limit: limit.min(max_local) }
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    /// Whether an insert would find a slot (a freed one, or one never made).
    pub fn has_room(&self) -> bool {
        !self.free.is_empty() || self.slots.len() < self.limit
    }

    fn local(&self, index: u32) -> Option<usize> {
        let diff = index.checked_sub(self.base)?;
        (diff % self.stride == 0).then_some((diff / self.stride) as usize)
    }

    /// Stores `record`: the oldest freed index first, else a new one. The record comes back when all are in use.
    pub fn insert(&mut self, record: R) -> Result<u64, R> {
        let local = match self.free.pop_front() {
            Some(i) => i as usize,
            None if self.slots.len() < self.limit => {
                self.slots.push(Slot { generation: 1, record: None });
                self.slots.len() - 1
            }
            None => return Err(record),
        };
        let slot = &mut self.slots[local];
        slot.record = Some(record);
        Ok(handle_of(self.base + local as u32 * self.stride, slot.generation))
    }

    pub fn get(&mut self, handle: u64) -> Result<&mut R, Premise> {
        let (index, generation) = parts(handle).ok_or(Premise::Unknown)?;
        let local = self.local(index).ok_or(Premise::Unknown)?;
        let slot = self.slots.get_mut(local).ok_or(Premise::Unknown)?;
        if generation == 0 {
            return Err(Premise::Unknown);
        }
        if slot.generation != generation {
            return Err(Premise::Stale);
        }
        slot.record.as_mut().ok_or(Premise::Stale)
    }

    /// Takes the record out. Its index goes to the back of the FIFO at the next generation, or is retired at the last.
    pub fn remove(&mut self, handle: u64) -> Result<R, Premise> {
        self.get(handle)?;
        let (index, _) = parts(handle).ok_or(Premise::Unknown)?;
        let local = self.local(index).ok_or(Premise::Unknown)?;
        let slot = &mut self.slots[local];
        let record = slot.record.take().ok_or(Premise::Stale)?;
        if let Some(next) = slot.generation.checked_add(1) {
            slot.generation = next;
            self.free.push_back(local as u32);
        }
        Ok(record)
    }

    /// Each record alive.
    fn each(&self, f: &mut impl FnMut(&R)) {
        self.slots.iter().filter_map(|s| s.record.as_ref()).for_each(f);
    }

    #[cfg(test)]
    fn records(&self) -> usize {
        self.slots.iter().filter(|s| s.record.is_some()).count()
    }

    /// The generation of an index, and whether it waits in the free FIFO (tests).
    #[cfg(test)]
    fn state(&self, index: u32) -> Option<(u16, bool)> {
        let local = self.local(index)?;
        self.slots.get(local).map(|s| (s.generation, s.record.is_none() && self.free.contains(&(local as u32))))
    }
}

#[repr(align(64))]
struct Shard<R> {
    limit: usize,
    lock: Mutex<Slots<R>>,
}

/// The records of all handles, sharded.
pub struct Handles<R> {
    shards: [Shard<R>; SHARDS],
    next_shard: AtomicUsize,
    /// Bit `s`: shard `s` may have a free slot.
    room: AtomicU64,
}

impl<R> Handles<R> {
    /// A table of at most `limit` records (at most 2^24).
    pub fn with_limit(limit: usize) -> Self {
        let each = limit / SHARDS;
        let extra = limit % SHARDS;
        let mut room = 0u64;
        let shards: [Shard<R>; SHARDS] = std::array::from_fn(|s| {
            let slots = Slots::with_shard(s as u32, SHARDS as u32, each + usize::from(s < extra));
            let limit = slots.limit();
            Shard { limit, lock: Mutex::new(slots) }
        });
        for (s, shard) in shards.iter().enumerate() {
            if shard.limit > 0 {
                room |= 1 << s;
            }
        }
        Self { shards, next_shard: AtomicUsize::new(0), room: AtomicU64::new(room) }
    }

    /// All 2^24 indices.
    pub fn new() -> Self {
        Self::with_limit(INDICES)
    }

    fn try_in<X, F: FnOnce(u64, &mut R) -> X>(&self, s: usize, record: &mut Option<R>, f: &mut Option<F>) -> Option<X> {
        let mut slots = locked(&self.shards[s].lock);
        let out = match record.take() {
            Some(r) => match slots.insert(r) {
                Ok(h) => match f.take() {
                    Some(f) => slots.get(h).ok().map(|rec| f(h, rec)),
                    None => None,
                },
                Err(r) => {
                    *record = Some(r);
                    None
                }
            },
            None => None,
        };
        if !slots.has_room() {
            self.room.fetch_and(!(1u64 << s), Ordering::Release);
        }
        out
    }

    /// Stores `record` in the first shard with room from a rotating start: the mask's nearest set bit first,
    /// then a sweep of all shards. With every index in use the record comes back (the caller answers `HANDLE`).
    pub fn insert(&self, record: R) -> Result<u64, R> {
        self.insert_with(record, |h, _| h)
    }

    /// As [`Handles::insert`], and runs `f` on the stored record under its shard's lock, with its handle: for what
    /// must be queued in the order the record is born (an op that names the handle). `f` may take the ops lock
    /// (lock order: handle shard, then ops).
    pub fn insert_with<X>(&self, record: R, f: impl FnOnce(u64, &mut R) -> X) -> Result<X, R> {
        let mut slot = Some(record);
        let mut f = Some(f);
        let start = self.next_shard.fetch_add(1, Ordering::Relaxed) & (SHARDS - 1);
        let room = self.room.load(Ordering::Acquire);
        if room != 0 {
            let s = (start + room.rotate_right(start as u32).trailing_zeros() as usize) & (SHARDS - 1);
            if let Some(out) = self.try_in(s, &mut slot, &mut f) {
                return Ok(out);
            }
        }
        for offset in 0..SHARDS {
            let s = (start + offset) & (SHARDS - 1);
            if self.shards[s].limit == 0 {
                continue;
            }
            if let Some(out) = self.try_in(s, &mut slot, &mut f) {
                return Ok(out);
            }
        }
        match slot {
            Some(r) => Err(r),
            None => unreachable!("the record was stored or is still held"),
        }
    }

    /// Runs `f` on the record under its shard's lock. `f` must not take another shard's lock.
    pub fn with<T>(&self, handle: u64, f: impl FnOnce(&mut R) -> T) -> Result<T, Premise> {
        let mut slots = locked(&self.shards[shard_of(handle)].lock);
        slots.get(handle).map(f)
    }

    /// Takes the record out; the caller drops it after this returns, so after the lock.
    pub fn remove(&self, handle: u64) -> Result<R, Premise> {
        self.remove_with(handle, |_| ()).map(|(r, ())| r)
    }

    /// Runs `f` on the record and takes it out in one hold of its shard's lock. The record is the caller's, to drop
    /// after the lock.
    pub fn remove_with<X>(&self, handle: u64, f: impl FnOnce(&mut R) -> X) -> Result<(R, X), Premise> {
        let s = shard_of(handle);
        let mut slots = locked(&self.shards[s].lock);
        let x = f(slots.get(handle)?);
        let record = slots.remove(handle)?;
        if slots.has_room() {
            self.room.fetch_or(1u64 << s, Ordering::Release);
        }
        Ok((record, x))
    }

    /// The shard lock of `handle` (tests hold it to prove what does not wait on it).
    #[cfg(test)]
    pub(crate) fn shard(&self, handle: u64) -> &Mutex<Slots<R>> {
        &self.shards[shard_of(handle)].lock
    }

    /// Whether any shard is locked now (tests of what is dropped outside the locks).
    #[cfg(test)]
    pub(crate) fn any_locked(&self) -> bool {
        self.shards.iter().any(|s| s.lock.try_lock().is_err())
    }

    /// Calls `f` for each record alive, one shard at a time under its lock (the memory report's census: `f` must
    /// not take another lock of the model).
    pub fn each(&self, mut f: impl FnMut(&R)) {
        for s in self.shards.iter() {
            locked(&s.lock).each(&mut f);
        }
    }

    /// Records alive.
    #[cfg(test)]
    pub(crate) fn record_count(&self) -> usize {
        self.shards.iter().map(|s| locked(&s.lock).records()).sum()
    }

    #[cfg(test)]
    fn state(&self, handle: u64) -> Option<(u16, bool)> {
        let (index, _) = parts(handle)?;
        locked(&self.shards[shard_of(handle)].lock).state(index)
    }
}

impl<R> Default for Handles<R> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handle_has_its_shape_and_its_record_bits_name_it() {
        let h = handle_of(5, 7);
        assert!(is_handle(h));
        assert_eq!(parts(h), Some((5, 7)));
        assert_eq!(from_record(to_record(h)), h);
        assert!(to_record(h) < 1 << RECORD_BITS);
        let odd = h | 1 << 50;
        assert_eq!(parts(odd), None);
        assert_eq!(parts(from_record(to_record(odd))), Some((5, 0)));
        assert_eq!(parts(0x1234), None);
        assert!(!is_handle(0x1_2345_6000));
    }

    #[test]
    fn a_released_handle_is_stale_and_its_index_moves_to_a_new_generation() {
        let t = Handles::<u32>::new();
        let h = t.insert(10).unwrap();
        assert_eq!(t.with(h, |r| *r), Ok(10));
        assert_eq!(t.remove(h), Ok(10));
        assert_eq!(t.with(h, |r| *r), Err(Premise::Stale));
        assert_eq!(t.remove(h), Err(Premise::Stale));
        let (index, generation) = parts(h).unwrap();
        assert_eq!(t.state(h), Some((generation + 1, true)));
        assert_eq!(t.with(HANDLE | u64::from(index), |r| *r), Err(Premise::Unknown), "generation 0 names no record");
        assert_eq!(t.with(0x1234, |r| *r), Err(Premise::Unknown), "not of a handle's shape");
        let mut again = None;
        // The freed index waits at the back of its shard's FIFO; the shard's next insert takes it.
        for _ in 0..SHARDS * 2 {
            let n = t.insert(11).unwrap();
            if parts(n).unwrap().0 == index {
                again = Some(n);
                break;
            }
        }
        assert_eq!(parts(again.expect("the index comes round")), Some((index, generation + 1)));
    }

    #[test]
    fn with_every_index_in_use_the_handle_names_no_record() {
        let t = Handles::<u32>::with_limit(2);
        let a = t.insert(1).unwrap();
        let _b = t.insert(2).unwrap();
        assert_eq!(t.insert(3), Err(3), "the record comes back; the caller answers HANDLE");
        assert_eq!(t.remove(a), Ok(1));
        assert!(t.insert(4).is_ok());
    }

    #[test]
    fn an_index_at_its_last_generation_is_retired() {
        let t = Handles::<u32>::with_limit(1);
        let first = t.insert(0).unwrap();
        assert_eq!(parts(first), Some((0, 1)));
        t.remove(first).unwrap();
        let mut last = first;
        for _ in 1..u16::MAX {
            last = t.insert(0).unwrap();
            t.remove(last).unwrap();
        }
        assert_eq!(parts(last), Some((0, u16::MAX)));
        assert_eq!(t.insert(9), Err(9), "the index is retired, not reused");
        assert_eq!(t.with(first, |r| *r), Err(Premise::Stale), "the first handle stays stale");
        assert_eq!(t.with(last, |r| *r), Err(Premise::Stale));
    }

    #[test]
    fn shards_own_their_indices_and_split_the_limit() {
        let t = Handles::<u8>::with_limit(SHARDS + 3);
        let mut seen = [0usize; SHARDS];
        for _ in 0..SHARDS + 3 {
            let h = t.insert(0).unwrap();
            let (index, _) = parts(h).unwrap();
            assert_eq!(index as usize % SHARDS, shard_of(h));
            seen[shard_of(h)] += 1;
        }
        assert!(seen.iter().all(|&n| n == 1 || n == 2));
        assert_eq!(seen.iter().filter(|&&n| n == 2).count(), 3);
        assert!(t.insert(0).is_err());
    }

    #[test]
    fn an_insert_finds_the_one_shard_with_room() {
        let t = Handles::<u8>::with_limit(SHARDS);
        let hs: Vec<u64> = (0..SHARDS).map(|_| t.insert(0).unwrap()).collect();
        assert!(t.insert(0).is_err());
        let gone = hs[37];
        t.remove(gone).unwrap();
        let back = t.insert(1).unwrap();
        assert_eq!(shard_of(back), shard_of(gone));
        assert_eq!(parts(back).unwrap().0, parts(gone).unwrap().0);
    }

    #[test]
    fn what_a_removed_record_holds_is_dropped_by_the_caller_after_the_lock() {
        let t: Handles<std::sync::Arc<()>> = Handles::new();
        let r = std::sync::Arc::new(());
        let h = t.insert(r.clone()).unwrap();
        let taken = t.remove(h).unwrap();
        assert_eq!(std::sync::Arc::strong_count(&r), 2, "the record is the caller's");
        drop(taken);
        assert_eq!(std::sync::Arc::strong_count(&r), 1);
    }

    #[test]
    fn eight_threads_hand_out_and_release_their_own_handles() {
        let t = std::sync::Arc::new(Handles::<u64>::new());
        let workers: Vec<_> = (0..8u64)
            .map(|w| {
                let t = t.clone();
                std::thread::spawn(move || {
                    for i in 0..2000u64 {
                        let v = w << 32 | i;
                        let h = t.insert(v).unwrap();
                        assert_eq!(t.with(h, |r| *r), Ok(v));
                        assert_eq!(t.remove(h), Ok(v));
                    }
                })
            })
            .collect();
        for w in workers {
            w.join().unwrap();
        }
    }
}
