//! Read buffers: the host memory a storage read lands in, the shelf that finds them by address, and the graves that
//! refuse a late request naming a buffer that was let go.
//!
//! A buffer is a [`spare`](super::spare) block registered on the [`Shelf`] under its start address. The storage
//! layer asks [`Shelf::destination`] for each address destination at enqueue: the request lies inside one open
//! buffer (a [`Hold`] on its memory), or it is title memory, or it is refused (it straddles a buffer, overlaps one
//! whose every byte has landed, or names one let go). The worker writes, then calls [`Shelf::landed`] before it
//! writes the request's status. When the landed intervals cover the buffer and no request still holds it, the
//! buffer is the caller's as a [`Whole`].
//!
//! **Shards.** 64, found by a Fibonacci hash of `start >> 4`, top 6 bits; each its own cache line, with atomic count,
//! lowest address and highest end so a lookup skips a shard without its lock; the shelf keeps the same span for all
//! shards.
//!
//! **Graves.** A buffer that is whole is mourned at once (its range kept, no memory). The block parks in its grave
//! when its [`Memory`] drops. At most [`KEPT`] (1024) graves or [`KEPT_BYTES`] (64 MiB) are kept; past either the
//! oldest go to [`Gone`], a coarse set of at most [`GONE_RANGES`] (4096) ranges that joins the range just added to
//! its nearer neighbour (smallest gap) when full. A request into a grave is refused; one into the gone set is title
//! memory, counted. Purpose: a late request is refused, never written into reused memory. A grave counts its block's
//! capacity: the cap bounds real memory.
//!
//! **Lock order**: buffer shard, then graves. The unrun list is a leaf. Memory a lock lets go is
//! dropped after the lock. At most one buffer shard lock is held at a time.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::{Acquire, Relaxed, Release}};
use std::sync::{Arc, Mutex, Weak};

use super::handles::is_handle;
use super::spare::{self, Block};
use super::{Premise, Premises, locked};

/// Graves kept: buffers.
pub const KEPT: usize = 1024;
/// Graves kept: bytes.
pub const KEPT_BYTES: usize = 64 << 20;
/// Ranges of the gone set.
pub const GONE_RANGES: usize = 4096;
/// Buffer shards.
pub const BUFFER_SHARDS: usize = 64;

/// Graves now (last shelf to change them; the layer has one shelf).
pub static GRAVE_COUNT: AtomicU64 = AtomicU64::new(0);
/// Bytes parked in graves now.
pub static GRAVE_BYTES: AtomicU64 = AtomicU64::new(0);
/// Ranges of the gone set now.
pub static GONE_RANGE_COUNT: AtomicU64 = AtomicU64::new(0);

/// The memory of one buffer: a spare block, returned through the shelf's graves when it drops.
pub struct Memory {
    at: *mut u8,
    len: usize,
    block: Option<Block>,
    shelf: Weak<Shelf>,
}

// SAFETY: plain heap memory, written by the storage workers through their requests' destinations (each request
// its own bytes) and read once out of its `Arc`, when no request holds it and requests that did not fail have
// covered every byte ([`Buffers::ended`]): what no request wrote is never read.
unsafe impl Send for Memory {}
// SAFETY: as above.
unsafe impl Sync for Memory {}

impl Memory {
    fn taken(len: usize, shelf: Weak<Shelf>) -> Arc<Memory> {
        let block = super::stage::by_card().then(|| spare::STORE.take_card(len)).flatten().unwrap_or_else(|| spare::STORE.take(len));
        if let Some(shelf) = shelf.upgrade() {
            shelf.read_bytes.fetch_add(len as u64, Relaxed);
        }
        Arc::new(Memory { at: block.at(), len, block: Some(block), shelf })
    }

    /// `len` bytes of `block`, on no shelf.
    #[cfg(test)]
    pub fn of_block(block: Block, len: usize) -> Memory {
        Memory { at: block.at(), len, block: Some(block), shelf: Weak::new() }
    }

    pub fn at(&self) -> *mut u8 {
        self.at
    }

    /// Its address on the card, if the card can read it.
    pub fn card(&self) -> Option<u64> {
        self.block.as_ref()?.card()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The bytes.
    ///
    /// # Safety
    /// No request writes them: `self` is out of its `Arc`, so no [`Hold`] names it. Requests have written every
    /// byte: the memory is not zeroed when taken.
    pub unsafe fn bytes(&self) -> &[u8] {
        // SAFETY: the block's allocation of at least `len` bytes, live while `self` is; the caller's word that
        // nothing writes it and every byte was written.
        unsafe { std::slice::from_raw_parts(self.at, self.len) }
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        let Some(block) = self.block.take() else { return };
        match self.shelf.upgrade() {
            Some(shelf) => {
                shelf.read_bytes.fetch_sub(self.len as u64, Relaxed);
                shelf.bury(block);
            }
            None => drop(block),
        }
    }
}

/// Merges `[from, to)` into disjoint, sorted intervals `start -> end` (touching ones join). Returns the bytes newly
/// covered and whether any of the range was covered before.
pub fn cover(landed: &mut BTreeMap<usize, usize>, from: usize, to: usize) -> (usize, bool) {
    let hit: Vec<(usize, usize)> =
        landed.range(..=to).rev().take_while(|&(_, &end)| end >= from).map(|(&s, &e)| (s, e)).collect();
    let (mut start, mut end, mut before, mut twice) = (from, to, 0, false);
    for (s, e) in hit {
        landed.remove(&s);
        twice |= s < to && e > from;
        before += e - s;
        start = start.min(s);
        end = end.max(e);
    }
    landed.insert(start, end);
    (end - start - before, twice)
}

/// Ranges of buffers let go long ago, coarse: at most [`GONE_RANGES`].
#[derive(Default)]
pub struct Gone {
    at: BTreeMap<usize, usize>,
}

impl Gone {
    pub fn add(&mut self, start: usize, len: usize) {
        let end = start.saturating_add(len);
        cover(&mut self.at, start, end);
        if self.at.len() <= GONE_RANGES {
            return;
        }
        // Over the cap: the range just added (now joined with what touched it) takes in its nearer neighbour.
        let Some((&s, &e)) = self.at.range(..=start).next_back() else { return };
        let before = self.at.range(..s).next_back().map(|(&a, &b)| (a, b));
        let after = self.at.range(e..).next().map(|(&a, &b)| (a, b));
        let (from, to) = match (before, after) {
            (Some(b), Some(a)) if s - b.1 <= a.0 - e => (b.0, e),
            (Some(_), Some(a)) => (s, a.1),
            (Some(b), None) => (b.0, e),
            (None, Some(a)) => (s, a.1),
            (None, None) => return,
        };
        cover(&mut self.at, from, to);
    }

    /// Whether any of `[at, end)` lies in the set.
    pub fn meets(&self, at: usize, end: usize) -> bool {
        self.at.range(..end).next_back().is_some_and(|(_, &e)| e > at)
    }

    pub fn len(&self) -> usize {
        self.at.len()
    }

    pub fn is_empty(&self) -> bool {
        self.at.is_empty()
    }
}

struct Grave {
    len: usize,
    block: Option<Block>,
}

#[derive(Default)]
struct Graves {
    at: BTreeMap<usize, Grave>,
    /// Starts of graves that hold a block, oldest first.
    kept: VecDeque<usize>,
    bytes: usize,
    gone: Gone,
}

/// Where an address lies among the buffers let go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Past {
    No,
    Grave,
    Gone,
}

/// A request's claim on a buffer: its memory, and the offset and length the request writes.
pub struct Hold {
    shelf: Arc<Shelf>,
    memory: Option<Arc<Memory>>,
    from: usize,
    len: usize,
}

impl Hold {
    /// Where the request writes.
    pub fn at(&self) -> *mut u8 {
        self.memory.as_ref().map_or(std::ptr::null_mut(), |m| m.at.wrapping_add(self.from))
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Drop for Hold {
    /// A hold dropped without [`Shelf::landed`]: the request never ran. Its bytes fail.
    fn drop(&mut self) {
        if let Some(memory) = self.memory.take() {
            self.shelf.unrun(memory, self.from, self.len);
        }
    }
}

/// What the storage layer does with a request's destination.
pub enum Destination {
    /// Title memory: the request writes it as before.
    Title,
    /// A read buffer.
    Buffer(Hold),
    /// Fails the request (`E_INVALIDARG`), nothing written.
    Refused,
}

/// The shard of a buffer that starts at `start`.
pub fn buffer_shard_of(start: usize) -> usize {
    ((start >> 4).wrapping_mul(0x9E37_79B9_7F4A_7C15u64 as usize) >> (usize::BITS - 6)) & (BUFFER_SHARDS - 1)
}

/// Whether `[at, at+len)` cannot meet anything in `[min, max)`.
#[inline]
fn span_excludes(min: usize, max: usize, at: usize, len: usize) -> bool {
    if min >= max {
        return true;
    }
    let end = at.saturating_add(len);
    (len > 0 && end <= min) || (len == 0 && at < min) || at >= max
}

#[repr(align(64))]
struct BufferShard {
    count: AtomicUsize,
    min_addr: AtomicUsize,
    max_end: AtomicUsize,
    buffers: Mutex<Buffers>,
}

impl BufferShard {
    fn new() -> Self {
        Self {
            count: AtomicUsize::new(0),
            min_addr: AtomicUsize::new(usize::MAX),
            max_end: AtomicUsize::new(0),
            buffers: Mutex::new(Buffers::default()),
        }
    }

    fn outside_span(&self, at: usize, len: usize) -> bool {
        self.count.load(Acquire) == 0 || span_excludes(self.min_addr.load(Acquire), self.max_end.load(Acquire), at, len)
    }
}

enum Lookup {
    Buffer(Hold),
    Title,
    Refused { freed: bool, landed: bool },
}

/// One shard's buffers: open (bytes still to land) and draining (every byte landed, a request still holds it).
#[derive(Default)]
struct Buffers {
    open: BTreeMap<usize, Buffer>,
    draining: BTreeMap<usize, Buffer>,
}

/// A buffer that ended: the caller's.
pub struct Whole {
    pub handle: u64,
    pub change: Option<u64>,
    pub offset: u64,
    pub memory: Memory,
    /// A request failed, or was dropped unrun.
    pub failed: bool,
    pub unrun: bool,
}

impl Buffers {
    fn get_mut(&mut self, start: usize) -> Option<(&mut Buffer, bool)> {
        match self.open.get_mut(&start) {
            Some(b) => Some((b, false)),
            None => self.draining.get_mut(&start).map(|b| (b, true)),
        }
    }

    /// A buffer covered by its landed bytes moves to draining; a draining one with no request left holding it is
    /// returned whole. The count is the requests still holding a buffer that just became covered.
    fn ended(&mut self, start: usize) -> (Option<Whole>, usize) {
        let mut waits = 0;
        if self.open.get(&start).is_some_and(|b| b.covered >= b.memory.len())
            && let Some(b) = self.open.remove(&start)
        {
            waits = Arc::strong_count(&b.memory) - 1;
            self.draining.insert(start, b);
        }
        let Some(b) = self.draining.remove(&start) else { return (None, 0) };
        match Arc::try_unwrap(b.memory) {
            Ok(memory) => {
                (Some(Whole { handle: b.handle, change: b.change, offset: b.offset, memory, failed: b.failed, unrun: b.unrun }), 0)
            }
            Err(memory) => {
                self.draining.insert(start, Buffer { memory, ..b });
                (None, waits)
            }
        }
    }

    fn span(&self) -> (usize, usize) {
        let (mut min, mut max) = (usize::MAX, 0usize);
        for (&a, b) in self.open.iter().chain(self.draining.iter()) {
            min = min.min(a);
            max = max.max(a.saturating_add(b.memory.len()));
        }
        (min, max)
    }

    #[cfg(test)]
    fn is_empty(&self) -> bool {
        self.open.is_empty() && self.draining.is_empty()
    }
}

struct Buffer {
    handle: u64,
    change: Option<u64>,
    offset: u64,
    memory: Arc<Memory>,
    landed: BTreeMap<usize, usize>,
    covered: usize,
    failed: bool,
    unrun: bool,
}

/// All read buffers, the graves, and what the storage layer's questions count.
pub struct Shelf {
    shards: [BufferShard; BUFFER_SHARDS],
    min_addr: AtomicUsize,
    max_end: AtomicUsize,
    buffered: AtomicU64,
    has_unrun: AtomicBool,
    /// `(handle, change)` of buffers that ended with a request dropped unrun. A leaf lock.
    unrun_list: Mutex<Vec<(u64, u64)>>,
    pub premises: Premises,
    graves: Mutex<Graves>,
    graves_len: AtomicU64,
    gone: AtomicBool,
    freed_refused: AtomicU64,
    past_graves: AtomicU64,
    read_bytes: AtomicU64,
    grave_bytes: AtomicU64,
}

impl Default for Shelf {
    fn default() -> Self {
        Self::new()
    }
}

impl Shelf {
    pub fn new() -> Self {
        Self {
            shards: std::array::from_fn(|_| BufferShard::new()),
            min_addr: AtomicUsize::new(usize::MAX),
            max_end: AtomicUsize::new(0),
            buffered: AtomicU64::new(0),
            has_unrun: AtomicBool::new(false),
            unrun_list: Mutex::new(Vec::new()),
            premises: Premises::default(),
            graves: Mutex::new(Graves::default()),
            graves_len: AtomicU64::new(0),
            gone: AtomicBool::new(false),
            freed_refused: AtomicU64::new(0),
            past_graves: AtomicU64::new(0),
            read_bytes: AtomicU64::new(0),
            grave_bytes: AtomicU64::new(0),
        }
    }

    /// Buffers registered and not yet ended.
    pub fn buffered(&self) -> u64 {
        self.buffered.load(Acquire)
    }

    /// Requests refused for naming a buffer let go (`freed_refused`).
    pub fn freed_refused(&self) -> u64 {
        self.freed_refused.load(Relaxed)
    }

    /// Requests past a grave, answered as title memory (`past_graves`).
    pub fn past_graves(&self) -> u64 {
        self.past_graves.load(Relaxed)
    }

    pub fn graves(&self) -> u64 {
        self.graves_len.load(Relaxed)
    }

    pub fn grave_bytes(&self) -> u64 {
        self.grave_bytes.load(Relaxed)
    }

    /// Bytes of buffers alive (asked sizes).
    pub fn read_bytes(&self) -> u64 {
        self.read_bytes.load(Relaxed)
    }

    /// Registers a buffer of `len` bytes for `handle`'s open `change`, whose bytes fill the range from `offset`.
    /// Returns its address. The memory is not zeroed. `len == 0` registers nothing (a dangling address, counted).
    pub fn open(self: &Arc<Self>, handle: u64, change: Option<u64>, offset: u64, len: usize) -> *mut u8 {
        if len == 0 {
            self.premises.count(Premise::Place, || format!("a read buffer of no bytes for handle {handle:#x}"));
            return std::ptr::NonNull::<u8>::dangling().as_ptr();
        }
        let memory = Memory::taken(len, Arc::downgrade(self));
        let at = memory.at();
        let start = at as usize;
        let end = start.saturating_add(len);
        let buffer = Buffer { handle, change, offset, memory, landed: BTreeMap::new(), covered: 0, failed: false, unrun: false };
        self.min_addr.fetch_min(start, Release);
        self.max_end.fetch_max(end, Release);
        let shard = &self.shards[buffer_shard_of(start)];
        {
            let mut buffers = locked(&shard.buffers);
            buffers.open.insert(start, buffer);
            shard.min_addr.fetch_min(start, Release);
            shard.max_end.fetch_max(end, Release);
            shard.count.fetch_add(1, Release);
        }
        self.buffered.fetch_add(1, Release);
        at
    }

    fn outside_span(&self, at: usize, len: usize) -> bool {
        span_excludes(self.min_addr.load(Acquire), self.max_end.load(Acquire), at, len)
    }

    fn probe(self: &Arc<Self>, buffers: &Buffers, at: usize, len: usize, end: usize) -> Option<Lookup> {
        // A buffer every byte of which has landed, waiting for a request that still holds it, is named by no new one.
        let draining = buffers.draining.range(..end).next_back().is_some_and(|(&a, b)| a + b.memory.len() > at);
        if draining {
            return Some(Lookup::Refused { freed: false, landed: true });
        }
        let open = &buffers.open;
        if open.is_empty() {
            return None;
        }
        let before = open.range(..=at).next_back().filter(|&(&a, b)| a + b.memory.len() > at);
        let after = open.range(at..end).next().filter(|&(&a, _)| a > at);
        match (before, after) {
            (Some((&a, b)), None) if end <= a + b.memory.len() => {
                Some(Lookup::Buffer(Hold { shelf: self.clone(), memory: Some(b.memory.clone()), from: at - a, len }))
            }
            (None, None) => None,
            _ => Some(Lookup::Refused { freed: false, landed: false }),
        }
    }

    fn lookup(self: &Arc<Self>, at: usize, len: usize) -> Lookup {
        if self.outside_span(at, len) {
            return Lookup::Title;
        }
        let end = at.saturating_add(len);
        let primary = buffer_shard_of(at);
        if !self.shards[primary].outside_span(at, len) {
            let buffers = locked(&self.shards[primary].buffers);
            if let Some(hit) = self.probe(&buffers, at, len, end) {
                return hit;
            }
        }
        if self.buffered.load(Acquire) > 0 {
            for (s, shard) in self.shards.iter().enumerate() {
                if s == primary || shard.outside_span(at, len) {
                    continue;
                }
                let buffers = locked(&shard.buffers);
                if let Some(hit) = self.probe(&buffers, at, len, end) {
                    return hit;
                }
            }
        }
        match self.past(at, end.max(at.saturating_add(1))) {
            Past::Grave => Lookup::Refused { freed: true, landed: false },
            Past::Gone => {
                self.past_graves.fetch_add(1, Relaxed);
                Lookup::Title
            }
            Past::No => Lookup::Title,
        }
    }

    /// Where a request of `len` bytes at `at` writes: a handle-shaped address is refused;
    /// a hit in an open buffer is held; a hit in a grave is refused (warned once); anything else is title memory.
    pub fn destination(self: &Arc<Self>, at: usize, len: usize) -> Destination {
        if is_handle(at as u64) {
            self.premises.count(Premise::Outside, || format!("a read names {at:#x}+{len:#x}: a handle, as its destination"));
            return Destination::Refused;
        }
        match self.lookup(at, len) {
            Lookup::Buffer(hold) => Destination::Buffer(hold),
            Lookup::Title => Destination::Title,
            Lookup::Refused { freed, landed } => {
                if freed && self.freed_refused.fetch_add(1, Relaxed) == 0 {
                    tracing::warn!(
                        "lgx stream: a storage request names {at:#x}+{len:#x}, a read buffer let go; it is refused, \
                         nothing written (said once; counted as freed_refused)"
                    );
                }
                self.premises.count(Premise::Outside, || {
                    if freed {
                        format!("a read into {at:#x}+{len:#x} names a read buffer let go (the title kept its address past its read?): refused")
                    } else if landed {
                        format!("a read into {at:#x}+{len:#x} names a buffer every byte of which has landed")
                    } else {
                        format!("a read into {at:#x}+{len:#x} runs past a handle's buffer")
                    }
                });
                Destination::Refused
            }
        }
    }

    /// Whether `[at, end)` lies in a grave or the gone set.
    pub fn past(&self, at: usize, end: usize) -> Past {
        if self.graves_len.load(Relaxed) == 0 && !self.gone.load(Relaxed) {
            return Past::No;
        }
        let graves = locked(&self.graves);
        if graves.at.range(..end).next_back().is_some_and(|(&a, g)| a + g.len > at) {
            Past::Grave
        } else if graves.gone.meets(at, end) {
            Past::Gone
        } else {
            Past::No
        }
    }

    /// A buffer that is whole: its range is a grave from now on, with no memory yet.
    fn mourn(&self, start: usize, len: usize) {
        let mut graves = locked(&self.graves);
        graves.at.insert(start, Grave { len, block: None });
        self.graves_len.store(graves.at.len() as u64, Release);
        GRAVE_COUNT.store(graves.at.len() as u64, Relaxed);
    }

    /// A buffer's memory dropped: it parks in its grave; the oldest graves past the caps are let go to the gone set.
    fn bury(&self, block: Block) {
        let mut freed = Vec::new();
        {
            let mut graves = locked(&self.graves);
            let Graves { at, kept, bytes, gone } = &mut *graves;
            let start = block.at() as usize;
            match at.get_mut(&start) {
                Some(grave @ Grave { block: None, .. }) => {
                    kept.push_back(start);
                    *bytes += block.capacity();
                    grave.block = Some(block);
                }
                _ => freed.push(block),
            }
            while kept.len() > KEPT || *bytes > KEPT_BYTES {
                let Some(start) = kept.pop_front() else { break };
                if let Some(block) = at.remove(&start).and_then(|g| g.block) {
                    *bytes -= block.capacity();
                    gone.add(start, block.capacity());
                    freed.push(block);
                }
            }
            self.gone.store(!gone.is_empty(), Release);
            self.graves_len.store(at.len() as u64, Release);
            self.grave_bytes.store(*bytes as u64, Relaxed);
            GRAVE_COUNT.store(at.len() as u64, Relaxed);
            GRAVE_BYTES.store(*bytes as u64, Relaxed);
            GONE_RANGE_COUNT.store(gone.len() as u64, Relaxed);
        }
        drop(freed);
    }

    /// A request of `len` bytes at `from` in `memory` ended: `Some(ok)` when it ran, `None` when it was dropped
    /// unrun. Returns the buffer when this ended it.
    fn end(&self, memory: Arc<Memory>, from: usize, len: usize, ok: Option<bool>) -> Option<Whole> {
        let start = memory.at() as usize;
        let shard = &self.shards[buffer_shard_of(start)];
        let (whole, handle, size, past, twice, waits) = {
            let mut buffers = locked(&shard.buffers);
            let Some((b, draining)) = buffers.get_mut(start) else {
                drop(buffers);
                drop(memory);
                self.premises.count(Premise::Outside, || format!("a request of {len:#x} bytes at {from:#x} ended in no buffer of ours"));
                return None;
            };
            let (size, handle) = (b.memory.len(), b.handle);
            let past = from + len > size;
            let mut twice = false;
            if !past && len > 0 {
                let (added, again) = cover(&mut b.landed, from, from + len);
                b.covered += added;
                b.failed |= ok != Some(true);
                b.unrun |= ok.is_none();
                twice = again && !draining && ok.is_some();
            }
            drop(memory);
            let (whole, waits) = buffers.ended(start);
            if whole.is_some() {
                self.mourn(start, size);
                let (min, max) = buffers.span();
                shard.min_addr.store(min, Release);
                shard.max_end.store(max, Release);
                shard.count.fetch_sub(1, Release);
            }
            (whole, handle, size, past, twice, waits)
        };
        if past {
            self.premises.count(Premise::Outside, || {
                format!("a request of {len:#x} bytes at {from:#x} of handle {handle:#x}'s buffer of {size:#x} runs past it")
            });
        }
        if twice {
            self.premises.count(Premise::Outside, || {
                format!("a request of {len:#x} bytes at {from:#x} of handle {handle:#x}'s buffer of {size:#x} brings bytes that had landed (requests that overlap): counted once")
            });
        }
        if waits > 0 {
            self.premises.count(Premise::Outside, || {
                format!("every byte of handle {handle:#x}'s buffer of {size:#x} landed while {waits} request(s) bringing bytes of it again still hold it (requests that overlap): it waits for them")
            });
        }
        let whole = whole?;
        self.buffered.fetch_sub(1, Release);
        match (whole.failed, whole.unrun) {
            (true, true) => self.premises.count(Premise::Unlanded, || {
                format!("a request into handle {handle:#x}'s buffer was dropped unrun: its levels are not uploaded")
            }),
            (true, false) => self.premises.count(Premise::Unlanded, || {
                format!("a read into handle {handle:#x}'s buffer failed: its levels are not uploaded")
            }),
            (false, _) => {}
        }
        Some(whole)
    }

    /// The request holding `into` wrote its bytes (`ok`) or failed. Called before the request's status is written.
    /// Returns the buffer when this request completed it.
    pub fn landed(&self, into: Destination, ok: bool) -> Option<Whole> {
        let Destination::Buffer(mut hold) = into else { return None };
        if !std::ptr::eq(&*hold.shelf, self) {
            self.premises.count(Premise::Outside, || "a request into another shelf's read buffer landed here".into());
            return None;
        }
        let memory = hold.memory.take()?;
        self.end(memory, hold.from, hold.len, Some(ok))
    }

    /// A hold dropped unrun: the buffer's bytes fail; a buffer with a change reports `(handle, change)` through
    /// [`Shelf::take_unrun`].
    fn unrun(&self, memory: Arc<Memory>, from: usize, len: usize) {
        let Some(whole) = self.end(memory, from, len, None) else { return };
        if let Some(change) = whole.change {
            locked(&self.unrun_list).push((whole.handle, change));
            self.has_unrun.store(true, Release);
        }
        drop(whole);
    }

    /// The `(handle, change)` of buffers that ended unrun since the last call.
    pub fn take_unrun(&self) -> Vec<(u64, u64)> {
        if !self.has_unrun.load(Acquire) {
            return Vec::new();
        }
        let mut list = locked(&self.unrun_list);
        self.has_unrun.store(false, Relaxed);
        std::mem::take(&mut *list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    fn shelf() -> Arc<Shelf> {
        Arc::new(Shelf::new())
    }

    /// The request's first bytes, which is all the tests read back.
    fn write(into: &Destination) {
        if let Destination::Buffer(h) = into {
            // SAFETY: the hold's bytes, which this request alone writes (at least 16 of them in these tests).
            unsafe { std::ptr::write_bytes(h.at(), 0x5A, h.len().min(16)) };
        }
    }

    fn land(sh: &Shelf, into: Destination, ok: bool) -> Option<Whole> {
        write(&into);
        sh.landed(into, ok)
    }

    fn count(sh: &Shelf, kind: Premise) -> u64 {
        sh.premises.get(kind)
    }

    fn within<R: Send + 'static>(limit: Duration, f: impl FnOnce() -> R + Send + 'static) -> R {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        rx.recv_timeout(limit).expect("finished in time (no deadlock)")
    }

    fn is_empty(sh: &Shelf) -> bool {
        sh.shards.iter().all(|s| locked(&s.buffers).is_empty())
    }

    #[test]
    fn landed_pieces_join_and_bytes_brought_twice_count_once() {
        let mut landed = BTreeMap::new();
        assert_eq!(cover(&mut landed, 10, 20), (10, false));
        assert_eq!(cover(&mut landed, 30, 40), (10, false));
        assert_eq!(cover(&mut landed, 20, 30), (10, false));
        assert_eq!(landed.into_iter().collect::<Vec<_>>(), [(10, 40)]);
        let mut landed = BTreeMap::new();
        cover(&mut landed, 0, 16);
        assert_eq!(cover(&mut landed, 8, 24), (8, true));
        assert_eq!(cover(&mut landed, 0, 24), (0, true));
    }

    #[test]
    fn a_request_past_a_buffer_is_refused_and_title_memory_is_the_titles() {
        let sh = shelf();
        let title = [0u8; 64];
        assert!(matches!(sh.destination(title.as_ptr() as usize, 64), Destination::Title));
        let at = sh.open(1, Some(1), 0, 4096) as usize;
        assert!(matches!(sh.destination(at + 2048, 4096), Destination::Refused));
        assert!(matches!(sh.destination(at - 16, 32), Destination::Refused));
        assert!(matches!(sh.destination(super::super::handles::HANDLE as usize, 32), Destination::Refused));
        assert_eq!(count(&sh, Premise::Outside), 3);
        assert!(matches!(sh.destination(title.as_ptr() as usize, 64), Destination::Title));
        assert!(land(&sh, sh.destination(at, 4096), true).is_some());
    }

    /// a late read of a released address is a grave hit, refused, and nothing is written.
    #[test]
    fn a_request_into_a_freed_read_buffer_is_refused_and_other_memory_is_the_titles() {
        let sh = shelf();
        let stack = [0u8; 64];
        let heap = vec![0u8; 256];
        let title = |at: usize, len| matches!(sh.destination(at, len), Destination::Title);
        assert!(title(stack.as_ptr() as usize, 64));
        let at = sh.open(5, Some(1), 0, 0x3000) as usize;
        drop(land(&sh, sh.destination(at, 0x3000), true));
        assert_eq!((sh.buffered(), sh.freed_refused(), sh.graves()), (0, 0, 1));
        assert!(title(stack.as_ptr() as usize, 64), "a stack is the title's");
        assert!(title(heap.as_ptr() as usize, 256), "host memory is the title's");
        let outside = count(&sh, Premise::Outside);
        assert_eq!(sh.past(at + 0x1000, at + 0x1040), Past::Grave);
        assert!(matches!(sh.destination(at + 0x1000, 64), Destination::Refused));
        assert!(matches!(sh.destination(at - 16, 32), Destination::Refused), "straddling the grave");
        assert_eq!(sh.freed_refused(), 2);
        assert_eq!(count(&sh, Premise::Outside), outside + 2);
        let again = sh.open(6, Some(2), 0, 0x3000) as usize;
        let d = sh.destination(again, 0x3000);
        assert!(matches!(d, Destination::Buffer(_)));
        assert!(land(&sh, d, true).is_some());
    }

    #[test]
    fn a_buffer_is_refused_from_its_last_byte_and_its_grave_goes_with_the_oldest_kept_memory() {
        let sh = shelf();
        let big = KEPT_BYTES / 2 + 1;
        let let_go = |n: u64| {
            let at = sh.open(n, Some(n), 0, big) as usize;
            let d = sh.destination(at, big);
            write(&d);
            (at, sh.landed(d, true).expect("the buffer is whole"))
        };
        let (a, whole_a) = let_go(7);
        assert!(matches!(sh.destination(a, 16), Destination::Refused), "while held by the caller");
        drop(whole_a);
        assert!(matches!(sh.destination(a + big - 1, 16), Destination::Refused), "kept");
        assert_eq!(sh.graves(), 1);
        let (b, whole_b) = let_go(8);
        drop(whole_b);
        assert_eq!(sh.graves(), 1, "{a:#x}'s grave went");
        assert_eq!(sh.past(a, a + 16), Past::Gone);
        assert!(matches!(sh.destination(a, 16), Destination::Title));
        assert!(matches!(sh.destination(b, 16), Destination::Refused));
        assert_eq!(sh.freed_refused(), 3);
        assert_eq!(sh.past_graves(), 1, "{a:#x}, past its grave, counted");
    }

    #[test]
    fn a_request_naming_a_buffer_past_its_grave_is_title_memory_counted() {
        let sh = shelf();
        let big = KEPT_BYTES + 4096;
        let at = sh.open(9, Some(9), 0, big) as usize;
        let d = sh.destination(at, big);
        write(&d);
        drop(sh.landed(d, true).expect("whole"));
        assert_eq!(sh.graves(), 0, "evicted at once");
        let other = [0u8; 64];
        assert!(matches!(sh.destination(other.as_ptr() as usize, 64), Destination::Title));
        assert_eq!(sh.past_graves(), 0, "no buffer ever held it");
        assert!(matches!(sh.destination(at + big - 16, 16), Destination::Title));
        assert!(matches!(sh.destination(at, 8), Destination::Title));
        assert_eq!((sh.past_graves(), sh.freed_refused()), (2, 0));
    }

    #[test]
    fn graves_past_their_count_go_to_the_gone_set_oldest_first() {
        let sh = shelf();
        let mut starts = Vec::new();
        for n in 0..KEPT as u64 + 1 {
            let at = sh.open(n, None, 0, 4096) as usize;
            starts.push(at);
            drop(land(&sh, sh.destination(at, 4096), true));
        }
        assert_eq!(sh.graves(), KEPT as u64);
        assert_eq!(sh.past(starts[0], starts[0] + 8), Past::Gone, "the oldest went");
        assert_eq!(sh.past(starts[KEPT], starts[KEPT] + 8), Past::Grave, "the newest is kept");
        assert!(matches!(sh.destination(starts[0], 8), Destination::Title));
        assert_eq!(sh.past_graves(), 1);
        assert!(matches!(sh.destination(starts[KEPT], 8), Destination::Refused));
    }

    #[test]
    fn the_gone_set_keeps_its_cap_and_joins_the_nearer_neighbour() {
        let mut g = Gone::default();
        for i in 0..GONE_RANGES + 1 {
            g.add(0x10_0000 + i * 0x2000, 0x1000);
        }
        assert_eq!(g.len(), GONE_RANGES, "one pair joined");
        for i in 0..GONE_RANGES + 1 {
            let a = 0x10_0000 + i * 0x2000;
            assert!(g.meets(a, a + 1), "range {i} still said");
            assert!(g.meets(a + 0xFFF, a + 0x1000));
        }
        assert!(!g.meets(0, 0x10_0000));
        assert!(!g.meets(0x10_0000 + (GONE_RANGES + 1) * 0x2000 + 0x1000, usize::MAX));
        // Touching ranges join without counting against the cap.
        let mut g = Gone::default();
        g.add(0x1000, 0x1000);
        g.add(0x2000, 0x1000);
        assert_eq!(g.len(), 1);
    }

    #[test]
    fn bytes_brought_twice_count_once_and_a_buffer_completes_only_when_covered() {
        let sh = shelf();
        let at = sh.open(1, Some(1), 0, 4096) as usize;
        assert!(land(&sh, sh.destination(at, 2048), true).is_none());
        assert!(land(&sh, sh.destination(at, 2048), true).is_none());
        assert_eq!(count(&sh, Premise::Outside), 1);
        assert_eq!(sh.buffered(), 1, "4096 bytes said, 2048 covered: not complete");
        let whole = land(&sh, sh.destination(at + 2048, 2048), true).expect("covered");
        assert_eq!((whole.handle, whole.change, whole.offset), (1, Some(1), 0));
        assert!(!whole.failed);
        assert_eq!(sh.buffered(), 0);
    }

    #[test]
    fn a_buffer_whose_last_byte_lands_while_a_request_still_writes_it_waits_for_that_request() {
        let sh = shelf();
        let at = sh.open(1, Some(1), 0, 4096) as usize;
        let overlap = sh.destination(at, 2048);
        let (a, b) = (sh.destination(at, 2048), sh.destination(at + 2048, 2048));
        write(&a);
        assert!(sh.landed(a, true).is_none());
        write(&b);
        assert!(sh.landed(b, true).is_none(), "every byte landed, but a request still writes them");
        assert_eq!(count(&sh, Premise::Outside), 1, "the request still writing");
        assert_eq!(sh.buffered(), 1, "the buffer waits for it");
        assert!(matches!(sh.destination(at, 16), Destination::Refused), "no request names a buffer whose every byte has landed");
        assert_eq!(count(&sh, Premise::Outside), 2);
        write(&overlap);
        let whole = sh.landed(overlap, true).expect("the last request ended: the buffer is the caller's");
        assert_eq!(count(&sh, Premise::Outside), 2, "its overlap counted once");
        // SAFETY: the buffer is out of its Arc and every request ended; the first bytes were written.
        assert_eq!(unsafe { whole.memory.bytes() }[0], 0x5A);
        assert_eq!(sh.buffered(), 0);
    }

    #[test]
    fn a_request_dropped_unrun_fails_its_bytes_and_the_change_goes_on() {
        let sh = shelf();
        // The last request is dropped unrun: the buffer ends, failed, and its change is reported.
        let at = sh.open(7, Some(3), 0, 4096) as usize;
        let (ran, unrun) = (sh.destination(at, 2048), sh.destination(at + 2048, 2048));
        assert!(land(&sh, ran, true).is_none());
        drop(unrun);
        assert_eq!(sh.buffered(), 0, "the buffer ended, failed");
        assert_eq!(sh.take_unrun(), [(7, 3)]);
        assert!(sh.take_unrun().is_empty());
        assert_eq!(count(&sh, Premise::Unlanded), 1);
        // A request dropped unrun while another still writes: the buffer waits for it.
        let at = sh.open(8, Some(4), 0, 4096) as usize;
        let (unrun, last) = (sh.destination(at, 2048), sh.destination(at + 2048, 2048));
        drop(unrun);
        assert_eq!(sh.buffered(), 1, "a byte still to land");
        write(&last);
        let whole = sh.landed(last, true).expect("every byte accounted for");
        assert!(whole.failed, "failed: nothing to detile");
        assert_eq!(sh.buffered(), 0);
        // Not unrun by a hold dropped, so no report of its own: the caller has the Whole.
        assert!(sh.take_unrun().is_empty());
        drop(whole);
        // A hold still held when the buffer is covered by another request: it waits, then ends it.
        let at = sh.open(9, Some(5), 0, 4096) as usize;
        let unrun = sh.destination(at, 2048);
        assert!(land(&sh, sh.destination(at, 4096), true).is_none());
        assert_eq!(sh.buffered(), 1, "it waits for the request still holding it");
        drop(unrun);
        assert_eq!(sh.buffered(), 0);
        assert_eq!(sh.take_unrun(), [(9, 5)]);
    }

    #[test]
    fn holding_one_buffer_shard_does_not_block_another_shard_or_title_destination() {
        let sh = shelf();
        let a = sh.open(1, None, 0, 4096) as usize;
        let mut extras = Vec::new();
        let b = loop {
            let p = sh.open(2, None, 0, 4096) as usize;
            if buffer_shard_of(p) != buffer_shard_of(a) {
                break p;
            }
            extras.push(p);
        };
        for p in extras {
            drop(land(&sh, sh.destination(p, 4096), true));
        }
        let (held_tx, held_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let holder = {
            let sh = sh.clone();
            std::thread::spawn(move || {
                let _g = locked(&sh.shards[buffer_shard_of(a)].buffers);
                held_tx.send(()).expect("the test waits");
                let _ = go_rx.recv_timeout(Duration::from_secs(30));
            })
        };
        held_rx.recv().expect("holder acquired buffer shard a");
        {
            let sh = sh.clone();
            within(Duration::from_secs(5), move || {
                assert!(matches!(sh.destination(0x1000, 4096), Destination::Title));
                let d = sh.destination(b, 4096);
                assert!(matches!(d, Destination::Buffer(_)));
                drop(land(&sh, d, true));
            });
        }
        go_tx.send(()).expect("holder waits");
        holder.join().expect("holder released");
        drop(land(&sh, sh.destination(a, 4096), true));
        assert!(is_empty(&sh));
    }

    #[test]
    fn title_destination_inside_global_span_skips_buffer_shards_whose_span_excludes_it() {
        let sh = shelf();
        let mut ptrs = Vec::new();
        let mut dummies: Vec<Vec<u8>> = Vec::new();
        let (lo, hi, probe) = loop {
            let p = sh.open(1, None, 0, 4096) as usize;
            ptrs.push(p);
            dummies.push(vec![0u8; 4096]);
            let lo = *ptrs.iter().min().expect("one");
            let hi = *ptrs.iter().max().expect("one");
            if buffer_shard_of(lo) != buffer_shard_of(hi)
                && let Some(probe) =
                    dummies.iter().map(|d| d.as_ptr() as usize).find(|&addr| addr >= lo + 4096 && addr + 64 <= hi)
            {
                break (lo, hi, probe);
            }
        };
        for p in ptrs {
            if p != lo && p != hi {
                drop(land(&sh, sh.destination(p, 4096), true));
            }
        }
        let (held_tx, held_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let holder = {
            let sh = sh.clone();
            std::thread::spawn(move || {
                let _g = locked(&sh.shards[buffer_shard_of(lo)].buffers);
                held_tx.send(()).expect("the test waits");
                let _ = go_rx.recv_timeout(Duration::from_secs(30));
            })
        };
        held_rx.recv().expect("holder acquired shard lo");
        {
            let sh = sh.clone();
            within(Duration::from_secs(5), move || {
                assert!(matches!(sh.destination(probe, 64), Destination::Title));
            });
        }
        go_tx.send(()).expect("holder waits");
        holder.join().expect("holder released");
        drop(dummies);
        drop(land(&sh, sh.destination(lo, 4096), true));
        drop(land(&sh, sh.destination(hi, 4096), true));
        assert!(is_empty(&sh));
    }

    #[test]
    fn eight_storage_workers_land_every_read_and_leave_consistent_state() {
        let sh = shelf();
        let sh2 = sh.clone();
        within(Duration::from_secs(120), move || {
            let queue = Mutex::new(Vec::<Destination>::new());
            let done = AtomicBool::new(false);
            std::thread::scope(|s| {
                for _ in 0..8 {
                    s.spawn(|| loop {
                        let job = locked(&queue).pop();
                        match job {
                            Some(d) => {
                                write(&d);
                                let _ = sh2.landed(d, true);
                            }
                            None if done.load(Acquire) => break,
                            None => std::thread::yield_now(),
                        }
                    });
                }
                let mut rng = 0x9E37_79B9_7F4A_7C15u64;
                for n in 0..400u64 {
                    rng ^= rng << 13;
                    rng ^= rng >> 7;
                    rng ^= rng << 17;
                    let len = 1 + (rng % (24 << 10)) as usize;
                    let at = sh2.open(n, Some(n), 0, len) as usize;
                    let mut dests = Vec::new();
                    for from in (0..len).step_by(4096) {
                        dests.push(sh2.destination(at + from, 4096.min(len - from)));
                    }
                    locked(&queue).extend(dests);
                }
                while !locked(&queue).is_empty() {
                    std::thread::yield_now();
                }
                done.store(true, Release);
            });
        });
        assert_eq!(sh.buffered(), 0, "every buffer registered was landed and ended");
        assert!(is_empty(&sh));
        for kind in Premise::ALL {
            assert_eq!(count(&sh, kind), 0, "premise {}", kind.name());
        }
        assert_eq!(sh.read_bytes(), 0);
    }
}
