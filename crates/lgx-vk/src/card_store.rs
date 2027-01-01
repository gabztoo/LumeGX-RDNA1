//! Card memory under chosen title pages: where it comes from, and what is copied into it when.
//!
//! The title's bytes stay in RAM, always. A range moved to the card has a second copy of them in a [`SLAB`], and the
//! card's page table shows that copy at the title's address. [`State`] keeps the books and holds no Vulkan call, so that
//! it is tested without a card; [`make_slab`], [`free_slab`] and [`record`] are the calls.
//!
//! - Memory is granted by [`GRANT`]: one grant for each 2 MiB of title addresses that has a moved page, each page at its
//!   own place in it, so that neighbours in the title are neighbours on the card. Or by the page ([`State::by_page`]).
//! - Copies go to the slab's own buffer, never to the title's address: one still under way when a page goes back to RAM
//!   cannot land in the title's memory.
//! - Copies and later writes are one queue, in the order they were told. [`State::take`] hands out what is due;
//!   [`State::sent`] and [`State::done`] follow it over the card. What was taken and never sent is queued again.
//! - A grant is used again only once the card is past a submission that followed its last page's going back: that one
//!   ran behind the bind that took the page away, and behind every copy into it.

use std::collections::{BTreeMap, VecDeque};

use ash::vk;

use crate::mem::PAGE;
use crate::queues::Shared;
use crate::{Device, Error, Result};

mod pages;

use pages::Pages;

/// Title addresses one grant serves, and its size.
pub const GRANT: u64 = 2 << 20;
/// Taken from the driver at a time. Small, so that one is soon empty and can go back.
pub const SLAB: u64 = 16 << 20;
/// The bits of a slab's grants.
const ALL_FREE: u32 = (1 << (SLAB / GRANT)) - 1;
/// Writes told after the first copy wait here for their submission.
pub const RING: u64 = 32 << 20;
/// A larger write is copied from the title's RAM instead, as that is when the card gets to it.
pub const SNAP: u64 = 256 << 10;
/// The card's bytes come back through this to be compared (`LGX_MEM_DRIFT`).
pub const BACK: u64 = 64 << 20;
/// Queued copies looked at, from the newest, for one that brings a write along anyway.
const LOOK_BACK: usize = 64;

/// Pages of a title range and the card memory to show there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shown {
    pub at: u64,
    pub len: u64,
    pub memory: vk::DeviceMemory,
    pub offset: u64,
}

/// A part of the title's RAM as the card copies from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Source {
    pub buffer: vk::Buffer,
    pub offset: u64,
    pub len: u64,
}

/// What to record, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Copy { src: vk::Buffer, src_offset: u64, dst: vk::Buffer, dst_offset: u64, len: u64 },
    /// Copies before it are done before copies after it.
    Barrier,
    /// Copies before it are seen by the CPU once the submission is done.
    ToCpu,
}

/// Why a range was not moved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// No free grant: none made yet, or the budget is spent.
    Room,
    /// Its pages are moved already, or its grant failed a bind.
    Pages,
    /// A bind failed, or the card's budget is overrun: nothing more is moved.
    Stopped,
}

/// A block from the driver and the plain buffer over it.
#[derive(Clone, Copy, Debug)]
pub struct Slab {
    pub memory: vk::DeviceMemory,
    pub buffer: vk::Buffer,
    /// One bit for each free grant.
    free: u32,
}

impl Slab {
    pub fn new(memory: vk::DeviceMemory, buffer: vk::Buffer) -> Slab {
        Slab { memory, buffer, free: ALL_FREE }
    }
}

/// A grant in use.
#[derive(Clone, Copy, Debug)]
struct Grant {
    slab: usize,
    index: u32,
    /// One bit for each page shown.
    used: u32,
    /// Of those, the ones no range is placed in ([`State::keep`]), and of these the ones [`State::aged`] has met before.
    kept: u32,
    old: u32,
    /// A bind of it failed: the driver may still make it, so its memory serves nothing else, ever.
    bad: bool,
}

/// A grant whose last page went back, until nothing on the card can touch it. By the page: `n` pages from `index` on,
/// counted from the first slab's start.
#[derive(Clone, Copy, Debug)]
struct Resting {
    slab: usize,
    index: u32,
    n: u32,
    /// The batch taken after it began to rest.
    after: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Src {
    Ram(vk::Buffer, u64),
    /// Offset in the ring, and the slice to give back.
    Ring(u64, u64),
}

/// A placed range nobody is shown before its first copy is on the card ([`State::follow`]).
#[derive(Debug)]
struct Followed {
    at: u64,
    len: u64,
    shown: Vec<Shown>,
    /// The batch its copy is in, and whether the card is past it.
    batch: Option<u64>,
    done: bool,
}

/// A copy to title address `at` of a moved range; never across two grants.
#[derive(Clone, Copy, Debug)]
struct Op {
    at: u64,
    len: u64,
    from: Src,
    /// Cancelled after it was taken: not queued again if the recording is never sent.
    gone: bool,
}

/// Card bytes on their way back, or ready to be compared: title address, length, offset in the read-back ring, slice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Back {
    pub at: u64,
    pub len: u64,
    pub offset: u64,
    slice: u64,
}

/// A buffer handed out front to back, round and round.
pub struct Ring {
    buffer: vk::Buffer,
    ptr: *mut u8,
    len: u64,
    head: u64,
    tail: u64,
    /// Slices from the oldest: where each ends, and whether it was given back.
    slices: VecDeque<(u64, bool)>,
    /// The number of the oldest.
    first: u64,
}

// SAFETY: the pointer is to memory of the ring's own, used under its owner's lock.
unsafe impl Send for Ring {}

impl Ring {
    /// Over `len` bytes the CPU sees at `ptr` and the card as `buffer`; both must outlive it.
    pub fn new(buffer: vk::Buffer, ptr: *mut u8, len: u64) -> Ring {
        Ring { buffer, ptr, len, head: 0, tail: 0, slices: VecDeque::new(), first: 0 }
    }

    pub fn at(&self, offset: u64) -> *mut u8 {
        self.ptr.wrapping_add(offset as usize)
    }

    /// `len` bytes in one piece: their offset and the slice's number.
    fn take(&mut self, len: u64) -> Option<(u64, u64)> {
        let len = len.next_multiple_of(16);
        if self.slices.is_empty() {
            (self.head, self.tail) = (0, 0);
        }
        let at = if self.head % self.len + len > self.len { self.head.next_multiple_of(self.len) } else { self.head };
        if len > self.len || at + len - self.tail > self.len {
            return None;
        }
        self.head = at + len;
        self.slices.push_back((self.head, false));
        Some((at % self.len, self.first + self.slices.len() as u64 - 1))
    }

    fn give(&mut self, slice: u64) {
        let Some(s) = slice.checked_sub(self.first).and_then(|i| self.slices.get_mut(i as usize)) else { return };
        s.1 = true;
        while let Some(&(end, true)) = self.slices.front() {
            self.slices.pop_front();
            self.tail = end;
            self.first += 1;
        }
    }
}

/// What the store has done, in total.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Bytes copied from the title's RAM, and from the ring.
    pub ram_bytes: u64,
    pub ring_bytes: u64,
    pub copies: u64,
    /// Writes a queued copy brought along, and writes that did not fit the ring or were too large for it.
    pub merged: u64,
    pub from_ram: u64,
    /// Copies cancelled, and recordings never sent.
    pub cancelled: u64,
    pub unsent: u64,
    /// Grants (or pages) that failed a bind and serve nothing any more.
    pub unusable: u64,
}

/// What is moved and what is still to be copied. One thread at a time (its owner's lock).
pub struct State {
    slabs: Vec<Option<Slab>>,
    /// Grants in use, by the 2 MiB of title addresses they serve.
    grants: BTreeMap<u64, Grant>,
    /// What serves in place of the grants ([`State::by_page`]).
    pages: Option<Pages>,
    resting: Vec<Resting>,
    followed: Vec<Followed>,
    queue: VecDeque<Op>,
    checks: VecDeque<(u64, u64)>,
    /// The batch taken and not yet sent.
    hand: Option<(u64, Vec<Op>, Vec<Back>)>,
    /// Batches taken and not done: what each gives back then.
    flying: BTreeMap<u64, (Vec<u64>, Vec<Back>)>,
    next: u64,
    ring: Ring,
    back: Option<Ring>,
    ready: Vec<Back>,
    /// Nothing more is moved (a failed bind).
    failed: bool,
    counts: Counts,
    fold_writes: bool,
}

/// `[at, at + len)` cut where a grant ends.
fn by_grant(at: u64, len: u64) -> impl Iterator<Item = (u64, u64)> {
    let end = at + len;
    let mut cur = at;
    std::iter::from_fn(move || {
        (cur < end).then(|| {
            let n = ((cur / GRANT + 1) * GRANT).min(end) - cur;
            cur += n;
            (cur - n, n)
        })
    })
}

/// The bits of the pages `[at, at + len)` in their grant.
fn page_bits(at: u64, len: u64) -> u32 {
    let (first, n) = ((at % GRANT / PAGE) as u32, len.div_ceil(PAGE) as u32);
    (if n >= 32 { u32::MAX } else { (1 << n) - 1 }) << first
}

/// The runs of set bits, as offsets and lengths in the grant.
fn runs(mut bits: u32) -> impl Iterator<Item = (u64, u64)> {
    std::iter::from_fn(move || {
        (bits != 0).then(|| {
            let first = bits.trailing_zeros();
            let n = (bits >> first).trailing_ones();
            bits &= !(((1u64 << n) - 1) << first) as u32;
            (u64::from(first) * PAGE, u64::from(n) * PAGE)
        })
    })
}

impl State {
    /// `ring` takes the writes; `back`, if the card's copies are to be compared, what comes back.
    pub fn new(ring: Ring, back: Option<Ring>) -> State {
        State {
            slabs: Vec::new(),
            grants: BTreeMap::new(),
            pages: None,
            resting: Vec::new(),
            followed: Vec::new(),
            queue: VecDeque::new(),
            checks: VecDeque::new(),
            hand: None,
            flying: BTreeMap::new(),
            next: 1,
            ring,
            back,
            ready: Vec::new(),
            failed: false,
            counts: Counts::default(),
            fold_writes: false,
        }
    }

    /// Permit later writes to update a snapshot until recording takes it.
    pub fn fold_writes(mut self, enabled: bool) -> Self {
        self.fold_writes = enabled;
        self
    }

    /// Hands out memory by the page and not by whole grants. Before the first slab.
    pub fn by_page(mut self, enabled: bool) -> Self {
        debug_assert!(self.slabs.is_empty());
        self.pages = enabled.then(Pages::default);
        self
    }

    pub fn counts(&self) -> Counts {
        self.counts
    }

    // --- Slabs and grants ----------------------------------------------------------------------------------------

    pub fn add_slab(&mut self, slab: Slab) {
        let i = self.slabs.iter().position(Option::is_none).unwrap_or_else(|| {
            self.slabs.push(None);
            self.slabs.len() - 1
        });
        self.slabs[i] = Some(slab);
        if let Some(p) = &mut self.pages {
            p.add_slab(i);
        }
    }

    /// Slabs held, free grants in them (by the page: what is free, in grants), and slabs wholly free.
    pub fn slabs(&self) -> (usize, usize, usize) {
        if let Some(p) = &self.pages {
            let empty = (0..self.slabs.len()).filter(|&i| p.free_in(i) == pages::IN_SLAB).count();
            return (self.slabs.iter().flatten().count(), (p.free() * PAGE / GRANT) as usize, empty);
        }
        let held = self.slabs.iter().flatten();
        held.fold((0, 0, 0), |(n, free, empty), s| (n + 1, free + s.free.count_ones() as usize, empty + usize::from(s.free == ALL_FREE)))
    }

    /// Bytes free in the slabs.
    pub fn free_bytes(&self) -> u64 {
        self.pages.as_ref().map_or_else(|| self.slabs().1 as u64 * GRANT, |p| p.free() * PAGE)
    }

    /// Whether the whole pages `[at, at + len)` could be placed now, none of them having card memory, with `spare` bytes
    /// left free.
    pub fn fits(&self, at: u64, len: u64, spare: u64) -> bool {
        if self.failed {
            return false;
        }
        if let Some(p) = &self.pages {
            return p.fits(at, len, spare);
        }
        let mut new = 0;
        for (s, n) in by_grant(at, len) {
            match self.grants.get(&(s / GRANT)) {
                Some(g) if g.bad || g.used & page_bits(s, n) != 0 => return false,
                Some(_) => {}
                None => new += GRANT,
            }
        }
        // (A range that needs no new grant takes nothing from what is spare.)
        new == 0 || self.free_bytes() >= new + spare
    }

    /// Chooses a slab to be emptied, if none is: the one with the most room, whose pages in use find room in the others
    /// with `floor` bytes left. Nothing is placed in it from now on, and once it is wholly free [`State::take_empty`]
    /// gives it whatever it is to keep. Its pages in use, as title addresses: the owner moves what lies there. (By the page
    /// only.)
    pub fn emptying(&mut self, floor: u64) -> Vec<(u64, u64)> {
        match &mut self.pages {
            Some(p) if !self.failed => {
                let there = self.slabs.iter().enumerate().filter(|(_, s)| s.is_some()).map(|(i, _)| i);
                p.close(there, floor);
                p.in_closed()
            }
            _ => Vec::new(),
        }
    }

    /// Takes out the wholly free slabs beyond `keep`, for [`free_slab`].
    pub fn take_empty(&mut self, keep: usize) -> Vec<Slab> {
        let mut spare = keep;
        let mut out = Vec::new();
        for (i, slot) in self.slabs.iter_mut().enumerate() {
            let empty = |s: &Slab| self.pages.as_ref().map_or(s.free == ALL_FREE, |p| p.free_in(i) == pages::IN_SLAB);
            let closed = self.pages.as_ref().is_some_and(|p| p.closed() == Some(i));
            if slot.as_ref().is_some_and(empty) {
                if spare > 0 && !closed {
                    spare -= 1;
                } else {
                    out.extend(slot.take());
                    if let Some(p) = &mut self.pages {
                        p.remove_slab(i);
                    }
                }
            }
        }
        out
    }

    /// A free grant of the fullest slab that has one.
    fn grant(&mut self) -> Option<(usize, u32)> {
        let (i, slab) = self.slabs.iter_mut().enumerate().filter_map(|(i, s)| Some((i, s.as_mut()?))).filter(|(_, s)| s.free != 0).min_by_key(|(_, s)| s.free.count_ones())?;
        let index = slab.free.trailing_zeros();
        slab.free &= !(1 << index);
        Some((i, index))
    }

    /// Gives the whole pages `[at, at + len)` card memory and queues the copy of `ram` (their bytes, in order) into it.
    /// All of them or none. The caller shows what it answers with.
    pub fn place(&mut self, at: u64, len: u64, ram: &[Source]) -> std::result::Result<Vec<Shown>, Refused> {
        debug_assert!(at.is_multiple_of(PAGE) && len.is_multiple_of(PAGE) && len > 0);
        if self.failed {
            return Err(Refused::Stopped);
        }
        if let Some(p) = &mut self.pages {
            let slabs = &self.slabs;
            let of = |(first, memory, n): (u64, u32, u32)| {
                let slab = slabs[(memory / pages::IN_SLAB) as usize].expect("a slab with a page in use stays");
                Shown { at: first * PAGE, len: u64::from(n) * PAGE, memory: slab.memory, offset: u64::from(memory % pages::IN_SLAB) * PAGE }
            };
            let shown = p.place(at, len)?.into_iter().map(of).collect();
            self.copy_ram(at, 0, len, ram);
            return Ok(shown);
        }
        let mut new = 0;
        for (s, n) in by_grant(at, len) {
            match self.grants.get(&(s / GRANT)) {
                Some(g) if g.bad || g.used & !g.kept & page_bits(s, n) != 0 => return Err(Refused::Pages),
                Some(_) => {}
                None => new += 1,
            }
        }
        if new > self.slabs().1 {
            return Err(Refused::Room);
        }
        let mut shown = Vec::new();
        for (s, n) in by_grant(at, len) {
            if !self.grants.contains_key(&(s / GRANT)) {
                let (slab, index) = self.grant().expect("counted above");
                self.grants.insert(s / GRANT, Grant { slab, index, used: 0, kept: 0, old: 0, bad: false });
            }
            let g = self.grants.get_mut(&(s / GRANT)).expect("there or just made");
            // (Kept pages show this memory already.)
            let bits = page_bits(s, n);
            let bare = bits & !g.kept;
            g.used |= bits;
            g.kept &= !bits;
            g.old &= !bits;
            let slab = self.slabs[g.slab].expect("a slab with a grant in use stays");
            let base = s - s % GRANT;
            shown.extend(runs(bare).map(|(first, len)| Shown { at: base + first, len, memory: slab.memory, offset: u64::from(g.index) * GRANT + first }));
        }
        self.copy_ram(at, 0, len, ram);
        Ok(shown)
    }

    /// The pages of a placed range show RAM again, or will before the next submission: its copies are cancelled, and a
    /// grant with no page left rests.
    pub fn unplace(&mut self, at: u64, len: u64) {
        self.cancel(at, len);
        self.checks.retain(|&(s, n)| s + n <= at || at + len <= s);
        self.followed.retain(|f| f.at + f.len <= at || at + len <= f.at);
        if let Some(p) = &mut self.pages {
            let rest = |(index, n): (u32, u32)| Resting { slab: (index / pages::IN_SLAB) as usize, index, n, after: None };
            self.resting.extend(p.unplace(at, len).into_iter().map(rest));
            return;
        }
        for (s, n) in by_grant(at, len) {
            let Some(g) = self.grants.get_mut(&(s / GRANT)) else { continue };
            g.used &= !page_bits(s, n);
            g.kept &= g.used;
            g.old &= g.used;
            if g.used == 0 && !g.bad {
                self.resting.push(Resting { slab: g.slab, index: g.index, n: 1, after: None });
                self.grants.remove(&(s / GRANT));
            }
        }
    }

    /// [`State::unplace`] for a part of the range placed at `whole`, whose bytes are `ram`; the rest of it stays, and what
    /// was still to be copied into the rest is.
    pub fn take_out(&mut self, at: u64, len: u64, whole: u64, ram: &[Source]) {
        let end = at + len;
        let hand = self.hand.iter().flat_map(|(_, ops, _)| ops).filter(|o| !o.gone);
        let cut: Vec<(u64, u64)> = hand.chain(&self.queue).map(|o| (o.at, o.at + o.len)).filter(|&(s, e)| s < end && at < e).collect();
        self.unplace(at, len);
        for (s, e) in cut {
            for (s, e) in [(s, at), (end, e)] {
                if s < e {
                    self.copy_ram(whole, s - whole, e - s, ram);
                }
            }
        }
    }

    /// The range just placed is in use: it was read from RAM before and is until its copy is on the card. It is named by
    /// [`State::followed`] then, with what `place` answered, and is to be shown only after that.
    pub fn follow(&mut self, at: u64, len: u64, shown: Vec<Shown>) {
        self.followed.push(Followed { at, len, shown, batch: None, done: false });
    }

    /// Ranges whose first copy the card has made, each once. Writes told since are in front of all work that follows them,
    /// as with any placed range.
    pub fn followed(&mut self) -> Vec<(u64, u64, Vec<Shown>)> {
        self.followed.extract_if(.., |f| f.done).map(|f| (f.at, f.len, f.shown)).collect()
    }

    /// Whether [`State::followed`] has any.
    pub fn arrived(&self) -> bool {
        self.followed.iter().any(|f| f.done)
    }

    /// The card is past the placed range `[at, at + len)`, and its pages stay as they are, for the next one placed there:
    /// that takes a copy and no change of pages. Nobody may read them until then. False: they have to show RAM.
    pub fn keep(&mut self, at: u64, len: u64) -> bool {
        let good = |(s, n): (u64, u64)| self.grants.get(&(s / GRANT)).is_some_and(|g| !g.bad && g.used & page_bits(s, n) == page_bits(s, n));
        if self.failed || !self.pages.as_mut().map_or_else(|| by_grant(at, len).all(good), |p| p.keep(at, len)) {
            return false;
        }
        self.cancel(at, len);
        self.checks.retain(|&(s, n)| s + n <= at || at + len <= s);
        for (s, n) in by_grant(at, len) {
            if let Some(g) = self.grants.get_mut(&(s / GRANT)) {
                g.kept |= page_bits(s, n);
                g.old &= !page_bits(s, n);
            }
        }
        true
    }

    /// The kept pages in `[at, at + len)`. They stay kept until [`State::unplace`].
    pub fn kept(&self, at: u64, len: u64) -> Vec<(u64, u64)> {
        if let Some(p) = &self.pages {
            return p.kept(at, len);
        }
        let of = |(s, n): (u64, u64)| {
            let bits = self.grants.get(&(s / GRANT)).map_or(0, |g| g.kept & page_bits(s, n));
            runs(bits).map(move |(first, len)| (s - s % GRANT + first, len))
        };
        by_grant(at, len).flat_map(of).collect()
    }

    /// The pages kept since the call before this one, or `all`.
    pub fn aged(&mut self, all: bool) -> Vec<(u64, u64)> {
        if let Some(p) = &mut self.pages {
            return p.aged(all);
        }
        let mut out = Vec::new();
        for (&k, g) in &mut self.grants {
            let due = if all { g.kept } else { g.kept & g.old };
            g.old = g.kept;
            out.extend(runs(due).map(|(first, len)| (k * GRANT + first, len)));
        }
        out
    }

    /// The bind of a range just placed failed: its grants are never used again.
    pub fn condemn(&mut self, at: u64, len: u64) {
        if let Some(p) = &mut self.pages {
            self.counts.unusable += p.condemn(Some((at, len)));
        }
        for (s, _) in by_grant(at, len) {
            if let Some(g) = self.grants.get_mut(&(s / GRANT)) {
                self.counts.unusable += u64::from(!g.bad);
                g.bad = true;
            }
        }
        self.unplace(at, len);
    }

    /// Binds that were queued failed, and nobody can say which: nothing more is moved, no grant in use or at rest is
    /// used again. What is moved keeps its copies, which are right wherever its pages show the card, and its RAM, which
    /// is right wherever they do not.
    pub fn bind_failed(&mut self) {
        self.failed = true;
        self.followed.clear();
        if let Some(p) = &mut self.pages {
            self.counts.unusable += p.condemn(None);
        }
        for g in self.grants.values_mut() {
            self.counts.unusable += u64::from(!g.bad);
            g.bad = true;
        }
        self.counts.unusable += self.resting.iter().map(|r| u64::from(r.n)).sum::<u64>();
        self.resting.clear();
    }

    pub fn failed(&self) -> bool {
        self.failed
    }

    // --- Copies ----------------------------------------------------------------------------------------------------

    /// Queues the copy of `[skip, skip + len)` of the range at `at`, whose bytes are `ram`.
    fn copy_ram(&mut self, at: u64, skip: u64, len: u64, ram: &[Source]) {
        let (from, to) = (skip, skip + len);
        let mut start = 0;
        for r in ram {
            let (s, e) = (start.max(from), (start + r.len).min(to));
            if s < e {
                for (piece, n) in by_grant(at + s, e - s) {
                    self.queue.push_back(Op { at: piece, len: n, from: Src::Ram(r.buffer, r.offset + (piece - at - start)), gone: false });
                }
            }
            start += r.len;
        }
    }

    /// The CPU wrote `len` bytes at `skip` of the placed range at `at`, whose bytes the card sees as `ram` and the CPU at
    /// `cpu`. Work submitted from now on reads them, work submitted before the old ones.
    ///
    /// # Safety
    /// `cpu + skip` is readable for `len` bytes.
    pub unsafe fn write(&mut self, at: u64, skip: u64, len: u64, cpu: *const u8, ram: &[Source]) {
        for (s, n) in by_grant(at + skip, len) {
            // The newest copy still queued over these bytes, if it reads the title's RAM, brings them as they are now.
            // (Any older one would be followed by one that brings older bytes.)
            let newest = self.queue.iter().rev().take(LOOK_BACK).find(|o| o.at < s + n && s < o.at + o.len);
            if let Some(o) = newest.filter(|o| o.at <= s && s + n <= o.at + o.len) {
                match o.from {
                    Src::Ram(..) => {
                        self.counts.merged += 1;
                        continue;
                    }
                    Src::Ring(offset, _) if self.fold_writes => {
                        // SAFETY: only queued slices are editable. The newest overlapping
                        // snapshot covers the write, and the caller owns these source bytes.
                        let dst = offset + (s - o.at);
                        unsafe { std::ptr::copy_nonoverlapping(cpu.add((s - at) as usize), self.ring.at(dst), n as usize) };
                        self.counts.merged += 1;
                        continue;
                    }
                    _ => {}
                }
            }
            let slice = if n <= SNAP { self.ring.take(n) } else { None };
            match slice {
                Some((offset, slice)) => {
                    // SAFETY: the caller's, for the source; the ring's slice is this write's alone.
                    unsafe { std::ptr::copy_nonoverlapping(cpu.add((s - at) as usize), self.ring.at(offset), n as usize) };
                    self.queue.push_back(Op { at: s, len: n, from: Src::Ring(offset, slice), gone: false });
                }
                None => {
                    self.counts.from_ram += 1;
                    self.copy_ram(at, s - at, n, ram);
                }
            }
        }
    }

    /// Drops the copies into `[at, at + len)` that are not on the card yet.
    pub fn cancel(&mut self, at: u64, len: u64) {
        let State { queue, ring, counts, hand, .. } = self;
        let inside = |o: &Op| o.at < at + len && at < o.at + o.len;
        queue.retain(|o| {
            if !inside(o) {
                return true;
            }
            counts.cancelled += 1;
            if let Src::Ring(_, slice) = o.from {
                ring.give(slice);
            }
            false
        });
        if let Some((_, ops, _)) = hand {
            for o in ops.iter_mut() {
                o.gone |= inside(o);
            }
        }
    }

    /// Whether anything waits for a submission.
    pub fn due(&self) -> bool {
        !self.queue.is_empty() || !self.checks.is_empty() || self.hand.is_some() || self.resting.iter().any(|r| r.after.is_none())
    }

    /// Queues the copy of the placed bytes `[at, at + len)` back to the CPU; [`State::ready`] has them once done.
    pub fn check(&mut self, at: u64, len: u64) {
        self.checks.push_back((at, len));
    }

    /// The slab buffer and offset behind title address `at`, and how many of the `len` bytes from there (which lie in one
    /// grant) lie there in one piece.
    fn slab_at(&self, at: u64, len: u64) -> Option<(vk::Buffer, u64, u64)> {
        if let Some(p) = &self.pages {
            let (slab, offset, n) = p.memory_at(at, len)?;
            return Some((self.slabs[slab]?.buffer, offset, n));
        }
        let g = self.grants.get(&(at / GRANT))?;
        Some((self.slabs[g.slab]?.buffer, u64::from(g.index) * GRANT + at % GRANT, len))
    }

    /// A copy cut where the card memory it goes to is not in one piece.
    fn pieces(&self, o: &Op) -> Vec<(Op, vk::Buffer, u64)> {
        let (mut out, mut skip) = (Vec::with_capacity(1), 0);
        while skip < o.len {
            let Some((buffer, offset, n)) = self.slab_at(o.at + skip, o.len - skip) else {
                debug_assert!(false, "a copy outlived its range");
                break;
            };
            let from = match o.from {
                Src::Ram(b, at) => Src::Ram(b, at + skip),
                Src::Ring(at, slice) => Src::Ring(at + skip, slice),
            };
            out.push((Op { at: o.at + skip, len: n, from, gone: o.gone }, buffer, offset));
            skip += n;
        }
        out
    }

    /// Everything due, to be recorded in front of a submission, behind a barrier against all work before it and in front
    /// of one for all work after it. `None`: nothing. A submission that only lets grants rest has no steps.
    pub fn take(&mut self) -> Option<Vec<Step>> {
        self.unsent();
        if !self.due() {
            return None;
        }
        let batch = self.next;
        self.next += 1;
        let ops: Vec<Op> = self.queue.drain(..).collect();
        let mut steps: Vec<Step> = Vec::new();
        // Where the copies since the last barrier write: start -> end, by slab buffer.
        let mut group: BTreeMap<(vk::Buffer, u64), u64> = BTreeMap::new();
        let pieces: Vec<_> = ops.iter().flat_map(|o| self.pieces(o)).collect();
        for (o, dst, dst_offset) in pieces {
            let (src, src_offset) = match o.from {
                Src::Ram(buffer, offset) => {
                    self.counts.ram_bytes += o.len;
                    (buffer, offset)
                }
                Src::Ring(offset, _) => {
                    self.counts.ring_bytes += o.len;
                    (self.ring.buffer, offset)
                }
            };
            self.counts.copies += 1;
            let end = dst_offset + o.len;
            let before = group.range((dst, 0)..(dst, end)).next_back();
            if before.is_some_and(|(_, &e)| e > dst_offset) {
                steps.push(Step::Barrier);
                group.clear();
            }
            group.insert((dst, dst_offset), end);
            match steps.last_mut() {
                Some(Step::Copy { src: s, src_offset: so, dst: d, dst_offset: to, len }) if *s == src && *d == dst && *so + *len == src_offset && *to + *len == dst_offset => *len += o.len,
                _ => steps.push(Step::Copy { src, src_offset, dst, dst_offset, len: o.len }),
            }
        }
        let backs = self.take_checks(&mut steps);
        for r in &mut self.resting {
            r.after.get_or_insert(batch);
        }
        for f in &mut self.followed {
            f.batch.get_or_insert(batch);
        }
        self.flying.insert(batch, (Vec::new(), Vec::new()));
        self.hand = Some((batch, ops, backs));
        Some(steps)
    }

    /// The copies back that fit the read-back ring now; the rest stays for the next submission.
    fn take_checks(&mut self, steps: &mut Vec<Step>) -> Vec<Back> {
        let mut backs = Vec::new();
        while let Some(&(at, len)) = self.checks.front() {
            let n = by_grant(at, len).next().map_or(0, |(_, n)| n);
            let (Some((src, src_offset, n)), Some(ring)) = (self.slab_at(at, n), self.back.as_mut()) else {
                self.checks.pop_front();
                continue;
            };
            let Some((offset, slice)) = ring.take(n) else { break };
            if backs.is_empty() {
                steps.push(Step::Barrier);
            }
            steps.push(Step::Copy { src, src_offset, dst: ring.buffer, dst_offset: offset, len: n });
            backs.push(Back { at, len: n, offset, slice });
            match len - n {
                0 => drop(self.checks.pop_front()),
                left => self.checks[0] = (at + n, left),
            }
        }
        if !backs.is_empty() {
            steps.push(Step::ToCpu);
        }
        backs
    }

    /// What was taken last is on the card's queue: its batch, for [`State::done`] once the card is past it.
    pub fn sent(&mut self) -> Option<u64> {
        let (batch, ops, backs) = self.hand.take()?;
        let slices = ops.iter().filter_map(|o| if let Src::Ring(_, s) = o.from { Some(s) } else { None }).collect();
        self.flying.insert(batch, (slices, backs));
        Some(batch)
    }

    /// What was taken last never went to the card: its copies are due again, in front, less those cancelled since.
    fn unsent(&mut self) {
        let Some((batch, ops, backs)) = self.hand.take() else { return };
        self.counts.unsent += 1;
        self.flying.remove(&batch);
        for r in self.resting.iter_mut().filter(|r| r.after == Some(batch)) {
            r.after = None;
        }
        for f in self.followed.iter_mut().filter(|f| f.batch == Some(batch)) {
            f.batch = None;
        }
        for o in ops.into_iter().rev() {
            match o.from {
                Src::Ring(_, slice) if o.gone => self.ring.give(slice),
                _ if o.gone => {}
                _ => self.queue.push_front(o),
            }
        }
        for b in backs.into_iter().rev() {
            if let Some(ring) = &mut self.back {
                ring.give(b.slice);
            }
            self.checks.push_front((b.at, b.len));
        }
    }

    /// The card is past `batch`.
    pub fn done(&mut self, batch: u64) {
        let Some((slices, backs)) = self.flying.remove(&batch) else { return };
        slices.into_iter().for_each(|s| self.ring.give(s));
        self.ready.extend(backs);
        self.followed.iter_mut().filter(|f| f.batch == Some(batch)).for_each(|f| f.done = true);
        let oldest = self.flying.first_key_value().map_or(u64::MAX, |(&b, _)| b);
        let (slabs, pages) = (&mut self.slabs, &mut self.pages);
        self.resting.retain(|r| {
            if r.after.is_none_or(|b| b >= oldest) {
                return true;
            }
            if let Some(p) = pages.as_mut() {
                p.give(r.index, r.n);
            } else if let Some(Some(slab)) = slabs.get_mut(r.slab) {
                slab.free |= 1 << r.index;
            }
            false
        });
    }

    /// Bytes that came back, to be compared at [`State::back_at`] and given back with [`State::compared`].
    pub fn ready(&mut self) -> Vec<Back> {
        std::mem::take(&mut self.ready)
    }

    pub fn back_at(&self, b: &Back) -> *const u8 {
        self.back.as_ref().map_or(std::ptr::null(), |r| r.at(b.offset).cast_const())
    }

    pub fn compared(&mut self, b: Back) {
        if let Some(ring) = &mut self.back {
            ring.give(b.slice);
        }
    }
}

/// Where two copies of the same bytes differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Drift {
    /// 4 KiB blocks with a difference.
    pub blocks: u64,
    /// The first differing word's offset, and the four words from there in RAM and on the card.
    pub offset: u64,
    pub ram: [u32; 4],
    pub card: [u32; 4],
}

/// Compares `len` bytes by 4 KiB blocks. `None`: the same.
///
/// # Safety
/// Both are readable for `len` bytes.
pub unsafe fn compare(ram: *const u8, card: *const u8, len: u64) -> Option<Drift> {
    const BLOCK: usize = 4096;
    let mut found: Option<Drift> = None;
    // Read into buffers of ours: the title may still write its side.
    let (mut a, mut b) = ([0u8; BLOCK], [0u8; BLOCK]);
    let len = len as usize;
    for start in (0..len).step_by(BLOCK) {
        let n = BLOCK.min(len - start);
        // SAFETY: the caller's; the block is inside both.
        unsafe {
            std::ptr::copy_nonoverlapping(ram.add(start), a.as_mut_ptr(), n);
            std::ptr::copy_nonoverlapping(card.add(start), b.as_mut_ptr(), n);
        }
        if a[..n] == b[..n] {
            continue;
        }
        let first = (0..n).find(|&i| a[i] != b[i]).unwrap_or(0) & !3;
        let words = |x: &[u8; BLOCK]| std::array::from_fn(|k| x[..n].get(first + 4 * k..first + 4 * k + 4).map_or(0, |w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])));
        found.get_or_insert(Drift { blocks: 0, offset: (start + first) as u64, ram: words(&a), card: words(&b) }).blocks += 1;
    }
    found
}

// --- The Vulkan side -------------------------------------------------------------------------------------------------

/// A slab of card memory with its buffer. Takes milliseconds: not on a thread the title waits for.
pub fn make_slab(dev: &Device) -> Result<Slab> {
    let d = &dev.raw;
    let usage = vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST;
    let ty = dev.caps.vram_type;
    // SAFETY: plain creations on a live device, undone on a failure.
    unsafe {
        let buffer = d.create_buffer(&vk::BufferCreateInfo::default().size(SLAB).usage(usage).shared(), None)?;
        let need = d.get_buffer_memory_requirements(buffer);
        // The buffer lies at the block's start, whatever its alignment.
        if need.size > SLAB || need.memory_type_bits & (1 << ty) == 0 {
            d.destroy_buffer(buffer, None);
            return Err(Error::NoMemoryType);
        }
        let mut flags = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
        let memory = match crate::ledger::allocate(d, &dev.mem_props, &vk::MemoryAllocateInfo::default().allocation_size(SLAB).memory_type_index(ty).push_next(&mut flags), crate::ledger::Owner::Slabs) {
            Ok(m) => m,
            Err(e) => {
                d.destroy_buffer(buffer, None);
                return Err(e.into());
            }
        };
        if let Err(e) = d.bind_buffer_memory(buffer, memory, 0) {
            d.destroy_buffer(buffer, None);
            crate::ledger::free(d, memory);
            return Err(e.into());
        }
        Ok(Slab::new(memory, buffer))
    }
}

/// Gives a slab from [`State::take_empty`] back to the driver.
pub fn free_slab(dev: &Device, slab: Slab) {
    // SAFETY: wholly free: the card is past every copy into it and every bind of it.
    unsafe {
        dev.raw.destroy_buffer(slab.buffer, None);
        crate::ledger::free(&dev.raw, slab.memory);
    }
}

/// Host memory the card copies into and the CPU reads at speed (cached), mapped; kept to the end.
pub fn read_back(dev: &Device, len: u64) -> Result<Ring> {
    let d = &dev.raw;
    let want = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
    // SAFETY: plain creations on a live device, never undone: one a process.
    unsafe {
        let buffer = d.create_buffer(&vk::BufferCreateInfo::default().size(len).usage(vk::BufferUsageFlags::TRANSFER_DST).shared(), None)?;
        let need = d.get_buffer_memory_requirements(buffer);
        let ty = dev.mem_type(need.memory_type_bits, want | vk::MemoryPropertyFlags::HOST_CACHED).or_else(|| dev.mem_type(need.memory_type_bits, want)).ok_or(Error::NoMemoryType)?;
        let memory = d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(need.size).memory_type_index(ty), None)?;
        d.bind_buffer_memory(buffer, memory, 0)?;
        let ptr = d.map_memory(memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty())?;
        Ok(Ring::new(buffer, ptr.cast(), len))
    }
}

/// Records what [`State::take`] answered with. The caller has the barriers before and after it.
///
/// # Safety
/// `cb` is recording, outside a pass, and the buffers named are alive until it is done.
pub unsafe fn record(d: &ash::Device, cb: vk::CommandBuffer, steps: &[Step]) {
    use vk::{AccessFlags2 as A, PipelineStageFlags2 as S};
    let mut regions: Vec<vk::BufferCopy> = Vec::new();
    let mut between = None;
    let flush = |between: Option<(vk::Buffer, vk::Buffer)>, regions: &mut Vec<vk::BufferCopy>| {
        if let Some((src, dst)) = between
            && !regions.is_empty()
        {
            // SAFETY: the caller's.
            unsafe { d.cmd_copy_buffer(cb, src, dst, regions) };
            regions.clear();
        }
    };
    for step in steps {
        match *step {
            Step::Copy { src, src_offset, dst, dst_offset, len } => {
                if between != Some((src, dst)) {
                    flush(between, &mut regions);
                    between = Some((src, dst));
                }
                regions.push(vk::BufferCopy { src_offset, dst_offset, size: len });
            }
            Step::Barrier => {
                flush(between, &mut regions);
                crate::submit::barrier(d, cb, S::ALL_TRANSFER, A::TRANSFER_WRITE, S::ALL_TRANSFER, A::TRANSFER_READ | A::TRANSFER_WRITE);
            }
            Step::ToCpu => {
                flush(between, &mut regions);
                crate::submit::barrier(d, cb, S::ALL_TRANSFER, A::TRANSFER_WRITE, S::HOST, A::HOST_READ);
            }
        }
    }
    flush(between, &mut regions);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ash::vk::Handle;

    const BASE: u64 = 0x40_0000_0000;
    const RAM: u64 = 1;
    const RING_BUFFER: u64 = 2;
    const BACK_BUFFER: u64 = 3;

    /// The title's RAM at [`BASE`], a ring and a read-back ring, all plain memory of the test's.
    struct Bench {
        ram: Vec<u8>,
        _ring: Vec<u8>,
        _back: Vec<u8>,
        s: State,
    }

    fn bench(ring: usize, back: usize, slabs: u64) -> Bench {
        let (mut r, mut b) = (vec![0u8; ring], vec![0u8; back]);
        let mut s = State::new(Ring::new(vk::Buffer::from_raw(RING_BUFFER), r.as_mut_ptr(), ring as u64), Some(Ring::new(vk::Buffer::from_raw(BACK_BUFFER), b.as_mut_ptr(), back as u64)));
        for k in 0..slabs {
            s.add_slab(Slab::new(vk::DeviceMemory::from_raw(100 + k), vk::Buffer::from_raw(200 + k)));
        }
        Bench { ram: vec![0; 8 * GRANT as usize], _ring: r, _back: b, s }
    }

    impl Bench {
        fn source(at: u64, len: u64) -> [Source; 1] {
            [Source { buffer: vk::Buffer::from_raw(RAM), offset: at - BASE, len }]
        }
        fn place(&mut self, at: u64, len: u64) -> std::result::Result<Vec<Shown>, Refused> {
            self.s.place(at, len, &Self::source(at, len))
        }
        /// A write of `len` bytes at `skip` of the range placed at `at`.
        fn write(&mut self, at: u64, whole: u64, skip: u64, len: u64) {
            let cpu = self.ram[(at - BASE) as usize..].as_ptr();
            // SAFETY: inside the test's RAM.
            unsafe { self.s.write(at, skip, len, cpu, &Self::source(at, whole)) };
        }
        /// Everything due goes to the card, which is past it at once.
        fn pass(&mut self) -> Vec<Step> {
            let steps = self.s.take().unwrap_or_default();
            if let Some(b) = self.s.sent() {
                self.s.done(b);
            }
            steps
        }
    }

    fn copies(steps: &[Step]) -> usize {
        steps.iter().filter(|s| matches!(s, Step::Copy { .. })).count()
    }

    #[test]
    fn grants_come_from_the_fullest_slab_and_keep_each_page_in_its_place() {
        let mut b = bench(1 << 20, 0, 2);
        // Two pages near the end of one 2 MiB and one of the next: two grants of one slab.
        let shown = b.place(BASE + GRANT - 2 * PAGE, 3 * PAGE).unwrap();
        assert_eq!(shown.len(), 2);
        assert_eq!((shown[0].len, shown[0].offset % GRANT), (2 * PAGE, GRANT - 2 * PAGE));
        assert_eq!((shown[1].len, shown[1].offset % GRANT), (PAGE, 0));
        assert_eq!(shown[0].memory, shown[1].memory);
        assert_eq!(b.s.slabs(), (2, 14, 1));
        // A neighbour in the same 2 MiB takes no new grant and lies next to it on the card.
        let next = b.place(BASE + GRANT + PAGE, PAGE).unwrap();
        assert_eq!(next[0].offset, shown[1].offset + PAGE);
        assert_eq!(b.s.slabs().1, 14);
        assert_eq!(b.place(BASE + GRANT, PAGE), Err(Refused::Pages), "moved already");
        assert_eq!(b.place(BASE + 2 * GRANT, PAGE).unwrap()[0].memory, shown[0].memory, "the fullest slab");
    }

    #[test]
    fn all_of_a_range_or_none() {
        let mut b = bench(1 << 20, 0, 1);
        b.s.slabs[0].as_mut().unwrap().free = 0b11;
        assert_eq!(b.place(BASE, 3 * GRANT), Err(Refused::Room));
        assert_eq!((b.s.slabs().1, b.s.grants.len(), b.s.due()), (2, 0, false), "nothing was taken");
        assert!(b.place(BASE, 2 * GRANT).is_ok());
        b.s.bind_failed();
        assert_eq!(b.place(BASE + 4 * GRANT, PAGE), Err(Refused::Stopped));
    }

    fn by_page(ring: usize, slabs: u64) -> Bench {
        let mut b = bench(ring, 0, 0);
        b.s = std::mem::replace(&mut b.s, State::new(Ring::new(vk::Buffer::null(), std::ptr::null_mut(), 0), None)).by_page(true);
        for k in 0..slabs {
            b.s.add_slab(Slab::new(vk::DeviceMemory::from_raw(100 + k), vk::Buffer::from_raw(200 + k)));
        }
        b
    }

    /// By the page a chunk takes its own pages and no more, and one that found no room does once pages came back and the
    /// card is past them.
    #[test]
    fn by_the_page_a_slab_holds_what_it_has_pages_for() {
        let mut b = by_page(1 << 20, 1);
        // One page of each of 32 grants' addresses, which would be four slabs.
        for k in 0..32 {
            assert_eq!(b.s.place(BASE + k * GRANT, PAGE, &[]).unwrap().len(), 1);
        }
        assert_eq!((b.s.free_bytes(), b.s.slabs()), (SLAB - 32 * PAGE, (1, 7, 0)));
        const FAR: u64 = BASE + 32 * GRANT;
        assert_eq!(b.s.place(FAR, SLAB - 31 * PAGE, &[]), Err(Refused::Room));
        assert!(!b.s.fits(FAR, SLAB - 31 * PAGE, 0) && b.s.fits(FAR, SLAB - 32 * PAGE, 0));
        b.s.unplace(BASE, PAGE);
        assert_eq!(b.s.free_bytes(), SLAB - 32 * PAGE, "it rests");
        b.pass();
        assert_eq!(b.s.free_bytes(), SLAB - 31 * PAGE);
        let shown = b.s.place(FAR, SLAB - 31 * PAGE, &[]).unwrap();
        assert_eq!(shown.iter().map(|s| s.len).sum::<u64>(), SLAB - 31 * PAGE);
        assert_eq!(b.s.free_bytes(), 0);
        b.s.unplace(BASE, 32 * GRANT + SLAB);
        b.pass();
        assert_eq!(b.s.slabs(), (1, 8, 1));
        assert_eq!(b.s.take_empty(0).len(), 1);
        assert_eq!((b.s.free_bytes(), b.s.slabs()), (0, (0, 0, 0)));
    }

    /// A slab chosen to be emptied takes nothing more, and goes once its pages were moved and the card is past them,
    /// also where spare ones are kept. Without room for its pages elsewhere none is chosen.
    #[test]
    fn a_slab_is_emptied_into_the_others() {
        let mut b = by_page(1 << 20, 2);
        let far = BASE + 64 * GRANT;
        b.s.place(far, SLAB, &[]).unwrap();
        b.s.place(BASE, 4 * PAGE, &[]).unwrap();
        assert!(b.s.emptying(0).is_empty(), "the other is full");
        b.s.unplace(far, 8 * PAGE);
        b.pass();
        assert!(b.s.emptying(5 * PAGE).is_empty(), "too little would be left");
        assert_eq!(b.s.emptying(4 * PAGE), [(BASE, 4 * PAGE)]);
        assert_eq!(b.s.free_bytes(), 8 * PAGE, "what is free in it is nobody's");
        assert_eq!(b.s.place(far + SLAB, 9 * PAGE, &[]), Err(Refused::Room));
        assert!(b.s.take_empty(0).is_empty());
        b.s.unplace(BASE, 4 * PAGE);
        let there = b.s.place(BASE, 4 * PAGE, &[]).unwrap();
        assert!(there.iter().all(|s| s.memory == vk::DeviceMemory::from_raw(100)), "in the other one");
        assert!(b.s.take_empty(0).is_empty(), "it rests");
        b.pass();
        assert!(b.s.emptying(0).is_empty());
        assert_eq!(b.s.take_empty(4).iter().map(|s| s.memory).collect::<Vec<_>>(), [vk::DeviceMemory::from_raw(101)]);
        assert_eq!((b.s.slabs().0, b.s.free_bytes()), (1, 4 * PAGE));
        // A new one in its place is a slab like any other.
        b.s.add_slab(Slab::new(vk::DeviceMemory::from_raw(102), vk::Buffer::from_raw(202)));
        assert_eq!(b.s.free_bytes(), SLAB + 4 * PAGE);
    }

    /// A copy and a write that go to card memory in several pieces: each byte to the place its page is shown at.
    #[test]
    fn copies_are_cut_where_the_card_memory_is() {
        let mut b = by_page(1 << 20, 1);
        b.s.place(BASE + SLAB, SLAB, &[]).unwrap();
        for k in [3, 9, 11] {
            b.s.unplace(BASE + SLAB + k * PAGE, PAGE);
        }
        b.pass();
        let shown = b.place(BASE, 3 * PAGE).unwrap();
        assert_eq!(shown.len(), 3);
        let to = |at: u64| shown.iter().find(|s| s.at <= at && at < s.at + s.len).map(|s| s.offset + at - s.at).unwrap();
        for steps in [b.pass(), {
            b.write(BASE, 3 * PAGE, PAGE - 8, PAGE + 16);
            b.pass()
        }] {
            assert_eq!(copies(&steps), 3);
            let mut at = None;
            for s in steps {
                let Step::Copy { src, src_offset, dst_offset, len, .. } = s else { continue };
                let from = if src == vk::Buffer::from_raw(RAM) { src_offset } else { *at.get_or_insert(PAGE - 8) };
                assert_eq!(dst_offset, to(BASE + from));
                at = Some(from + len);
            }
        }
    }

    /// A range in use is named only when the card has made its copy, also if the first recording was never sent, and not
    /// if it went meanwhile.
    #[test]
    fn a_range_in_use_waits_for_its_copy() {
        for paged in [false, true] {
            let mut b = if paged { by_page(1 << 20, 1) } else { bench(1 << 20, 0, 1) };
            for at in [BASE, BASE + GRANT] {
                let shown = b.place(at, 2 * PAGE).unwrap();
                b.s.follow(at, 2 * PAGE, shown);
            }
            assert_eq!(copies(&b.s.take().unwrap()), 2);
            // (Never sent.)
            b.s.take().unwrap();
            let first = b.s.sent().unwrap();
            b.write(BASE, 2 * PAGE, 0, 8);
            b.s.take().unwrap();
            let second = b.s.sent().unwrap();
            b.s.unplace(BASE + GRANT, 2 * PAGE);
            b.s.done(second);
            assert!(!b.s.arrived() && b.s.followed().is_empty(), "the write is there, the copy is not");
            b.s.done(first);
            assert!(b.s.arrived());
            let got = b.s.followed();
            assert_eq!(got.iter().map(|g| (g.0, g.1)).collect::<Vec<_>>(), [(BASE, 2 * PAGE)]);
            assert_eq!(got[0].2.iter().map(|s| s.len).sum::<u64>(), 2 * PAGE);
            assert!(b.s.followed().is_empty(), "once");
        }
    }

    /// A page taken out of a range takes no copy any more, and the rest of the range all of its own.
    #[test]
    fn a_page_taken_out_leaves_the_rest_its_copies() {
        for paged in [false, true] {
            let mut b = if paged { by_page(1 << 20, 1) } else { bench(1 << 20, 0, 1) };
            b.place(BASE, 4 * PAGE).unwrap();
            b.s.take_out(BASE + PAGE, PAGE, BASE, &Bench::source(BASE, 4 * PAGE));
            let from: Vec<(u64, u64)> = b.pass().iter().filter_map(|s| if let Step::Copy { src_offset, len, .. } = s { Some((*src_offset, *len)) } else { None }).collect();
            assert_eq!(from, [(0, PAGE), (2 * PAGE, 2 * PAGE)]);
            assert!(b.place(BASE + PAGE, PAGE).is_ok(), "free for another");
        }
    }

    #[test]
    fn a_grant_is_used_again_only_past_a_later_submission() {
        let mut b = bench(1 << 20, 0, 1);
        b.place(BASE, PAGE).unwrap();
        b.place(BASE + PAGE, PAGE).unwrap();
        b.s.take().unwrap();
        let first = b.s.sent().unwrap();
        b.s.unplace(BASE, PAGE);
        assert!(!b.s.due(), "its other page is still in use");
        b.s.unplace(BASE + PAGE, PAGE);
        assert_eq!(b.s.slabs().1, 7, "it rests");
        b.s.done(first);
        assert_eq!(b.s.slabs().1, 7, "the page table has not left it yet");
        assert_eq!(b.s.take(), Some(vec![]), "a submission is asked for, with nothing to copy");
        let second = b.s.sent().unwrap();
        b.place(BASE + GRANT, PAGE).unwrap();
        b.s.take().unwrap();
        let third = b.s.sent().unwrap();
        b.s.done(third);
        assert_eq!(b.s.slabs().1, 6, "an older one is still on the card");
        b.s.done(second);
        assert_eq!(b.s.slabs().1, 7);
        // A slab goes back only when it is whole.
        assert!(b.s.take_empty(0).is_empty());
        b.s.unplace(BASE + GRANT, PAGE);
        b.pass();
        assert!(b.s.take_empty(1).is_empty(), "the spare is kept");
        assert_eq!(b.s.take_empty(0).len(), 1);
        assert_eq!(b.place(BASE, PAGE), Err(Refused::Room));
    }

    #[test]
    fn a_grant_that_failed_a_bind_serves_nothing_again() {
        let mut b = bench(1 << 20, 0, 1);
        b.place(BASE, PAGE).unwrap();
        b.s.condemn(BASE, PAGE);
        assert!(!b.s.due(), "its copy is gone and it does not rest");
        assert_eq!(b.place(BASE + PAGE, PAGE), Err(Refused::Pages));
        b.place(BASE + GRANT, PAGE).unwrap();
        b.pass();
        assert_eq!((b.s.slabs().1, b.s.counts().unusable), (6, 1));
        b.s.bind_failed();
        assert_eq!(b.place(BASE + 2 * GRANT, PAGE), Err(Refused::Stopped));
        b.write(BASE + GRANT, PAGE, 0, 16);
        assert_eq!(copies(&b.pass()), 1, "what is moved keeps being fed");
        b.s.unplace(BASE + GRANT, PAGE);
        b.pass();
        assert_eq!((b.s.slabs().1, b.s.counts().unusable), (6, 2));
    }

    #[test]
    fn writes_merge_into_a_copy_still_queued_and_follow_one_that_is_not() {
        let mut b = bench(1 << 20, 0, 1);
        b.place(BASE, 2 * PAGE).unwrap();
        b.write(BASE, 2 * PAGE, 100, 50);
        assert_eq!(b.s.counts().merged, 1, "the first copy reads RAM later than this");
        assert_eq!(copies(&b.pass()), 1);
        b.ram[100..104].copy_from_slice(&[1, 2, 3, 4]);
        b.write(BASE, 2 * PAGE, 100, 4);
        b.ram[100..104].copy_from_slice(&[5, 6, 7, 8]);
        b.write(BASE, 2 * PAGE, 102, 2);
        b.write(BASE, 2 * PAGE, 4096, 8);
        let steps = b.s.take().unwrap();
        // The second lands over the first: a barrier between them, none before the third.
        assert!(matches!(steps[..], [Step::Copy { len: 4, .. }, Step::Barrier, Step::Copy { len: 2, .. }, Step::Copy { len: 8, .. }]), "{steps:?}");
        let Step::Copy { src, src_offset, .. } = steps[0] else { unreachable!() };
        assert_eq!(src, vk::Buffer::from_raw(RING_BUFFER));
        assert_eq!(b._ring[src_offset as usize..][..4], [1, 2, 3, 4], "the bytes as they were told");
    }

    #[test]
    fn queued_snapshots_fold_only_the_bytes_told_before_recording() {
        let mut b = bench(1024, 0, 1);
        b.s.fold_writes = true;
        b.place(BASE, PAGE).unwrap();
        b.pass();
        b.ram[..8].fill(1);
        b.write(BASE, PAGE, 0, 8);
        for k in 2..=101 {
            b.ram[..8].fill(k);
            b.write(BASE, PAGE, 4, 4);
        }
        assert_eq!(b.s.counts().merged, 100);
        assert_eq!(copies(&b.s.take().unwrap()), 1);
        assert_eq!(b._ring[..8], [1, 1, 1, 1, 101, 101, 101, 101]);
        b.ram[..8].fill(9);
        b.write(BASE, PAGE, 0, 8);
        let batch = b.s.sent().unwrap();
        assert_eq!(b._ring[0], 1, "a recorded slice stays unchanged");
        assert_eq!(copies(&b.pass()), 1);
        b.s.done(batch);
    }

    #[test]
    fn a_partial_overlap_blocks_folding_into_an_older_snapshot() {
        let mut b = bench(1024, 0, 1);
        b.s.fold_writes = true;
        b.place(BASE, PAGE).unwrap();
        b.pass();
        b.write(BASE, PAGE, 0, 16);
        b.write(BASE, PAGE, 12, 8);
        b.write(BASE, PAGE, 8, 8);
        assert_eq!(copies(&b.pass()), 3);
    }

    #[test]
    fn a_write_too_large_for_the_ring_comes_from_ram() {
        let mut b = bench(4096, 0, 1);
        b.place(BASE, 16 * PAGE).unwrap();
        b.pass();
        b.write(BASE, 16 * PAGE, 8, 4096);
        b.write(BASE, 16 * PAGE, 3 * PAGE, 16);
        b.write(BASE, 16 * PAGE, 0, SNAP + 4);
        assert_eq!(b.s.counts().from_ram, 2, "the ring is full, and more than it ever takes");
        let steps = b.pass();
        assert_eq!(steps.iter().filter(|s| matches!(s, Step::Copy { src, .. } if *src == vk::Buffer::from_raw(RAM))).count(), 2);
        b.write(BASE, 16 * PAGE, 8, 4096);
        assert_eq!(b.s.counts().from_ram, 2, "the ring is free again once the card is past");
    }

    #[test]
    fn a_write_across_two_grants_goes_to_both() {
        let mut b = bench(1 << 20, 0, 2);
        let at = BASE + GRANT - PAGE;
        b.place(at, 2 * PAGE).unwrap();
        b.pass();
        b.write(at, 2 * PAGE, PAGE - 8, 24);
        let lens: Vec<u64> = b.pass().iter().filter_map(|s| if let Step::Copy { len, .. } = s { Some(*len) } else { None }).collect();
        assert_eq!(lens, [8, 16]);
    }

    #[test]
    fn a_recording_never_sent_is_due_again_less_what_was_cancelled() {
        let mut b = bench(1 << 20, 0, 1);
        b.place(BASE, PAGE).unwrap();
        b.place(BASE + PAGE, PAGE).unwrap();
        b.pass();
        b.write(BASE, PAGE, 0, 4);
        b.write(BASE + PAGE, PAGE, 0, 8);
        assert_eq!(copies(&b.s.take().unwrap()), 2);
        b.write(BASE + PAGE, PAGE, 4, 16);
        b.s.cancel(BASE, PAGE);
        let steps = b.s.take().unwrap();
        assert!(matches!(steps[..], [Step::Copy { len: 8, .. }, Step::Barrier, Step::Copy { len: 16, .. }]), "in the old order, in front: {steps:?}");
        let batch = b.s.sent().unwrap();
        b.s.done(batch);
        assert!(b.s.ring.slices.is_empty(), "every slice came back");
        assert!(!b.s.due() && b.s.flying.is_empty());
        assert_eq!(b.s.counts().unsent, 1);
    }

    #[test]
    fn a_release_cancels() {
        let mut b = bench(1 << 20, 0, 1);
        b.place(BASE, PAGE).unwrap();
        b.pass();
        b.write(BASE, PAGE, 0, 4);
        b.s.unplace(BASE, PAGE);
        assert_eq!(copies(&b.pass()), 0);
        assert!(b.s.ring.slices.is_empty());
    }

    #[test]
    fn checks_wait_for_room_and_come_after_the_copies() {
        let mut b = bench(1 << 20, 2 * PAGE as usize, 1);
        b.place(BASE, 3 * PAGE).unwrap();
        b.place(BASE + 4 * PAGE, PAGE).unwrap();
        b.s.check(BASE + 4 * PAGE, PAGE);
        b.s.check(BASE, 100);
        b.s.check(BASE + PAGE, 2 * PAGE);
        let steps = b.s.take().unwrap();
        assert!(matches!(steps[steps.len() - 4..], [Step::Barrier, Step::Copy { len: PAGE, .. }, Step::Copy { len: 100, .. }, Step::ToCpu]), "{steps:?}");
        let batch = b.s.sent().unwrap();
        assert!(b.s.ready().is_empty());
        b.s.done(batch);
        let ready = b.s.ready();
        assert_eq!(ready.iter().map(|r| (r.at, r.len)).collect::<Vec<_>>(), [(BASE + 4 * PAGE, PAGE), (BASE, 100)]);
        ready.into_iter().for_each(|r| b.s.compared(r));
        b.pass();
        assert_eq!(b.s.ready().len(), 1, "the last one, once there was room");
    }

    #[test]
    fn differences_are_named() {
        let a = vec![7u8; 10_000];
        let mut c = a.clone();
        // SAFETY: both hold the lengths given.
        assert_eq!(unsafe { compare(a.as_ptr(), c.as_ptr(), 10_000) }, None);
        c[4097] = 9;
        c[9_999] = 1;
        // SAFETY: as above.
        let d = unsafe { compare(a.as_ptr(), c.as_ptr(), 10_000) }.unwrap();
        assert_eq!((d.blocks, d.offset), (2, 4096));
        assert_eq!((d.ram[0], d.card[0]), (0x0707_0707, 0x0707_0907));
        // SAFETY: as above.
        assert_eq!(unsafe { compare(a.as_ptr(), c.as_ptr(), 4097) }, None);
    }

    #[test]
    fn the_ring_goes_round() {
        let mut bytes = vec![0u8; 1024];
        let mut r = Ring::new(vk::Buffer::null(), bytes.as_mut_ptr(), 1024);
        assert!(r.take(1040).is_none());
        let a = r.take(600).unwrap();
        let b = r.take(300).unwrap();
        assert!(r.take(300).is_none());
        r.give(b.1);
        assert!(r.take(300).is_none(), "the older one is still out");
        r.give(a.1);
        let c = r.take(1024).unwrap();
        assert_eq!(c.0, 0, "empty, it starts over");
        r.give(c.1);
        let (d, e) = (r.take(500).unwrap(), r.take(500).unwrap());
        r.give(d.1);
        let f = r.take(200).unwrap();
        assert_eq!(f.0, 0, "in one piece, past the end");
        r.give(e.1);
        r.give(f.1);
        assert!(r.slices.is_empty());
    }
}
