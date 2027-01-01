//! The G slot as the layer's own address pool (results
//! the title names no graphics range, only
//! the 32-bit flag, so the layer reserves the G slot before the title runs
//! and places every 32-bit reservation inside it. 32-bit table bases then
//! resolve to the G window by construction.
//!
//! The slot is held as placeholders; a reservation is split out of one and
//! handed over (still a placeholder, or served at once when committed).

use std::collections::BTreeMap;

use super::MemError;
use super::sys::{coalesce_placeholders, free_placeholder, free_ranges, reserve_placeholder_at, split_placeholder};

/// A slot is 2 GiB of addresses.
const SLOT_SHIFT: u32 = 31;
const GRANULE: u64 = 64 << 10;

/// Never handed out at the start of the slot at 2 GiB: Windows' error codes (0x8000_4001, 0x8007_000E) read as
/// addresses fall there, so one used as a pointer faults instead of overwriting the title's view heap.
const ERROR_CODES: u64 = 1 << 20;

/// The G slot's free address space, as placeholders.
#[derive(Debug)]
pub struct GPool {
    base: u64,
    end: u64,
    /// Free placeholders, by start: their length.
    free: BTreeMap<u64, u64>,
    /// Ranges handed out, by start: their length.
    taken: BTreeMap<u64, u64>,
    /// The placeholder kept over [`ERROR_CODES`].
    guard: Option<u64>,
}

impl GPool {
    /// Reserves slot `slot`: the whole slot as one placeholder where it is
    /// free, else each free range in it.
    pub fn reserve(slot: u16) -> Result<Self, MemError> {
        let base = u64::from(slot) << SLOT_SHIFT;
        let end = base + (1 << SLOT_SHIFT);
        let mut free = BTreeMap::new();
        // (What the first process reserved in this one is a placeholder all the same: given up, and ours again.)
        if super::held::held() {
            free_placeholder(base);
        }
        match reserve_placeholder_at(base, end - base) {
            Ok(at) => {
                free.insert(at, end - base);
            }
            Err(whole) => {
                for (at, len) in free_ranges(base, end) {
                    if reserve_placeholder_at(at, len).is_ok() {
                        free.insert(at, len);
                    }
                }
                tracing::warn!(slot, error = %whole, ranges = free.len(), "lgx mem: G slot not free as a whole, its free ranges held");
                if free.is_empty() {
                    return Err(whole);
                }
            }
        }
        let mut pool = Self { base, end, free, taken: BTreeMap::new(), guard: None };
        if base == 0x8000_0000 && pool.free.contains_key(&base) {
            pool.guard = pool.take(ERROR_CODES, GRANULE);
        }
        Ok(pool)
    }

    /// Whether `va` is in the slot.
    pub fn contains(&self, va: u64) -> bool {
        (self.base..self.end).contains(&va)
    }

    /// Free bytes held.
    pub fn free_bytes(&self) -> u64 {
        self.free.values().sum()
    }

    /// A placeholder of exactly `len` bytes (rounded up to 64 KiB) at an
    /// `align`-aligned address in the slot, now the caller's.
    pub fn take(&mut self, len: u64, align: u64) -> Option<u64> {
        let len = len.checked_next_multiple_of(GRANULE)?;
        let align = align.max(GRANULE);
        let (start, size, at) =
            self.free.iter().map(|(&s, &l)| (s, l, s.next_multiple_of(align))).find(|&(s, l, a)| a + len <= s + l)?;
        if (at, len) != (start, size) && !split_placeholder(at, len) {
            tracing::warn!(at = format_args!("{at:#x}"), len, "lgx mem: G slot placeholder not split");
            return None;
        }
        self.free.remove(&start);
        if at > start {
            self.free.insert(start, at - start);
        }
        if at + len < start + size {
            self.free.insert(at + len, start + size - at - len);
        }
        self.taken.insert(at, len);
        Some(at)
    }

    /// Takes back a range [`GPool::take`] gave, which must be a placeholder
    /// of its whole length again; joins it with free neighbours.
    pub fn give(&mut self, at: u64) -> bool {
        let Some(len) = self.taken.remove(&at) else { return false };
        let (mut start, mut end) = (at, at + len);
        if let Some((&s, &l)) = self.free.range(..at).next_back()
            && s + l == at
        {
            start = s;
        }
        if let Some(&l) = self.free.get(&end) {
            end += l;
        }
        if (start, end) != (at, at + len) && coalesce_placeholders(start, end - start) {
            self.free.retain(|&s, _| !(start..end).contains(&s));
            self.free.insert(start, end - start);
        } else {
            self.free.insert(at, len);
        }
        true
    }
}

impl Drop for GPool {
    fn drop(&mut self) {
        // The free placeholders are ours; the ranges handed out are their owners'.
        for &at in self.free.keys().chain(&self.guard) {
            if !free_placeholder(at) {
                tracing::error!(at = format_args!("{at:#x}"), "lgx mem: G slot placeholder not freed");
            }
        }
    }
}
