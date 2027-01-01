//! The layer's receivers for the title hooks the system layer keeps under lgx: what each
//! hook hands the render layer, served from title memory, the texture uploads and the queues. Called by the hooks only
//! when the lgx layer runs; nothing here is reached under beta2.
//!
//! - **Pager** (`stream_pager`, the title's streaming pager replaced whole): [`Pager`], one arena of title memory our
//!   XMem serves, published as both of the title's windows. CPU chunks pack from the low end, GPU chunks from the
//!   high end; chunks of 64 KiB or more take whole 64 KiB pages, smaller ones 4 KiB slots in 64 KiB pages of their
//!   own kind. A freed chunk is retired at the host queues' current points and reused only once the card passed them
//!   (reads in flight), and what a queue held back at that time. The arena is system memory; placed GPU chunks of
//!   known kinds are read from card memory (`super::moved`, a switch), and their pages show RAM again before they are
//!   handed out. It is reserved, not backed: a slot piece of it is served (its window's section made and charged)
//!   when the first chunk lands in it, so the charge follows the pager's use (low and high ends), not the arena's 24
//!   GiB.
//! - **Mips** (`mips::install`): a texture request landed (DirectStorage wrote the console bytes at the texture's title
//!   address): [`mips_landed`] announces the range, so its textures go up in the next DIRECT prologue (M13). The
//!   texture's address for the title's own address function: [`texture_address`].
//! - **Copyback** (`copyback::install`, F11): a CPU reader of a texture: [`copyback`] records, in the title list at the
//!   point the title asked, a copy of the host texture into the linear title buffer at the reader's address
//!   (`tex::alias_copy`; the host's footprint: rows `D3D12_TEXTURE_DATA_PITCH_ALIGNMENT`-aligned, I: the title reads
//!   the rows it asked for at that pitch, U until a reader is listed).
//! - **Streamed** (`streamed_final`): physical chunks placed or released: a placed chunk goes to card memory if it may
//!   (`super::moved`) and its textures go up ([`streamed_placed`]); a release is counted ([`streamed_released`]: title
//!   memory stays mapped, and the pager's own free is what gives card memory back).
//! - **Video planes** (`video_planes`): a decoded frame was written at its planes' addresses: [`video_written`]
//!   announces them.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};


use super::moved::{self, Moved, Placer};
use super::{MemError, title};
use crate::obj::This;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the receivers were handed.
#[derive(Debug, Default)]
pub struct ReceiverCounts {
    pub mips_landed: AtomicU64,
    pub copybacks: AtomicU64,
    pub copyback: AtomicU64,
    pub copyback_refused: AtomicU64,
    pub streamed_placed: AtomicU64,
    pub streamed_released: AtomicU64,
    pub video_frames: AtomicU64,
    /// Textures the announcements above queued.
    pub textures: AtomicU64,
}

/// The process's counts.
pub fn counts() -> &'static ReceiverCounts {
    static C: std::sync::OnceLock<ReceiverCounts> = std::sync::OnceLock::new();
    C.get_or_init(ReceiverCounts::default)
}

// --- Pager --------------------------------------------------------------------------------------------------------

/// Bytes of a pager page, and of a small slot.
pub const PAGE: u64 = 64 << 10;
pub const SLOT: u64 = 4 << 10;
const SLOTS_PER_PAGE: u32 = (PAGE / SLOT) as u32;

/// Where a host queue stands: its last point, and the operations it holds back, if it does: they are through once it has
/// `left` that many behind it. They have no point yet, and may read what is freed now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stand {
    pub queue: u32,
    pub point: u64,
    pub held: Option<u64>,
    pub left: u64,
}

/// Chunks freed with the host queues standing the same, maybe still read by work the card has not finished: (address,
/// bytes, GPU) each.
#[derive(Default)]
struct Epoch {
    stands: Vec<Stand>,
    chunks: Vec<(u64, u64, bool)>,
}

/// Small pages with a free slot, by their longest run of free slots less one: the lowest page with room for a chunk is
/// the lowest of a few firsts, however many pages are open.
#[derive(Default)]
struct Open([BTreeSet<u64>; SLOTS_PER_PAGE as usize]);

impl Open {
    /// The place of a page whose used slots are `bits`; `None` for a full one.
    fn place(bits: u16) -> Option<usize> {
        let (mut free, mut run) = (!bits, 0usize);
        while free != 0 {
            free &= free << 1;
            run += 1;
        }
        run.checked_sub(1)
    }

    /// `page`'s used slots went from `was` to `now`.
    fn moved(&mut self, page: u64, was: u16, now: u16) {
        let (was, now) = (Self::place(was), Self::place(now));
        if was != now {
            was.map(|k| self.0[k].remove(&page));
            now.map(|k| self.0[k].insert(page));
        }
    }

    /// The lowest page with `n` free slots in a row.
    fn lowest(&self, n: u32) -> Option<u64> {
        self.0[n.max(1) as usize - 1..].iter().filter_map(|s| s.first()).min().copied()
    }

    fn len(&self) -> usize {
        self.0.iter().map(BTreeSet::len).sum()
    }

    #[cfg(test)]
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[derive(Default)]
struct Arena {
    /// Free page runs: start -> length (whole pages).
    free: BTreeMap<u64, u64>,
    /// Small pages by kind (GPU, CPU): page -> slot bitmap (bit set = in use).
    small: [BTreeMap<u64, u16>; 2],
    /// Small pages by kind with a free slot: the only ones a small chunk is looked for in.
    open: [Open; 2],
    /// Retirement epochs in the order they were freed (host queue points only grow, so the front passes first);
    /// emptied ones are kept for reuse, so a free allocates nothing once an epoch's buffers have grown.
    retired: VecDeque<Epoch>,
    spare: Vec<Epoch>,
    retired_chunks: usize,
    /// Chunks the card is past whose pages do not show RAM again yet ([`Moved::given_back`]).
    waiting: Vec<(u64, u64, bool)>,
    used: u64,
    peak: [u64; 2],
    live: [u64; 2],
}

/// The pager's arena.
pub struct Pager {
    base: u64,
    len: u64,
    arena: Mutex<Arena>,
    /// Where the queues stand, read before the arena is locked and kept locked until it is updated, so that epochs are
    /// in the order they were read.
    stands: Mutex<Vec<Stand>>,
    /// Whether a freed chunk waits for the host queues ([`Pager::open`]); nothing on the card reads [`Pager::over`]'s.
    waits: bool,
    /// The chunks in card memory, with the switch.
    moved: Option<&'static Moved>,
    /// Whether chunks are backed at first use ([`Pager::open`]); memory given to [`Pager::over`] is served already.
    lazy: bool,
    /// Allocations refused for want of room.
    pub starved: AtomicU64,
    /// Allocations refused because their memory could not be backed (the budget).
    pub unbacked: AtomicU64,
}

/// What the pager holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PagerUse {
    /// Bytes in chunks (rounded), free pages, live GPU / CPU chunk bytes, their peaks.
    pub used: u64,
    pub free: u64,
    pub gpu: u64,
    pub cpu: u64,
    pub peak_gpu: u64,
    pub peak_cpu: u64,
    pub retired: usize,
}

impl Pager {
    /// An arena of `len` bytes (whole pages) of title memory for the pager (cached GPU memory until the S classes
    /// come with M15), in title memory our XMem places at or above 4 GiB: reserved only, each slot piece served when
    /// a chunk first lands in it ([`super::TitleMemory::reserve_lazy`]).
    pub fn open(len: u64) -> Result<Self, MemError> {
        let len = len.next_multiple_of(PAGE);
        let base = title().reserve_lazy(len, super::WINDOW.start, super::WINDOW.end - 1, 2 << 20)?;
        Ok(Self { lazy: true, waits: true, moved: moved::start(base..base + len), ..Self::over(base, len) })
    }

    /// The pager over `[base, base + len)` (whole pages), memory already served.
    pub fn over(base: u64, len: u64) -> Self {
        let mut a = Arena::default();
        a.free.insert(base, len);
        Self {
            base,
            len,
            arena: Mutex::new(a),
            stands: Mutex::new(Vec::new()),
            waits: false,
            moved: None,
            lazy: false,
            starved: AtomicU64::new(0),
            unbacked: AtomicU64::new(0),
        }
    }

    /// The arena: both of the title's streaming windows.
    pub fn range(&self) -> Range<u64> {
        self.base..self.base + self.len
    }

    /// A chunk of `bytes` for the GPU (high end) or the CPU (low end); `None` when the arena has no room even after
    /// the retired chunks the card passed came back (counted).
    pub fn alloc(&self, bytes: u64, gpu: bool) -> Option<u64> {
        let mut a = lock(&self.arena);
        let mut got = Self::take(&mut a, bytes, gpu);
        if got.is_none() && a.retired_chunks > 0 {
            drop(a);
            let now = self.stand();
            a = lock(&self.arena);
            self.collect(&mut a, &now, &mut self.completed());
            got = Self::take(&mut a, bytes, gpu);
        }
        // The chunk's memory backed (lazy arena); refused, the chunk goes back.
        let found = got.is_some();
        let got = got.and_then(|(at, rounded)| {
            if !self.lazy {
                return Some((at, rounded));
            }
            match title().back(at, rounded) {
                Ok(()) => Some((at, rounded)),
                Err(e) => {
                    let n = self.unbacked.fetch_add(1, Ordering::Relaxed) + 1;
                    if n.is_power_of_two() {
                        tracing::warn!(at = format_args!("{at:#x}"), bytes, n, "lgx pager: chunk not backed: {e}");
                    }
                    a.used += rounded;
                    a.live[usize::from(!gpu)] += rounded;
                    Self::give(&mut a, at, bytes, gpu);
                    None
                }
            }
        });
        match got {
            Some((at, rounded)) => {
                a.used += rounded;
                let k = usize::from(!gpu);
                a.live[k] += rounded;
                a.peak[k] = a.peak[k].max(a.live[k]);
                if let Some(m) = self.moved.filter(|_| !gpu) {
                    m.handed_to_cpu(at, rounded);
                }
                Some(at)
            }
            None => {
                if !found {
                    self.starved.fetch_add(1, Ordering::Relaxed);
                }
                None
            }
        }
    }

    /// Frees the chunk at `at` of `bytes` (as allocated, same kind): retired at the host queues' current points (one
    /// epoch for every free between two submissions), then what the card passed comes back.
    pub fn free(&self, at: u64, bytes: u64, gpu: bool) {
        crate::obj::resource::views_freed(at, bytes);
        let now = self.stand();
        self.free_at(at, bytes, gpu, &now, &mut self.completed());
    }

    /// [`Pager::free`] with the queues standing at `now`.
    pub(super) fn free_at(&self, at: u64, bytes: u64, gpu: bool, now: &[Stand], completed: &mut dyn FnMut(u32) -> u64) {
        if let Some(m) = self.may_be_moved(bytes, gpu) {
            m.released(at, bytes, now.iter().any(|s| s.held.is_some()));
        }
        let mut a = lock(&self.arena);
        let a = &mut *a;
        let same = a.retired.back().is_some_and(|e| e.stands == now);
        if !same {
            let mut e = a.spare.pop().unwrap_or_default();
            e.stands.clear();
            e.stands.extend_from_slice(now);
            a.retired.push_back(e);
        }
        a.retired.back_mut().expect("an epoch").chunks.push((at, bytes, gpu));
        a.retired_chunks += 1;
        self.collect(a, now, completed);
    }

    /// The chunks in card memory, if one of `bytes` can be among them.
    fn may_be_moved(&self, bytes: u64, gpu: bool) -> Option<&'static Moved> {
        self.moved.filter(|m| moved::small_too(m) || gpu && bytes > PAGE)
    }

    /// Where the host queues stand now.
    fn stand(&self) -> MutexGuard<'_, Vec<Stand>> {
        let mut now = lock(&self.stands);
        now.clear();
        if let Some(queues) = crate::sub::queues().filter(|_| self.waits) {
            now.extend(queues.opened().map(|(queue, q)| {
                let tail = q.lock();
                Stand { queue, point: tail.point, held: tail.in_line(), left: tail.left }
            }));
        }
        now
    }

    /// The last point the card passed on a queue, each read once.
    fn completed(&self) -> impl FnMut(u32) -> u64 + use<> {
        let queues = crate::sub::queues().filter(|_| self.waits);
        let mut read = [None::<u64>; crate::sub::MAX_QUEUES];
        move |q| {
            let Some(h) = queues.and_then(|h| h.queue(q)) else { return 0 };
            *read[q as usize].get_or_insert_with(|| h.completed())
        }
    }

    pub fn usage(&self) -> PagerUse {
        let a = lock(&self.arena);
        PagerUse {
            used: a.used,
            free: a.free.values().sum(),
            gpu: a.live[0],
            cpu: a.live[1],
            peak_gpu: a.peak[0],
            peak_cpu: a.peak[1],
            retired: a.retired_chunks,
        }
    }

    /// Where the arena's memory is, in MiB, for the log: handed out by kind, freed and waiting for the card (with what
    /// the oldest waits for), freed and waiting for their pages, and small pages by kind with those that have room.
    pub fn state(&self) -> String {
        let mut completed = self.completed();
        let a = lock(&self.arena);
        let mib = |b: u64| b >> 20;
        let sum = |c: &[(u64, u64, bool)]| c.iter().map(|c| c.1).sum::<u64>();
        let oldest = a.retired.front().map_or(String::new(), |e| {
            let waits: Vec<_> = e
                .stands
                .iter()
                .map(|s| (s, completed(s.queue)))
                .filter(|(s, done)| s.held.is_some() || *done < s.point)
                .map(|(s, done)| format!("queue {} at {} (done {done}, held {:?})", s.queue, s.point, s.held))
                .collect();
            format!(", the oldest for [{}]", waits.join(", "))
        });
        format!(
            "out {} for the card and {} for the title, {} chunks of {} wait for the card in {} epochs{oldest}, {} of {} for their pages, small pages {}/{} and {}/{} with room, free in {} runs",
            mib(a.live[0]),
            mib(a.live[1]),
            a.retired_chunks - a.waiting.len(),
            mib(a.retired.iter().map(|e| sum(&e.chunks)).sum()),
            a.retired.len(),
            a.waiting.len(),
            mib(sum(&a.waiting)),
            a.small[0].len(),
            a.open[0].len(),
            a.small[1].len(),
            a.open[1].len(),
            a.free.len(),
        )
    }

    /// Returns the retired chunks the card passed: epochs from the front while each queue's completed point reaches
    /// theirs. An epoch of a queue that held operations back waits until those have run, whatever has joined the line
    /// behind them, and then for the point the queue stands at.
    fn collect(&self, a: &mut Arena, now: &[Stand], completed: &mut dyn FnMut(u32) -> u64) {
        for s in a.retired.iter_mut().flat_map(|e| &mut e.stands).filter(|s| s.held.is_some()) {
            if let Some(n) = now.iter().find(|n| n.queue == s.queue && Some(n.left) >= s.held) {
                (s.point, s.held) = (n.point, None);
            }
        }
        // (Those asked for before and not ready come first.)
        let mut passed = std::mem::take(&mut a.waiting);
        while a.retired.front().is_some_and(|e| e.stands.iter().all(|s| s.held.is_none() && completed(s.queue) >= s.point)) {
            let mut e = a.retired.pop_front().expect("the front");
            passed.append(&mut e.chunks);
            a.spare.push(e);
        }
        passed.retain(|&(at, bytes, gpu)| {
            if self.may_be_moved(bytes, gpu).is_some_and(|m| !m.given_back(at, bytes)) {
                return true;
            }
            a.retired_chunks -= 1;
            Self::give(a, at, bytes, gpu);
            false
        });
        a.waiting = passed;
    }

    /// [`Pager::collect`] with the queues standing at `now`, for tests.
    #[cfg(test)]
    pub(super) fn collect_at(&self, now: &[Stand], completed: &mut dyn FnMut(u32) -> u64) {
        self.collect(&mut lock(&self.arena), now, completed);
    }

    /// [`Pager::over`] with chunks moved by `moved`, for tests.
    #[cfg(test)]
    pub(super) fn over_moved(base: u64, len: u64, moved: &'static Moved) -> Self {
        Self { moved: Some(moved), ..Self::over(base, len) }
    }

    fn take(a: &mut Arena, bytes: u64, gpu: bool) -> Option<(u64, u64)> {
        if bytes == 0 {
            return None;
        }
        if bytes < PAGE {
            let n = bytes.div_ceil(SLOT) as u32;
            return Self::take_slots(a, n, gpu).map(|at| (at, u64::from(n) * SLOT));
        }
        let len = bytes.next_multiple_of(PAGE);
        Self::take_pages(a, len, gpu).map(|at| (at, len))
    }

    /// `len` bytes of whole pages: the lowest fit for the CPU, the highest for the GPU.
    fn take_pages(a: &mut Arena, len: u64, gpu: bool) -> Option<u64> {
        let fit = |(&s, &l): (&u64, &u64)| (l >= len).then_some((s, l));
        let (start, run) = if gpu { a.free.iter().rev().find_map(fit) } else { a.free.iter().find_map(fit) }?;
        a.free.remove(&start);
        let at = if gpu { start + run - len } else { start };
        if gpu && run > len {
            a.free.insert(start, run - len);
        } else if !gpu && run > len {
            a.free.insert(start + len, run - len);
        }
        Some(at)
    }

    /// `n` contiguous 4 KiB slots in a small page of the kind with a free slot (a new page when none has room).
    fn take_slots(a: &mut Arena, n: u32, gpu: bool) -> Option<u64> {
        let k = usize::from(!gpu);
        let mask = if n >= SLOTS_PER_PAGE { u16::MAX } else { (1u16 << n) - 1 };
        let page = match a.open[k].lowest(n) {
            Some(page) => page,
            None => {
                let page = Self::take_pages(a, PAGE, gpu)?;
                a.small[k].insert(page, 0);
                // (Full to empty: it is in no place yet.)
                a.open[k].moved(page, u16::MAX, 0);
                page
            }
        };
        let bits = a.small[k].get_mut(&page).expect("page");
        let was = *bits;
        let i = (0..=SLOTS_PER_PAGE - n).find(|&i| was & (mask << i) == 0)?;
        *bits |= mask << i;
        a.open[k].moved(page, was, *bits);
        Some(page + u64::from(i) * SLOT)
    }

    /// Gives a chunk back: its slots (and its page once empty) or its pages, merged with free neighbours.
    fn give(a: &mut Arena, at: u64, bytes: u64, gpu: bool) {
        if bytes == 0 {
            return;
        }
        if bytes < PAGE {
            let k = usize::from(!gpu);
            let n = bytes.div_ceil(SLOT) as u32;
            let page = at - at % PAGE;
            let i = ((at - page) / SLOT) as u32;
            let mask = if n >= SLOTS_PER_PAGE { u16::MAX } else { (1u16 << n) - 1 };
            let (was, now) = match a.small[k].get_mut(&page) {
                Some(bits) => {
                    let was = *bits;
                    *bits &= !(mask << i);
                    (was, *bits)
                }
                None => return,
            };
            a.used -= u64::from(n) * SLOT;
            a.live[k] -= u64::from(n) * SLOT;
            if now == 0 {
                a.small[k].remove(&page);
                a.open[k].moved(page, was, u16::MAX);
                Self::give_pages(a, page, PAGE);
            } else {
                a.open[k].moved(page, was, now);
            }
            return;
        }
        let len = bytes.next_multiple_of(PAGE);
        a.used -= len;
        a.live[usize::from(!gpu)] -= len;
        Self::give_pages(a, at, len);
    }

    fn give_pages(a: &mut Arena, mut at: u64, mut len: u64) {
        if let Some((&s, &l)) = a.free.range(..at).next_back()
            && s + l == at
        {
            a.free.remove(&s);
            at = s;
            len += l;
        }
        if let Some(&l) = a.free.get(&(at + len)) {
            a.free.remove(&(at + len));
            len += l;
        }
        a.free.insert(at, len);
    }
}

// --- Mips, streamed chunks, video planes ----------------------------------------------------------------------------

fn announced(range: Range<u64>, src: crate::tex::image::Source) -> usize {
    let n = crate::tex::announce(range.start, range.end.saturating_sub(range.start), src);
    counts().textures.fetch_add(n as u64, Ordering::Relaxed);
    n
}

/// A texture request landed at `range` (the console bytes are in title memory): its textures go up. The textures
/// queued.
pub fn mips_landed(range: Range<u64>) -> usize {
    counts().mips_landed.fetch_add(1, Ordering::Relaxed);
    announced(range, crate::tex::image::Source::Landed)
}

/// A title texture's title address (where its console bytes live), for the title's texture address function.
pub fn texture_address(resource: This) -> Option<u64> {
    crate::tex::image::address_of(resource)
}

/// Physical chunks placed at `ranges` by `by`: they go to card memory if they may, and their textures go up.
pub fn streamed_placed(ranges: &[Range<u64>], by: Placer) -> usize {
    counts().streamed_placed.fetch_add(ranges.len() as u64, Ordering::Relaxed);
    moved::placed(ranges, by);
    ranges.iter().map(|r| announced(r.clone(), crate::tex::image::Source::Placed)).sum()
}

/// Physical chunks released (title memory stays where it is; counted).
pub fn streamed_released(ranges: &[Range<u64>]) {
    counts().streamed_released.fetch_add(ranges.len() as u64, Ordering::Relaxed);
    moved::slab_released(ranges);
}

/// A decoded video frame was written at its planes' addresses.
pub fn video_written(planes: &[Range<u64>]) -> usize {
    counts().video_frames.fetch_add(1, Ordering::Relaxed);
    planes.iter().map(|r| announced(r.clone(), crate::tex::image::Source::Video)).sum()
}

// --- Copyback -----------------------------------------------------------------------------------------------------

/// Records into title list `list`, at its current point, a copy of `[mip, slice]` of title texture `texture` into the `room`
/// bytes of title memory at `dst`, its rows `pitch` bytes apart, for the CPU to read. The rows copied; none (counted) when
/// the texture or the destination cannot take the copy.
///
/// # Safety
/// `list` and `texture` are null or live title objects; the calling thread records `list` (the hook runs inside the
/// title's recording).
pub unsafe fn copyback(list: This, texture: This, part: [u32; 2], dst: u64, room: u64, pitch: u32) -> Option<u32> {
    if list.is_null() || texture.is_null() {
        return None;
    }
    let rows = crate::rec::copy::texture_to_rows(list, texture, part, dst, room, pitch);
    let count = if rows.is_some() { &counts().copyback } else { &counts().copyback_refused };
    count.fetch_add(1, Ordering::Relaxed);
    rows
}

/// The address at which the title's CPU reads what the card writes into `texture` ([`crate::rec::home::view`]); its own in
/// title memory where there can be none.
pub fn cpu_view(texture: This) -> Option<usize> {
    crate::rec::home::view(texture).or_else(|| {
        crate::obj::once!(warn, desc = ?crate::obj::resource::desc(texture), "lgx: no copy of a texture the title's CPU reads by address");
        crate::obj::resource::texture_in_title_memory(texture).map(|t| t.0 as usize)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: u64 = 0x10_0000_0000;

    /// M22b pager: CPU chunks from the low end, GPU chunks from the high end, small chunks in slots of their own
    /// kind's pages, frees merged back (no host queues: retired chunks pass at once).
    #[test]
    fn pager_packs_cpu_low_gpu_high_and_merges_frees() {
        let p = Pager::over(BASE, 64 * PAGE);
        let cpu = p.alloc(3 * PAGE, false).unwrap();
        let gpu = p.alloc(2 * PAGE + 1, true).unwrap();
        assert_eq!(cpu, BASE, "CPU from the low end");
        assert_eq!(gpu, BASE + 61 * PAGE, "GPU from the high end, whole pages");
        // Small chunks share a page of their kind.
        let s1 = p.alloc(SLOT, true).unwrap();
        let s2 = p.alloc(3 * SLOT - 100, true).unwrap();
        assert_eq!(s1 % PAGE, 0);
        assert_eq!(s2, s1 + SLOT, "the next free slots in the same page");
        assert_eq!(s1, BASE + 60 * PAGE, "the small GPU page from the high end");
        let c1 = p.alloc(100, false).unwrap();
        assert_eq!(c1, BASE + 3 * PAGE, "a CPU small page from the low end");
        let u = p.usage();
        assert_eq!((u.gpu, u.cpu), (3 * PAGE + 4 * SLOT, 3 * PAGE + SLOT));
        assert_eq!(u.free, 64 * PAGE - 8 * PAGE, "3 + 3 pages and two small pages");
        // Frees come back and merge: the whole arena is one run again.
        p.free(s1, SLOT, true);
        p.free(s2, 3 * SLOT - 100, true);
        p.free(gpu, 2 * PAGE + 1, true);
        p.free(c1, 100, false);
        p.free(cpu, 3 * PAGE, false);
        let u = p.usage();
        assert_eq!((u.used, u.free, u.retired), (0, 64 * PAGE, 0));
        assert_eq!((u.peak_gpu, u.peak_cpu), (3 * PAGE + 4 * SLOT, 3 * PAGE + SLOT));
        // No room: counted.
        assert!(p.alloc(65 * PAGE, true).is_none());
        assert_eq!(p.starved.load(Ordering::Relaxed), 1);
        assert_eq!(p.alloc(64 * PAGE, true), Some(BASE));
    }

    /// A full small page asks a new page; a chunk of 16 slots is a whole small page.
    #[test]
    fn pager_small_pages_fill_then_grow() {
        let p = Pager::over(BASE, 4 * PAGE);
        let first: Vec<u64> = (0..16).map(|_| p.alloc(SLOT, false).unwrap()).collect();
        assert!(first.iter().all(|&a| a / PAGE == BASE / PAGE));
        let next = p.alloc(SLOT, false).unwrap();
        assert_eq!(next, BASE + PAGE);
        let whole = p.alloc(16 * SLOT - 1, false).unwrap();
        assert_eq!(whole, BASE + 2 * PAGE);
        for a in first {
            p.free(a, SLOT, false);
        }
        assert_eq!(p.usage().free, 2 * PAGE, "the emptied page is back");
    }

    /// a small chunk is looked for only in pages with a free slot; a full page leaves that set and comes back
    /// to it with its first freed slot, so the next chunk lands there and not in a new page.
    #[test]
    fn pager_full_small_pages_leave_the_open_set() {
        let p = Pager::over(BASE, 8 * PAGE);
        let full: Vec<u64> = (0..16).map(|_| p.alloc(SLOT, true).unwrap()).collect();
        {
            let a = lock(&p.arena);
            assert!(a.open[0].is_empty(), "a full page is not open");
            assert_eq!(a.small[0].len(), 1);
        }
        p.free(full[5], SLOT, true);
        assert_eq!(p.alloc(SLOT, true), Some(full[5]), "the freed slot, not a new page");
        for &at in &full {
            p.free(at, SLOT, true);
        }
        let a = lock(&p.arena);
        assert!(a.open[0].is_empty() && a.small[0].is_empty(), "the emptied page left both sets");
        assert_eq!(a.free.values().sum::<u64>(), 8 * PAGE);
    }

    /// Whatever was taken and freed before, a small chunk goes to the lowest page with room, at its lowest slots: the
    /// places by free run answer as a walk of every open page does.
    #[test]
    fn pager_small_chunks_go_where_a_walk_of_all_pages_puts_them() {
        let walk = |a: &Arena, n: u32| {
            let mask = if n >= SLOTS_PER_PAGE { u16::MAX } else { (1u16 << n) - 1 };
            a.small[0].iter().find_map(|(&page, &bits)| {
                (0..=SLOTS_PER_PAGE - n).find(|&i| bits & (mask << i) == 0).map(|i| page + u64::from(i) * SLOT)
            })
        };
        let p = Pager::over(BASE, 256 * PAGE);
        let (mut held, mut seed, mut reused) = (Vec::new(), 0x9E37_79B9u32, 0);
        for _ in 0..6000 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let r = seed >> 8;
            if held.len() < 300 && r % 5 < 3 || held.is_empty() {
                let n = 1 + (r >> 4) % (SLOTS_PER_PAGE - 1);
                let expected = walk(&lock(&p.arena), n);
                let at = p.alloc(u64::from(n) * SLOT, true).unwrap();
                if let Some(e) = expected {
                    assert_eq!(at, e, "{n} slots");
                    reused += 1;
                }
                held.push((at, u64::from(n) * SLOT));
            } else {
                let (at, bytes) = held.swap_remove(r as usize % held.len());
                p.free(at, bytes, true);
            }
            let a = lock(&p.arena);
            assert_eq!(a.open[0].len(), a.small[0].values().filter(|&&b| b != u16::MAX).count());
        }
        assert!(reused > 1000, "{reused}");
        for (at, bytes) in held {
            p.free(at, bytes, true);
        }
        let a = lock(&p.arena);
        assert!(a.open[0].is_empty() && a.small[0].is_empty());
        assert_eq!(a.free.values().sum::<u64>(), 256 * PAGE);
    }

    /// frees between two submissions share one retirement epoch, and a passed epoch's buffers are kept for the
    /// next (no allocation per free once warm); every chunk comes back and the counts balance.
    #[test]
    fn pager_retirement_epochs_are_reused_and_balance() {
        let p = Pager::over(BASE, 64 * PAGE);
        for round in 0..3 {
            let got: Vec<u64> = (0..10).map(|i| p.alloc(if i % 2 == 0 { 2 * PAGE } else { SLOT }, i % 3 == 0).unwrap()).collect();
            for (i, &at) in got.iter().enumerate() {
                p.free(at, if i % 2 == 0 { 2 * PAGE } else { SLOT }, i % 3 == 0);
            }
            let u = p.usage();
            assert_eq!((u.used, u.gpu, u.cpu, u.retired, u.free), (0, 0, 0, 0, 64 * PAGE), "round {round}");
            let a = lock(&p.arena);
            assert!(a.retired.is_empty());
            assert_eq!(a.spare.len(), 1, "one epoch, reused every round");
        }
    }

    /// F4: a chunk freed while a queue holds operations back comes back only once they ran and the card is past them,
    /// not once it is past what the queue had submitted by then.
    #[test]
    fn a_chunk_waits_for_what_a_queue_held_at_its_release() {
        let p = Pager::over(BASE, 8 * PAGE);
        let stand = |point, left, entered| [Stand { queue: 0, point, held: Some(entered), left }, Stand { queue: 1, point: 3, held: None, left: 0 }];
        let card = |past: u64| move |q: u32| if q == 0 { past } else { 3 };
        let at = p.alloc(8 * PAGE, true).unwrap();
        p.free_at(at, 8 * PAGE, true, &stand(5, 10, 12), &mut card(5));
        assert_eq!(p.usage().retired, 1, "the card is past point 5, and what is held has no point yet");
        p.collect_at(&stand(6, 11, 13), &mut card(9));
        assert_eq!(p.usage().retired, 1, "one of the two is still held");
        // Both ran, up to point 7. The line was never empty: others have joined it.
        p.collect_at(&stand(7, 12, 15), &mut card(6));
        assert_eq!(p.usage().retired, 1, "on the card's queue, not done");
        p.collect_at(&stand(8, 13, 16), &mut card(7));
        assert_eq!((p.usage().retired, p.usage().free), (0, 8 * PAGE), "what joined later is not its concern");
    }

    /// Nothing held: a chunk comes back once every queue is past its point, as it always did.
    #[test]
    fn a_chunk_waits_for_the_points_at_its_release() {
        let p = Pager::over(BASE, 8 * PAGE);
        let at = p.alloc(PAGE, true).unwrap();
        let now = [Stand { queue: 2, point: 4, held: None, left: 0 }];
        p.free_at(at, PAGE, true, &now, &mut |_| 3);
        assert_eq!(p.usage().retired, 1);
        p.collect_at(&now, &mut |_| 4);
        assert_eq!(p.usage().retired, 0);
    }
}
