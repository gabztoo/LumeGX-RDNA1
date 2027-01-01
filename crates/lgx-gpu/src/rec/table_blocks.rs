//! Memory for the tables draws and dispatches hand to programs by a 32-bit address (vertex buffers, root arguments kept
//! in memory): title memory below 4 GiB, which the CPU writes and the card reads in place. An allocator holds the blocks
//! its lists write tables into, and gives them back at its `Reset`, once the card is past them: a table is never
//! written over while a submission may still read it.
//!
//! The native recorder's tables hold descriptors. Translated programs take those not by the address but through the card's
//! view of the heaps, which has the title's own heaps alone: each chunk is shown there too, or they would find none.

use std::sync::{Mutex, MutexGuard};
use std::sync::atomic::{AtomicU64, Ordering};

/// Bytes of one table, and of a block of them.
pub const TABLE: u64 = 1024;
const BLOCK: u64 = 64 * TABLE;
/// The most bytes of a table of another length ([`Tables::bytes`]), and what it lies on: a line of the processor's cache.
pub const MOST: u64 = BLOCK;
const LINE: u64 = 64;
/// Title memory is taken this much at a time. It is never returned: it stays at the most ever in use at once.
const CHUNK: u64 = 4 << 20;

/// The blocks no allocator holds.
pub struct Free {
    blocks: Mutex<Vec<u64>>,
    /// The first chunk's address (0: none yet), and the chunks taken.
    first: AtomicU64,
    chunks: AtomicU64,
}

/// The run's.
pub static FREE: Free = Free::new();

impl Free {
    const fn new() -> Free {
        Free { blocks: Mutex::new(Vec::new()), first: AtomicU64::new(0), chunks: AtomicU64::new(0) }
    }

    fn blocks(&self) -> MutexGuard<'_, Vec<u64>> {
        self.blocks.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A block; `more` finds the memory of a new chunk (outside the lock: it calls the driver. Two threads here at once
    /// make a chunk each, which is no harm).
    fn take(&self, more: impl FnOnce() -> Option<u64>) -> Option<u64> {
        let free = self.blocks().pop();
        free.or_else(|| self.add(more()?).pop())
    }

    /// The chunk at `at` is free. The free blocks, still locked: its adder takes one first.
    fn add(&self, at: u64) -> MutexGuard<'_, Vec<u64>> {
        let _ = self.first.compare_exchange(0, at, Ordering::Release, Ordering::Relaxed);
        self.chunks.fetch_add(1, Ordering::Relaxed);
        let mut blocks = self.blocks();
        blocks.extend((0..CHUNK / BLOCK).rev().map(|k| at + k * BLOCK));
        blocks
    }

    /// The first chunk's address, once there is one.
    pub fn first(&self) -> Option<u64> {
        Some(self.first.load(Ordering::Acquire)).filter(|&at| at != 0)
    }

    /// Tables go to the chunk at `at` (memory put back from a kept submission).
    #[cfg(test)]
    pub fn only(&self, at: u64) {
        self.blocks().clear();
        drop(self.add(at));
    }
}

/// The blocks of one allocator, and the bytes used of the last one.
#[derive(Default)]
pub struct Tables {
    blocks: Vec<u64>,
    used: u64,
}

impl Tables {
    /// A fresh table's address; `None` without memory for one.
    pub fn table(&mut self) -> Option<u64> {
        self.of(&FREE, TABLE, TABLE, Self::more)
    }

    /// The address of `len` fresh bytes; `None` without memory for them, or for more than [`MOST`].
    pub fn bytes(&mut self, len: u64) -> Option<u64> {
        self.of(&FREE, len, LINE, Self::more)
    }

    /// The memory of a new chunk.
    fn more() -> Option<u64> {
        let at = match crate::mem::ring::tables(CHUNK) {
            Some(at) => Ok(at),
            None => crate::mem::title().reserve_served(CHUNK, crate::mem::Class::Graphics32, 0, 0, 0),
        };
        if let Ok(at) = at {
            Self::show(at);
        }
        let chunks = FREE.chunks.load(Ordering::Relaxed) + 1;
        match &at {
            Ok(_) if chunks.is_power_of_two() => tracing::info!(mib = chunks * CHUNK >> 20, "lgx: memory for draw tables"),
            Ok(_) => {}
            Err(e) => crate::obj::once!(error, error = %e, "lgx: no memory for draw tables"),
        }
        at.ok()
    }

    /// Programs find the descriptors of tables in the chunk at `at`.
    fn show(at: u64) {
        let Some(host) = crate::pso::spirv::on().then(crate::host::vk).flatten() else { return };
        if let Err(e) = host.memory.show(at, CHUNK) {
            crate::obj::once!(error, error = %e, "lgx: the card's programs cannot take descriptors from draw tables");
        }
    }

    /// `len` bytes on `on`, of the last block or else of another one.
    fn of(&mut self, free: &Free, len: u64, on: u64, more: impl FnOnce() -> Option<u64>) -> Option<u64> {
        if len > MOST {
            return None;
        }
        let mut from = self.used.next_multiple_of(on);
        if self.blocks.is_empty() || from + len > BLOCK {
            self.blocks.push(free.take(more)?);
            from = 0;
        }
        self.used = from + len;
        self.blocks.last().map(|b| b + from)
    }

    /// Gives every block back: the card is past the tables in them.
    pub fn give_back(&mut self) {
        self.give_back_to(&FREE);
    }

    fn give_back_to(&mut self, free: &Free) {
        if !self.blocks.is_empty() {
            free.blocks().append(&mut self.blocks);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// More tables than the 65,536 a ring of 64 MiB had, none given back: no two share an address. Those of an
    /// allocator that starts over are used again, and nothing more is taken for them.
    #[test]
    fn tables_in_flight_never_share_memory() {
        const EACH: usize = 50_000;
        let free = Free::new();
        let mut chunks = 0;
        let mut table = |of: &mut Tables| {
            of.of(&free, TABLE, TABLE, || {
                chunks += 1;
                Some(chunks * CHUNK)
            })
            .unwrap()
        };
        let (mut a, mut b) = (Tables::default(), Tables::default());
        let mut held = HashSet::new();
        for _ in 0..EACH {
            assert!(held.insert(table(&mut a)) && held.insert(table(&mut b)));
        }
        assert!(held.iter().all(|at| at % TABLE == 0));
        let of_a: HashSet<u64> = a.blocks.iter().copied().collect();
        a.give_back_to(&free);
        let of_b: HashSet<u64> = b.blocks.iter().copied().collect();
        for _ in 0..EACH {
            // (By the block: the last one was not used to its end.)
            let block = table(&mut a) / BLOCK * BLOCK;
            assert!(of_a.contains(&block), "memory of the last round");
            assert!(!of_b.contains(&block), "not a block still held");
        }
        assert_eq!(chunks, (2 * EACH as u64).div_ceil(CHUNK / TABLE), "no more than were in use at once");
    }

    /// No memory is an answer, not a table at 0; the next ask tries again.
    #[test]
    fn no_memory_is_no_table() {
        let (free, mut t) = (Free::new(), Tables::default());
        assert_eq!(t.of(&free, TABLE, TABLE, || None), None);
        assert_eq!(t.of(&free, TABLE, TABLE, || Some(CHUNK)), Some(CHUNK));
        assert_eq!(t.of(&free, TABLE, TABLE, || None), Some(CHUNK + TABLE));
    }

    /// Tables of every length lie one behind the other, each on what it asks for, and none over a block's end.
    #[test]
    fn tables_of_any_length_share_blocks() {
        let (free, mut t) = (Free::new(), Tables::default());
        let mut chunks = 0;
        let mut of = |t: &mut Tables, len, on| {
            t.of(&free, len, on, || {
                chunks += 1;
                Some(chunks * CHUNK)
            })
        };
        let first = of(&mut t, 96, LINE).unwrap();
        assert_eq!(of(&mut t, 32, LINE), Some(first + 128));
        assert_eq!(of(&mut t, TABLE, TABLE), Some(first + TABLE));
        assert_eq!(of(&mut t, 1, LINE), Some(first + 2 * TABLE));
        // No room for it in the block: another one, from its start.
        assert_eq!(of(&mut t, MOST, LINE), Some(first + BLOCK));
        assert_eq!(of(&mut t, 32, LINE), Some(first + 2 * BLOCK));
        assert_eq!(of(&mut t, MOST + 1, LINE), None);
        assert_eq!(t.blocks.len(), 3);
    }
}
