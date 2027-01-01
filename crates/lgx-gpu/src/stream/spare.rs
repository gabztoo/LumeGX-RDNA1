//! The spare store: host blocks for storage reads to land in, kept between reads so a read does not pay an
//! allocation.
//!
//! Sizes are rounded up to a power of two from [`SMALLEST`] (4 KiB) to [`LARGEST`] (16 MiB), one first-in-first-out
//! list per class; at most [`KEPT_BYTES`] (256 MiB) are kept in all. A block above [`LARGEST`] is allocated and freed
//! directly. First in, first out: the block whose grave just went is the last of its class handed out again, so the
//! kept bytes also stand between a grave's eviction and the block's next owner. A block given back over the cap is
//! freed, the kept ones stay. Memory is not zeroed when taken.
//!
//! **Blocks the card reads** ([`Store::take_card`]) are cut from slabs of cached host memory of the driver's, so that
//! what lands in them needs no copy before the card takes it. They have lists of their own and are never freed: at most
//! [`CARD_BYTES`] of slabs are made. Past that a read lands in a plain block.
//!
//! Lock order: each `Mutex` is a leaf; nothing but the driver's allocation of a slab is called under one. Plain blocks
//! are 4096-aligned host memory from the global allocator, not Vulkan memory.

use std::alloc::Layout;
use std::collections::VecDeque;
use std::ptr::NonNull;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::locked;

pub const SMALLEST: usize = 4 << 10;
pub const LARGEST: usize = 16 << 20;
pub const KEPT_BYTES: usize = 256 << 20;
/// Alignment of every block.
pub const ALIGN: usize = 4096;
/// Bytes of one slab the card reads, and of all of them at most.
const SLAB: usize = 32 << 20;
pub const CARD_BYTES: usize = 512 << 20;
const CLASSES: usize = (LARGEST / SMALLEST).trailing_zeros() as usize + 1;

struct Classes {
    free: [VecDeque<usize>; CLASSES],
    bytes: usize,
}

/// Memory the card reads, cut into blocks.
struct Slabs {
    /// Blocks given back, by class: address here, address on the card.
    free: [VecDeque<(usize, u64)>; CLASSES],
    /// The rest of the newest slab: address here, address on the card, bytes.
    rest: (usize, u64, usize),
    made: Vec<lgx_vk::device::HostBuffer>,
    /// The driver refused one: no more are asked for.
    refused: bool,
}

impl Slabs {
    /// A block of `cap` bytes, a class's: one given back, else cut from the newest slab, else from a new one. What
    /// is left of a slab too small for the block goes to the lists of the classes it holds.
    fn take(&mut self, cap: usize, limit: usize) -> Option<(usize, u64)> {
        if let Some(b) = self.free[class(cap)?].pop_front() {
            return Some(b);
        }
        if self.rest.2 < cap {
            if self.refused || (self.made.len() + 1) * SLAB > limit {
                return None;
            }
            let dev = &crate::host::vk()?.dev;
            let slab = match lgx_vk::device::HostBuffer::cached(dev, SLAB as u64, ash::vk::BufferUsageFlags::STORAGE_BUFFER) {
                Ok(s) if s.ptr as usize % ALIGN == 0 => s,
                other => {
                    self.refused = true;
                    tracing::warn!(error = ?other.err(), slabs = self.made.len(), "lgx stream: no more memory for reads the card takes where they land");
                    return None;
                }
            };
            let next = (slab.ptr as usize, slab.addr, SLAB);
            self.made.push(slab);
            self.shelve(next);
        }
        let (at, card, left) = self.rest;
        self.rest = (at + cap, card + cap as u64, left - cap);
        Some((at, card))
    }

    /// `next` is cut from now on; the rest before it goes to the lists, the largest blocks first.
    fn shelve(&mut self, next: (usize, u64, usize)) {
        let (mut at, mut card, mut left) = std::mem::replace(&mut self.rest, next);
        for c in (0..CLASSES).rev() {
            let cap = SMALLEST << c;
            while left >= cap {
                self.free[c].push_back((at, card));
                (at, card, left) = (at + cap, card + cap as u64, left - cap);
            }
        }
    }
}

/// A spare store. The layer's is [`STORE`].
pub struct Store {
    kept: Mutex<Classes>,
    slabs: Mutex<Slabs>,
    made: AtomicU64,
    taken: AtomicU64,
    kept_n: AtomicU64,
    freed: AtomicU64,
    /// Bytes kept now (also readable without the lock).
    kept_bytes: AtomicU64,
    limit: usize,
}

/// The layer's spare store: [`KEPT_BYTES`] kept at most.
pub static STORE: Store = Store::new(KEPT_BYTES);

/// What a store has done, for the memory report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Blocks newly allocated.
    pub made: u64,
    /// Blocks handed out from the kept ones.
    pub taken: u64,
    /// Blocks kept when given back.
    pub kept: u64,
    /// Blocks freed when given back (over the cap, or above the largest class).
    pub freed: u64,
    pub kept_bytes: u64,
}

pub fn counts() -> Counts {
    STORE.counts()
}

/// The bytes a block of `len` takes: a power of two from 4 KiB to 16 MiB, above that `len` itself.
pub const fn capacity(len: usize) -> usize {
    if len > LARGEST { len } else if len < SMALLEST { SMALLEST } else { len.next_power_of_two() }
}

fn class(cap: usize) -> Option<usize> {
    (cap.is_power_of_two() && (SMALLEST..=LARGEST).contains(&cap)).then(|| (cap / SMALLEST).trailing_zeros() as usize)
}

fn layout(cap: usize) -> Layout {
    // A capacity that does not fit a layout is a request the allocator cannot serve either.
    Layout::from_size_align(cap, ALIGN).unwrap_or_else(|_| std::alloc::handle_alloc_error(Layout::new::<u8>()))
}

/// A host block, given back to its store when dropped.
pub struct Block {
    at: NonNull<u8>,
    cap: usize,
    /// Its address on the card; 0 for a plain block.
    card: u64,
    store: &'static Store,
}

// SAFETY: plain heap memory; whoever holds the block owns it, and what is read or written through it is the
// holder's (the shelf's rules, `buffers.rs`).
unsafe impl Send for Block {}

impl Block {
    pub fn at(&self) -> *mut u8 {
        self.at.as_ptr()
    }

    pub fn capacity(&self) -> usize {
        self.cap
    }

    /// Its address on the card, if the card can read it.
    pub fn card(&self) -> Option<u64> {
        (self.card != 0).then_some(self.card)
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        match self.card {
            0 => self.store.give(self.at, self.cap),
            // (Only a class's block is cut from a slab.)
            card => class(self.cap).map_or((), |c| locked(&self.store.slabs).free[c].push_back((self.at.as_ptr() as usize, card))),
        }
    }
}

impl Store {
    pub const fn new(limit: usize) -> Self {
        Self {
            kept: Mutex::new(Classes { free: [const { VecDeque::new() }; CLASSES], bytes: 0 }),
            slabs: Mutex::new(Slabs { free: [const { VecDeque::new() }; CLASSES], rest: (0, 0, 0), made: Vec::new(), refused: false }),
            made: AtomicU64::new(0),
            taken: AtomicU64::new(0),
            kept_n: AtomicU64::new(0),
            freed: AtomicU64::new(0),
            kept_bytes: AtomicU64::new(0),
            limit,
        }
    }

    pub fn counts(&self) -> Counts {
        Counts {
            made: self.made.load(Relaxed),
            taken: self.taken.load(Relaxed),
            kept: self.kept_n.load(Relaxed),
            freed: self.freed.load(Relaxed),
            kept_bytes: self.kept_bytes.load(Relaxed),
        }
    }

    /// A block of at least `len` bytes (its capacity is [`capacity`]`(len)`), not zeroed: the oldest kept block of
    /// its class, else a new one.
    pub fn take(&'static self, len: usize) -> Block {
        let cap = capacity(len);
        let kept = class(cap).and_then(|c| {
            let mut k = locked(&self.kept);
            let at = k.free[c].pop_front()?;
            k.bytes -= cap;
            self.kept_bytes.store(k.bytes as u64, Relaxed);
            Some(at)
        });
        let at = match kept {
            Some(at) => {
                self.taken.fetch_add(1, Relaxed);
                // SAFETY: an address `give` kept, of a block `alloc` made for this capacity: not null.
                unsafe { NonNull::new_unchecked(at as *mut u8) }
            }
            None => {
                self.made.fetch_add(1, Relaxed);
                // SAFETY: the layout has more than zero bytes (`cap >= SMALLEST`).
                let at = unsafe { std::alloc::alloc(layout(cap)) };
                NonNull::new(at).unwrap_or_else(|| std::alloc::handle_alloc_error(layout(cap)))
            }
        };
        Block { at, cap, card: 0, store: self }
    }

    /// [`Store::take`] of memory the card reads too; `None` with no card, for a block above the largest class, and
    /// where all such memory is out.
    pub fn take_card(&'static self, len: usize) -> Option<Block> {
        let cap = capacity(len);
        class(cap)?;
        let (at, card) = locked(&self.slabs).take(cap, CARD_BYTES)?;
        Some(Block { at: NonNull::new(at as *mut u8)?, cap, card, store: self })
    }

    /// Bytes of the slabs made.
    pub fn card_bytes(&self) -> u64 {
        (locked(&self.slabs).made.len() * SLAB) as u64
    }

    fn give(&self, at: NonNull<u8>, cap: usize) {
        if let Some(c) = class(cap) {
            let mut k = locked(&self.kept);
            if k.bytes + cap <= self.limit {
                k.free[c].push_back(at.as_ptr() as usize);
                k.bytes += cap;
                self.kept_bytes.store(k.bytes as u64, Relaxed);
                self.kept_n.fetch_add(1, Relaxed);
                return;
            }
        }
        self.freed.fetch_add(1, Relaxed);
        // SAFETY: `take`'s block of this layout, given back once (its `Block` is being dropped).
        unsafe { std::alloc::dealloc(at.as_ptr(), layout(cap)) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(limit: usize) -> &'static Store {
        Box::leak(Box::new(Store::new(limit)))
    }

    #[test]
    fn sizes_round_to_a_class_and_the_largest_goes_direct() {
        assert_eq!(capacity(0), SMALLEST);
        assert_eq!(capacity(1), SMALLEST);
        assert_eq!(capacity(4096), 4096);
        assert_eq!(capacity(4097), 8192);
        assert_eq!(capacity(LARGEST), LARGEST);
        assert_eq!(capacity(LARGEST + 1), LARGEST + 1);
        assert_eq!(class(SMALLEST), Some(0));
        assert_eq!(class(LARGEST), Some(CLASSES - 1));
        assert_eq!(class(LARGEST + 1), None);
        assert_eq!(class(3 * SMALLEST), None);
        assert_eq!(CLASSES, 13);
    }

    #[test]
    fn a_block_is_aligned_and_comes_back_in_first_in_first_out_order() {
        let s = store(1 << 30);
        let (a, b, c) = (s.take(5000), s.take(5000), s.take(5000));
        assert_eq!(a.capacity(), 8192);
        assert!([a.at(), b.at(), c.at()].iter().all(|p| *p as usize % ALIGN == 0));
        let order = [a.at(), b.at(), c.at()];
        drop(a);
        drop(b);
        drop(c);
        assert_eq!(s.counts(), Counts { made: 3, taken: 0, kept: 3, freed: 0, kept_bytes: 3 * 8192 });
        let again: Vec<_> = (0..3).map(|_| s.take(8000)).collect();
        assert_eq!(again.iter().map(Block::at).collect::<Vec<_>>(), order, "the oldest kept is the first handed out");
        assert_eq!(s.counts().taken, 3);
        assert_eq!(s.counts().kept_bytes, 0);
    }

    #[test]
    fn over_the_cap_the_block_given_is_freed_and_the_kept_ones_stay() {
        let s = store(2 * SMALLEST);
        let (a, b, c) = (s.take(1), s.take(1), s.take(1));
        let (pa, pb) = (a.at(), b.at());
        drop(a);
        drop(b);
        drop(c);
        let k = s.counts();
        assert_eq!((k.kept, k.freed, k.kept_bytes), (2, 1, 2 * SMALLEST as u64));
        assert_eq!(s.take(1).at(), pa, "oldest kept first");
        assert_eq!(s.take(1).at(), pb);
    }

    #[test]
    fn a_block_above_the_largest_class_is_never_kept() {
        let s = store(1 << 30);
        let big = s.take(LARGEST + 1);
        assert_eq!(big.capacity(), LARGEST + 1);
        drop(big);
        let k = s.counts();
        assert_eq!((k.made, k.kept, k.freed, k.kept_bytes), (1, 0, 1, 0));
    }

    #[test]
    fn the_rest_of_a_slab_goes_to_the_lists_whole() {
        let mut s = Slabs { free: [const { VecDeque::new() }; CLASSES], rest: (0x10000, 0x90000, 7 * SMALLEST), made: Vec::new(), refused: true };
        assert_eq!(s.take(SMALLEST, 0), Some((0x10000, 0x90000)));
        assert_eq!(s.take(LARGEST, 0), None, "no room, and no slab to be had");
        s.shelve((0, 0, 0));
        let of = |c: usize| (0x11000 + c, 0x91000 + c as u64);
        assert_eq!((s.free[2].pop_front(), s.free[1].pop_front(), s.free[0].len()), (Some(of(0)), Some(of(0x4000)), 0));
        assert_eq!(s.take(SMALLEST, 0), None);
    }

    /// Blocks the card reads: apart from each other, at one distance from their card address, and used again.
    #[test]
    fn blocks_the_card_reads_are_cut_from_one_slab_and_come_back() {
        let s = store(1 << 30);
        let Some(a) = s.take_card(5000) else { return eprintln!("skipped: no Vulkan card") };
        let b = s.take_card(100_000).unwrap();
        assert_eq!((a.capacity(), b.capacity(), s.card_bytes()), (8192, 131_072, SLAB as u64));
        assert_eq!(b.at() as usize - a.at() as usize, 8192);
        assert_eq!(b.card().unwrap() - a.card().unwrap(), 8192);
        assert!(s.take(5000).card().is_none() && s.take_card(LARGEST + 1).is_none());
        let at = a.at();
        drop(a);
        assert_eq!(s.take_card(8000).unwrap().at(), at);
        assert_eq!(s.counts().kept, 1, "the plain block alone went to the plain lists");
    }

    #[test]
    fn classes_are_separate() {
        let s = store(1 << 30);
        drop(s.take(4096));
        let other = s.take(8192);
        assert_eq!(s.counts().made, 2, "a 4 KiB block does not serve an 8 KiB request");
        drop(other);
    }
}
