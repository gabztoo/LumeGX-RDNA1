//! `LGX_CARD_HEAP_MIB`: where each allocation of the title's write-combined heap lies follows from what it is for, not
//! from its offset. The first part of the heap is mapped card memory, the rest is RAM, and this allocator, in place of
//! the title's own for that heap, takes each allocation from the part it belongs in:
//!
//! - **Rays:** the area the title cuts its ray-tracing structures from, one piece of some 250 MiB. It has a span of card
//!   memory of its own that nothing else ever enters, so there is room for it in one piece whenever the title makes it.
//! - **Card:** all else that shaders use where the title has it: buffers, and whatever else asks. Both sides see the same
//!   bytes, so nothing is copied, watched or told.
//! - **RAM:** what shaders are not known to read there ([`Class::Ram`]): the title's shader code, the bytes of textures and targets
//!   (their images have card memory of their own), and buffers the processor reads back.
//!
//! - **Buffers:** those of the card's that the title's buffer maker makes. They lie with the rest of the card's; when its
//!   part has no room for one, further card memory is made for them ([`super::apart`]), as the title tells of its writes
//!   to them. RAM is what is left when the card has no memory for that either.
//!
//! These are preferences, not walls. What finds no room in its part takes room in another, the ray-tracing span last, so
//! nothing fails while the heap has a free piece that is long enough. Each such miss is counted and logged. Freed bytes are
//! handed out again at once, as the title's own allocator does, which has no fence either: the title frees what the card is
//! done with.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

const MIB: u64 = 1 << 20;
/// From here on an allocation counts as large: those come from the low end of the card's part, the others from its high
/// end, so that small ones do not cut up the room of the large.
const LARGE: u64 = 8 * MIB;
/// The span kept for the ray-tracing area, at the start of the card's part. The title asks for 250 MiB as a Series S and
/// for 500 as a Series X, and frees the old area before it makes the next (0x145B1A6E0).
pub(super) fn rays_span() -> u64 {
    match lgx_gpu_common::console::current() {
        lgx_gpu_common::console::Console::SeriesS => 256 * MIB,
        lgx_gpu_common::console::Console::SeriesX => 512 * MIB,
    }
}

/// What the title's buffers leave free of the card's part: they have card memory beside it to go to ([`super::apart`]), and
/// what comes late and has not, as the top of the ray-tracing structures, is read all over in each frame.
const KEPT: u64 = 32 * MIB;

/// Where the title's allocator object keeps its heap's address and size, and what other code of the title reads there:
/// the bytes handed out from the low end, the end of what that end may use, and the bytes handed out from the high end.
const BASE: usize = 0x20;
const SIZE: usize = 0x30;
const LOW: usize = 0x58;
const END: usize = 0x60;
const HIGH: usize = 0x70;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Class {
    #[default]
    Card,
    /// As [`Class::Card`], of the title's buffer maker: its writes are told ([`super::apart`]).
    Buffer,
    Rays,
    Ram,
}

thread_local! {
    static MAKING: Cell<Class> = const { Cell::new(Class::Card) };
}

/// Runs `f`, in which this thread allocates for `class`.
pub fn making<T>(class: Class, f: impl FnOnce() -> T) -> T {
    let before = MAKING.with(|c| c.replace(class));
    let result = f();
    MAKING.with(|c| c.set(before));
    result
}

/// A range of the heap, from and to.
type Part = (u64, u64);

/// The free room of the heap, by address: length by start.
struct Space {
    free: BTreeMap<u64, u64>,
}

impl Space {
    /// Takes `len` bytes at the lowest place they fit in `part` (`top`: the highest).
    fn take(&mut self, len: u64, align: u64, top: bool, part: Part) -> Option<u64> {
        let fit = |(&s, &n): (&u64, &u64)| {
            let (from, to) = (s.max(part.0), (s + n).min(part.1));
            let at = match top {
                true => to.checked_sub(len)? & !(align - 1),
                false => from.checked_next_multiple_of(align)?,
            };
            (at >= from && at.checked_add(len)? <= to).then_some((s, n, at))
        };
        // (The piece the part begins in may begin before it.)
        let first = self.free.range(..=part.0).next_back().map_or(part.0, |(&s, _)| s);
        let mut pieces = self.free.range(first..part.1.max(first));
        let (s, n, at) = if top { pieces.rev().find_map(fit) } else { pieces.find_map(fit) }?;
        self.cut(s, n, at, at + len);
        Some(at)
    }

    /// Takes `[at, to)` out of the free piece of `n` bytes at `s`.
    fn cut(&mut self, s: u64, n: u64, at: u64, to: u64) {
        self.free.remove(&s);
        for (from, to) in [(s, at), (to, s + n)] {
            if from < to {
                self.free.insert(from, to - from);
            }
        }
    }

    fn give(&mut self, mut at: u64, mut len: u64) {
        if let Some((&s, &n)) = self.free.range(..at).next_back().filter(|(s, n)| *s + *n == at) {
            self.free.remove(&s);
            (at, len) = (s, n + len);
        }
        if let Some(n) = self.free.remove(&(at + len)) {
            len += n;
        }
        self.free.insert(at, len);
    }

    /// The longest free piece inside `part`.
    fn longest(&self, part: Part) -> u64 {
        self.free.iter().map(|(&s, &n)| (s + n).min(part.1).saturating_sub(s.max(part.0))).max().unwrap_or(0)
    }
}

/// Bytes, and the most there ever were at one time.
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
struct Level {
    now: u64,
    peak: u64,
}

impl Level {
    fn add(&mut self, n: u64) {
        self.now += n;
        self.peak = self.peak.max(self.now);
    }
}

struct Live {
    len: u64,
    class: Class,
    /// Not where it belongs: there was no room.
    astray: bool,
}

/// What did not lie where it belongs: how many allocations, and their bytes alive now.
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub struct Astray {
    pub count: u64,
    pub bytes: u64,
}

struct Heap {
    /// The allocator object of the title's this stands in for.
    guest: usize,
    base: u64,
    size: u64,
    /// The end of the ray-tracing area's span, and of the card's part.
    span: u64,
    card: u64,
    /// Nothing reads the ray-tracing area ([`crate::trees::simple_asked`]): it is RAM, and the card's part has no span for it.
    unread: bool,
    space: Space,
    live: BTreeMap<u64, Live>,
    /// Bytes handed out from the low end; where the room for them ends; bytes taken from there on, with what aligning
    /// cost. As the title's own functions count them.
    low: u64,
    end: u64,
    high: u64,
    /// Bytes asked for as [`Class::Card`] and [`Class::Rays`] together, wherever they lie; as [`Class::Ram`]; and those
    /// that lie in card memory.
    wanted: Level,
    ram: Level,
    held: Level,
    /// Card allocations in RAM, and RAM allocations on the card.
    astray: Astray,
    pressed: Astray,
    /// Allocations that found no room anywhere.
    failed: u64,
    /// The levels' peaks as last logged.
    said: [u64; 3],
    /// Ranges cut out of the RAM part that have card memory of their own, the free room in them, and the bytes in use.
    zones: Vec<Part>,
    apart: Space,
    spilled: Level,
    /// Makes such a range of an address and a length: false if not there, `None` if nowhere.
    zone: fn(u64, u64) -> Option<bool>,
}

/// The least that is made at once, and what of the RAM part stays RAM.
const ZONE: u64 = 32 * MIB;
const RAM_KEPT: u64 = 512 * MIB;

impl Heap {
    fn new(guest: usize, base: u64, size: u64, card: u64, rays: u64) -> Self {
        // (A card part too small for the span beside anything else has none: the area competes with the rest.)
        let span = if card >= rays + 32 * MIB { rays } else { 0 };
        Heap {
            guest,
            base,
            size,
            span: base + span,
            card: base + card,
            unread: false,
            space: Space { free: BTreeMap::from([(base, size)]) },
            live: BTreeMap::new(),
            low: 0,
            end: size,
            high: 0,
            wanted: Level::default(),
            ram: Level::default(),
            held: Level::default(),
            astray: Astray::default(),
            pressed: Astray::default(),
            failed: 0,
            said: [0; 3],
            zones: Vec::new(),
            apart: Space { free: BTreeMap::new() },
            spilled: Level::default(),
            zone: |_, _| None,
        }
    }

    /// Room for a buffer in card memory made beside the card's part, made now if there is none.
    fn spill(&mut self, len: u64, align: u64) -> Option<u64> {
        let found = |h: &mut Self| {
            let Heap { zones, apart, .. } = h;
            zones.iter().find_map(|&z| apart.take(len, align, false, z))
        };
        if let Some(at) = found(self) {
            return Some(at);
        }
        let step = super::title::HEAP_STEP;
        let want = len.checked_add(align)?.max(ZONE).checked_next_multiple_of(step)?;
        let end = self.base + self.end;
        let ram: u64 = self.space.free.iter().map(|(&s, &n)| (s + n).min(end).saturating_sub(s.max(self.card))).sum();
        if ram < want + RAM_KEPT {
            return None;
        }
        // From the low end up, in whole steps: what was handed out before has its memory, and is refused. The piece at the
        // high end is the only one [`Heap::alloc_high`] may take from: it stays one, with room.
        let free: Vec<Part> = self.space.free.iter().map(|(&s, &n)| (s, n)).collect();
        for (s, n) in free {
            let to = if s < end && s + n >= end { end.saturating_sub(RAM_KEPT) } else { s + n };
            let mut at = self.base + (s.max(self.card) - self.base).next_multiple_of(step);
            while at + want <= to {
                if (self.zone)(at, want)? {
                    self.space.cut(s, n, at, at + want);
                    self.zones.push((at, at + want));
                    self.apart.free.insert(at, want);
                    return found(self);
                }
                at += step;
            }
        }
        None
    }

    fn in_zone(&self, at: u64) -> bool {
        self.zones.iter().any(|z| z.0 <= at && at < z.1)
    }

    /// Where `class` looks for room, in this order. The last is the whole heap.
    fn places(&self, class: Class) -> [Part; 3] {
        let (from, to) = (self.base, self.base + self.size);
        match class {
            Class::Rays => [(from, self.span), (from, self.card), (from, to)],
            // (A small part of the card's is for whoever comes first.)
            Class::Buffer if self.card - self.span >= 4 * KEPT => [(self.span + KEPT, self.card), (self.span, to), (from, to)],
            Class::Card | Class::Buffer => [(self.span, self.card), (self.span, to), (from, to)],
            Class::Ram => [(self.card, to), (self.span, to), (from, to)],
        }
    }

    /// The bytes of `[at, at + len)` that are card memory.
    fn on_card(&self, at: u64, len: u64) -> u64 {
        self.card.min(at + len).saturating_sub(at)
    }

    fn level(&mut self, class: Class) -> &mut Level {
        if class == Class::Ram { &mut self.ram } else { &mut self.wanted }
    }

    fn misses(&mut self, class: Class) -> &mut Astray {
        if class == Class::Ram { &mut self.pressed } else { &mut self.astray }
    }

    fn alloc(&mut self, class: Class, len: u64, align: u64) -> Option<u64> {
        // (Small things the area's maker makes beside it are not the area.)
        let class = match class {
            Class::Rays if len < LARGE => Class::Card,
            Class::Rays if self.unread => Class::Ram,
            class => class,
        };
        // As the title's own: no bytes are one, no alignment is 16, and none is under 4.
        let asked = len;
        let align = if align == 0 { 16 } else { align.max(4) }.checked_next_power_of_two()?;
        let len = len.max(1).checked_next_multiple_of(align)?;
        let top = matches!(class, Class::Card | Class::Buffer) && len < LARGE;
        let [own, others @ ..] = self.places(class);
        let mut at = self.space.take(len, align, top, own);
        if at.is_none() && class == Class::Buffer {
            at = self.spill(len, align);
        }
        let Some(at) = at.or_else(|| others.into_iter().find_map(|part| self.space.take(len, align, top, part))) else {
            self.failed += 1;
            super::proof::void("an allocation of the title's heap failed");
            tracing::error!(asked, align, ?class, failed = self.failed, longest = self.longest(), low_mib = self.low >> 20, high_mib = self.high >> 20, "lgx heap: the title's heap has no room; this run says nothing about speed");
            return None;
        };
        let spilled = self.in_zone(at);
        let on_card = if spilled { len } else { self.on_card(at, len) };
        if spilled {
            self.spilled.add(len);
        }
        let astray = if class == Class::Ram { on_card > 0 } else { on_card < len };
        if astray {
            if class != Class::Ram {
                super::proof::void("something of the title's heap that belongs on the card lies in RAM");
            }
            let to = self.misses(class);
            to.count += 1;
            to.bytes += len;
            let (count, bytes) = (to.count, to.bytes);
            if count.is_power_of_two() || len >= LARGE {
                let what = if class == Class::Ram { "the heap's RAM is full, this takes card memory" } else { "no room in the card's memory, the card reads some of this over the bus: right but slow, this run says nothing about speed" };
                tracing::error!(at = format_args!("{at:#x}"), len, align, ?class, count, mib = bytes >> 20, card_longest = self.space.longest((self.span, self.card)), ram_longest = self.space.longest((self.card, self.base + self.size)), "lgx heap: {what}");
            }
        }
        self.low += len;
        self.held.add(on_card);
        self.level(class).add(len);
        self.live.insert(at, Live { len, class, astray });
        self.report(32 * MIB);
        Some(at)
    }

    /// The title's allocation from the high end, for good, by its rule (0x14221A750): from the free piece that ends where
    /// the low end's room ends and from no other, not the whole of it, and what aligning costs is taken too.
    fn alloc_high(&mut self, class: Class, len: u64, align: u64) -> Option<u64> {
        let end = self.base + self.end;
        let found = self.space.free.range(..end).next_back().map(|(&s, &n)| (s, n)).filter(|(s, n)| s + n == end);
        let at = found.and_then(|(s, n)| {
            let at = self.end.checked_sub(len.max(1))? & align.wrapping_neg();
            (self.base + at > s).then_some((s, n, at))
        });
        let Some((s, n, at)) = at else {
            self.failed += 1;
            super::proof::void("an allocation of the title's heap failed");
            tracing::error!(len, align, "lgx heap: no room at the high end of the title's heap; this run says nothing about speed");
            return None;
        };
        self.space.cut(s, n, self.base + at, end);
        // (RAM for good, whatever asks: what lies there on the card's behalf is counted as astray.)
        let taken = self.end - at;
        self.ram.add(taken);
        if class != Class::Ram {
            self.astray.count += 1;
            self.astray.bytes += taken;
            super::proof::void("something of the title's heap that belongs on the card lies in RAM");
            tracing::error!(at = format_args!("{:#x}", self.base + at), len, ?class, "lgx heap: from the high end of the title's heap, the card reads this over the bus: right but slow, this run says nothing about speed");
        }
        self.high += taken;
        self.end = at;
        Some(self.base + at)
    }

    /// (What comes from the high end is not in the list, as in the title's own allocator, and stays.)
    fn free(&mut self, at: u64) {
        let Some(l) = self.live.remove(&at) else { return };
        if l.astray {
            self.misses(l.class).bytes -= l.len;
        }
        self.low -= l.len;
        self.level(l.class).now -= l.len;
        if self.in_zone(at) {
            self.held.now -= l.len;
            self.spilled.now -= l.len;
            self.apart.give(at, l.len);
        } else {
            self.held.now -= self.on_card(at, l.len);
            self.space.give(at, l.len);
        }
    }

    fn size_of(&self, at: u64) -> u64 {
        self.live.get(&at).map_or(0, |l| l.len)
    }

    fn longest(&self) -> u64 {
        self.space.longest((self.base, self.base + self.size))
    }

    /// Logs the peaks if one has grown by `step` bytes since they were last logged.
    fn report(&mut self, step: u64) {
        let peaks = [self.wanted.peak, self.ram.peak, self.held.peak];
        if peaks.iter().zip(self.said).all(|(&p, said)| p < said + step) {
            return;
        }
        self.said = peaks;
        tracing::info!(wanted = peaks[0], ram = peaks[1], held = peaks[2], card_longest = self.space.longest((self.span, self.card)), ram_longest = self.space.longest((self.card, self.base + self.size)),
            spilled = self.spilled.peak, zones = self.zones.len(), sent = super::apart::totals().1, astray = self.astray.count, astray_bytes = self.astray.bytes, pressed = self.pressed.count, failed = self.failed, live = self.live.len(), "lgx heap: the most the title's heap held (bytes)");
    }

    /// What the title's other code reads in its allocator object, as its own functions leave it.
    ///
    /// # Safety
    /// `self.guest` is the title's live allocator object.
    unsafe fn tell(&self) {
        for (at, value) in [(LOW, self.low), (END, self.end), (HIGH, self.high)] {
            // SAFETY: by contract; aligned fields of the object.
            unsafe { ((self.guest + at) as *mut u64).write(value) };
        }
    }
}

/// The address of the title's allocator object for the heap; 0 until every hook this needs is in place ([`arm`]).
static GUEST: AtomicUsize = AtomicUsize::new(0);
static HEAP: Mutex<Option<Heap>> = Mutex::new(None);
static REFUSED: AtomicBool = AtomicBool::new(false);

/// All five functions of the title's allocator are detoured, and those that allocate for [`Class::Ram`]: from now on the
/// heap of the allocator object at `guest` is laid out here, if part of it is card memory for that.
pub fn arm(guest: usize) {
    GUEST.store(guest, Ordering::Release);
}

fn lock() -> MutexGuard<'static, Option<Heap>> {
    HEAP.lock().unwrap_or_else(|e| e.into_inner())
}

/// Runs `f` on the heap if the allocator object at `guest` is its own. `None`: the title's function is to do it (another
/// heap's allocator, as the ray-tracing area's; or this is off). Which of the two holds is settled at the first call, so
/// that no allocation of one is ever freed by the other.
fn with<T>(guest: usize, f: impl FnOnce(&mut Heap) -> T) -> Option<T> {
    if guest == 0 || guest != GUEST.load(Ordering::Acquire) || REFUSED.load(Ordering::Acquire) {
        return None;
    }
    let mut heap = lock();
    if heap.is_none() && !REFUSED.load(Ordering::Acquire) {
        // SAFETY: the title's allocator object, made before its first use.
        let [base, size] = [BASE, SIZE].map(|at| unsafe { ((guest + at) as *const u64).read() });
        match super::wc::card_heap(base).filter(|&card| card <= size && size <= u64::from(u32::MAX)) {
            Some(card) => {
                tracing::info!(at = format_args!("{base:#x}"), card_mib = card >> 20, mib = size >> 20, "lgx heap: the title's heap is laid out by class");
                super::proof::holds(super::proof::HEAP);
                let unread = crate::trees::simple_asked();
                let rays = if unread { 0 } else { rays_span() };
                *heap = Some(Heap { zone: super::apart::zone, unread, ..Heap::new(guest, base, size, card, rays) });
            }
            None => {
                tracing::error!(at = format_args!("{base:#x}"), mib = size >> 20, "lgx heap: no card memory in the title's heap; the title lays it out, and the card reads all of it over the bus: this run says nothing about speed");
                super::proof::void("the title's heap lies in RAM");
                REFUSED.store(true, Ordering::Release);
            }
        }
    }
    heap.as_mut().map(f)
}

/// In place of the title's two allocating functions: the address, 0 without room. `None`: the title's is to run.
pub fn alloc(guest: usize, len: u64, align: u64, high: bool) -> Option<u64> {
    let class = MAKING.with(Cell::get);
    with(guest, |h| {
        let at = if high { h.alloc_high(class, len, align) } else { h.alloc(class, len, align) };
        // SAFETY: the object the title just called.
        unsafe { h.tell() };
        at.unwrap_or(0)
    })
}

/// In place of its freeing function: unknown addresses are ignored, as there. The images made for views of what lay there
/// go first, while nobody else can be given the address: the next owner's texture is another one, whatever its shape.
/// (Work in flight that reads them keeps their memory: they go as all images do.)
pub fn free(guest: usize, at: u64) -> Option<()> {
    let len = size_of(guest, at)?;
    if len > 0 {
        crate::obj::resource::views_freed(at, len);
        super::apart::freed(at, len);
    }
    with(guest, |h| {
        h.free(at);
        // SAFETY: as above.
        unsafe { h.tell() };
    })
}

pub fn size_of(guest: usize, at: u64) -> Option<u64> {
    with(guest, |h| h.size_of(at))
}

pub fn longest(guest: usize) -> Option<u64> {
    with(guest, |h| h.longest())
}

/// A buffer view was made of `len` bytes at `at`: is that an allocation taken for one no shader reads? It works, but the
/// card reads it over the bus, so the log says which one belongs on the card.
pub fn viewed(at: u64, len: u64) {
    /// Those read so far, and their lengths.
    static SAID: Mutex<BTreeMap<u64, u64>> = Mutex::new(BTreeMap::new());
    /// A handful of small ones, which the card writes for the processor, cost nothing that a timing would show.
    const MATTERS: u64 = 1 << 20;
    if GUEST.load(Ordering::Relaxed) == 0 || len == 0 {
        return;
    }
    let found = lock().as_ref().and_then(|h| {
        let (&start, l) = h.live.range(..=at).next_back()?;
        (l.class == Class::Ram && at < start + l.len).then_some((start, l.len))
    });
    let Some((start, of)) = found else { return };
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    // (Each once, and past the first 64 at every doubling, with how many there were.)
    if said.insert(start, of).is_some() {
        return;
    }
    if said.values().sum::<u64>() >= MATTERS {
        super::proof::void("shaders read an allocation that was made for RAM");
    }
    if said.len() <= 64 || said.len().is_power_of_two() {
        tracing::warn!(allocations = said.len(), at = format_args!("{at:#x}"), len, allocation = format_args!("{start:#x}"), of, "lgx heap: a buffer view of an allocation kept in RAM (the card reads it over the bus)");
    }
}

/// Logs the peaks if they have grown at all: called now and then, so that the log holds the last of them.
pub fn report() {
    if GUEST.load(Ordering::Relaxed) != 0
        && let Some(h) = lock().as_mut()
    {
        h.report(1);
    }
}

/// Card allocations that lie in RAM now, and those that ever did.
pub fn astray() -> Astray {
    lock().as_ref().map_or(Astray::default(), |h| h.astray)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: u64 = 0x41_0000_0000;
    const RAYS: u64 = 256 * MIB;

    fn heap() -> Heap {
        Heap::new(0, AT, 3840 * MIB, 736 * MIB, RAYS)
    }

    fn on_card(at: u64) -> bool {
        (AT..AT + 736 * MIB).contains(&at)
    }

    /// The ray-tracing area has its room in one piece when the rest of the card's part is full or in pieces.
    #[test]
    fn nothing_else_enters_the_ray_tracing_span_while_there_is_other_room() {
        let mut h = heap();
        let all: Vec<u64> = (0..5).map(|_| h.alloc(Class::Card, 92 * MIB, 16).unwrap()).collect();
        assert!(all.iter().all(|&at| on_card(at)));
        all.iter().step_by(2).for_each(|&at| h.free(at));
        let small: Vec<u64> = (0..5000).map(|_| h.alloc(Class::Card, 100_000, 256).unwrap()).collect();
        assert!(small.iter().chain(&all).all(|&at| at >= AT + RAYS));
        let area = h.alloc(Class::Rays, 262_144_000, 256).unwrap();
        assert_eq!(area, AT);
        // One too large for its span has to lie elsewhere, and is counted.
        h.free(area);
        let before = h.astray;
        assert!(h.alloc(Class::Rays, 500 * MIB, 256).unwrap() >= AT + 736 * MIB);
        assert_eq!(h.astray, Astray { count: before.count + 1, bytes: before.bytes + 500 * MIB });
        assert!(h.alloc(Class::Rays, 4096, 256).unwrap() >= AT + RAYS, "small things are not the area");
    }

    /// With the light without rays the area takes nothing of the card, and the rest has all of a part that is smaller by it.
    #[test]
    fn an_area_nothing_reads_is_ram() {
        let mut h = Heap { unread: true, ..Heap::new(0, AT, 3840 * MIB, 480 * MIB, 0) };
        assert!(h.alloc(Class::Rays, 250 * MIB, 0x10000).unwrap() >= AT + 480 * MIB);
        assert_eq!((h.held.now, h.astray), (0, Astray::default()));
        let all: Vec<u64> = (0..5).map(|_| h.alloc(Class::Card, 96 * MIB, 16).unwrap()).collect();
        assert!(all.iter().all(|&at| at + 96 * MIB <= AT + 480 * MIB));
        assert!(h.alloc(Class::Rays, 4096, 256).is_some());
    }

    /// RAM allocations take card memory only when the RAM is full, and then rather than fail: the title's own allocator
    /// would have found that room. The ray-tracing span goes last.
    #[test]
    fn full_ram_takes_the_room_there_is() {
        let mut h = heap();
        assert!(h.alloc(Class::Ram, 3104 * MIB, 16).is_some_and(|at| !on_card(at)));
        assert_eq!(h.pressed, Astray::default());
        let one = h.alloc(Class::Ram, MIB, 16).unwrap();
        assert!(on_card(one) && one >= AT + RAYS);
        assert_eq!(h.pressed, Astray { count: 1, bytes: MIB });
        assert!(h.alloc(Class::Ram, 479 * MIB, 16).unwrap() >= AT + RAYS);
        assert!(h.alloc(Class::Ram, 256 * MIB, 16).unwrap() == AT);
        assert_eq!((h.alloc(Class::Ram, 16, 16), h.failed), (None, 1));
    }

    /// A free piece on both sides of a part's end counts as one.
    #[test]
    fn a_part_s_end_does_not_cut_up_the_room() {
        let mut h = heap();
        let at = h.alloc(Class::Card, 3400 * MIB, 16).unwrap();
        assert!(at < AT + 736 * MIB && at + 3400 * MIB > AT + 736 * MIB);
        assert_eq!((h.astray.count, h.held.now, h.wanted.now), (1, AT + 736 * MIB - at, 3400 * MIB));
        h.free(at);
        assert_eq!((h.held.now, h.longest(), h.space.free.len()), (0, 3840 * MIB, 1));
    }

    /// The ray-tracing area lies on the card whole, wherever in the order of allocations it comes and however often it is
    /// made again.
    #[test]
    fn the_ray_tracing_area_is_on_the_card_at_any_time() {
        for before in [0u64, 1, 40, 200] {
            let mut h = heap();
            for i in 0..before {
                let class = if i % 3 == 0 { Class::Ram } else { Class::Card };
                h.alloc(class, (i % 7 + 1) * 300_000, 256).unwrap();
            }
            for len in [250 * MIB, 180 * MIB, 250 * MIB] {
                let at = h.alloc(Class::Rays, len, 0x10000).unwrap();
                assert!(on_card(at) && on_card(at + len - 1), "{before} before, {len:#x}");
                h.free(at);
            }
            assert_eq!(h.astray, Astray::default());
        }
    }

    /// The ray-tracing area and eight buffers of 60 MiB, whose headers leave no room for the eighth: it gets card memory
    /// beside its RAM, which later ones share, and nothing lies in RAM alone.
    #[test]
    fn a_buffer_without_room_gets_card_memory_of_its_own() {
        let mut h = Heap { zone: |_, _| Some(true), ..heap() };
        h.alloc(Class::Rays, 250 * MIB, 0x10000).unwrap();
        h.alloc(Class::Buffer, 64, 16).unwrap();
        let all: Vec<u64> = (0..8).map(|_| h.alloc(Class::Buffer, 60 * MIB, 16).unwrap()).collect();
        assert!(all[..7].iter().all(|&at| on_card(at)));
        assert!(!on_card(all[7]) && h.in_zone(all[7]) && h.in_zone(all[7] + 60 * MIB - 1));
        assert_eq!((h.astray, h.zones.len(), h.spilled.now), (Astray::default(), 1, 60 * MIB));
        assert_eq!((h.zones[0].0 - AT) % (16 * MIB), 0);
        assert_eq!(h.held.now, h.wanted.now);
        // RAM never takes from there, however full it is, and other things of the card's do not either.
        let ram = 3104 * MIB - (h.zones[0].1 - h.zones[0].0);
        assert!(h.alloc(Class::Ram, ram, 16).is_some_and(|at| !h.in_zone(at)));
        assert!(h.alloc(Class::Ram, MIB, 16).is_none_or(|at| !h.in_zone(at)));
        h.free(all[7]);
        assert_eq!((h.spilled.now, h.astray.bytes), (0, 0));
        assert_eq!(h.alloc(Class::Buffer, 61 * MIB, 16), Some(all[7]), "the same room again");
    }

    /// Small buffers fill the card's part before the ray-tracing structures' tops are made: those still lie on the card.
    #[test]
    fn what_has_no_other_card_memory_finds_room_behind_the_buffers() {
        let mut h = Heap { zone: |_, _| Some(true), ..heap() };
        h.alloc(Class::Rays, 250 * MIB, 0x10000).unwrap();
        while h.zones.is_empty() {
            h.alloc(Class::Buffer, 150_000, 16).unwrap();
        }
        for len in [836_608, 12_033_024, 8_913_920, 70_656] {
            assert!(h.alloc(Class::Card, len, 256).is_some_and(|at| on_card(at) && on_card(at + len - 1)));
        }
        assert_eq!(h.astray, Astray::default());
    }

    /// Free room in pieces too short for the next buffer: it lies on the card all the same.
    #[test]
    fn room_in_pieces_sends_no_buffer_to_ram() {
        for (made, freed, last) in [(vec![60; 8], [0, 2, 4, 6], 180), (vec![68, 64, 64, 64, 64, 64, 64], [1, 3, 5, 5], 96)] {
            let mut h = Heap { zone: |_, _| Some(true), ..heap() };
            h.alloc(Class::Rays, 250 * MIB, 0x10000).unwrap();
            h.alloc(Class::Ram, MIB, 16).unwrap();
            let all: Vec<u64> = made.iter().map(|&mib| h.alloc(Class::Buffer, mib * MIB, 16).unwrap()).collect();
            freed.iter().for_each(|&i| h.free(all[i]));
            let at = h.alloc(Class::Buffer, last * MIB, 16).unwrap();
            assert!(on_card(at) || h.in_zone(at));
            assert_eq!(h.astray, Astray::default());
        }
    }

    /// The title's allocations from the high end find their room with zones made, and after all of those are empty again.
    #[test]
    fn zones_leave_the_high_end_its_room() {
        let mut h = Heap { zone: |_, _| Some(true), ..heap() };
        h.alloc(Class::Card, 480 * MIB, 16).unwrap();
        h.alloc(Class::Ram, 100 * MIB, 16).unwrap();
        let mut all = Vec::new();
        while h.zones.len() < 40 {
            let at = h.alloc(Class::Buffer, 60 * MIB, 16).unwrap();
            if !h.in_zone(at) {
                break;
            }
            all.push(at);
        }
        assert!(all.len() > 30 && h.zones.len() < 40, "they stop while RAM is left");
        assert_eq!(h.alloc_high(Class::Ram, 400 * MIB, 256), Some(AT + 3440 * MIB));
        all.iter().for_each(|&at| h.free(at));
        assert_eq!(h.alloc_high(Class::Ram, MIB, 256), Some(AT + 3439 * MIB));
        assert_eq!(h.failed, 0);
    }

    /// Steps that have memory already are passed over; where none can be made, RAM is what is left, and counted.
    #[test]
    fn a_zone_is_made_of_steps_nobody_has_had() {
        let mut h = Heap { zone: |at, _| Some(at >= AT + 2048 * MIB), ..heap() };
        h.alloc(Class::Card, 480 * MIB, 16).unwrap();
        let at = h.alloc(Class::Buffer, 40 * MIB, 16).unwrap();
        assert!(h.in_zone(at) && at >= AT + 2048 * MIB);
        assert!(!h.in_zone(h.live.keys().copied().next().unwrap()));
        let mut h = heap();
        h.alloc(Class::Card, 480 * MIB, 16).unwrap();
        h.alloc(Class::Buffer, 40 * MIB, 16).unwrap();
        assert_eq!((h.zones.len(), h.astray), (0, Astray { count: 1, bytes: 40 * MIB }));
    }

    #[test]
    fn classes_lie_apart() {
        let mut h = heap();
        let card = h.alloc(Class::Card, 24 * MIB, 16).unwrap();
        let ram = h.alloc(Class::Ram, 246 * MIB, 256).unwrap();
        assert!(on_card(card) && !on_card(ram));
        assert_eq!((h.size_of(card), h.size_of(ram), h.size_of(card + 16)), (24 * MIB, 246 * MIB, 0));
    }

    /// From the high end: the title's rule. Only the piece that ends at the end, never all of it, with what aligning costs.
    #[test]
    fn the_high_end_follows_the_title_s_rule() {
        let mut h = heap();
        let at = h.alloc_high(Class::Ram, 1000, 256).unwrap();
        assert_eq!(at, AT + 3840 * MIB - 1024);
        assert_eq!((h.low, h.end, h.high), (0, 3840 * MIB - 1024, 1024));
        assert_eq!(h.alloc_high(Class::Ram, 0, 1), Some(at - 1));
        h.free(at);
        assert_eq!((h.size_of(at), h.high), (0, 1025), "what comes from the high end stays");
        assert_eq!(h.alloc_high(Class::Ram, 16, 0), None, "the title's mask of no alignment is none");
        // All of the piece is refused, and so is a hole elsewhere.
        let mut h = Heap::new(0, AT, 64 * MIB, 0, RAYS);
        assert_eq!(h.alloc_high(Class::Ram, 64 * MIB, 4), None);
        let first = h.alloc(Class::Ram, 32 * MIB, 4).unwrap();
        h.alloc(Class::Ram, 32 * MIB, 4).unwrap();
        h.free(first);
        assert_eq!(h.alloc_high(Class::Ram, MIB, 4), None);
        assert_eq!((h.end, h.high), (64 * MIB, 0));
    }

    /// Without room on the card an allocation still works, in RAM, and is counted while it lives; what was wanted counts
    /// it too.
    #[test]
    fn a_full_card_part_is_counted() {
        let mut h = heap();
        let first = h.alloc(Class::Card, 400 * MIB, 16).unwrap();
        let mut second = h.alloc(Class::Card, 100 * MIB, 16).unwrap();
        assert!(on_card(first) && !on_card(second + 100 * MIB - 1));
        assert_eq!(h.astray, Astray { count: 1, bytes: 100 * MIB });
        for _ in 0..3 {
            h.free(second);
            assert_eq!(h.astray.bytes, 0);
            second = h.alloc(Class::Card, 100 * MIB, 16).unwrap();
        }
        assert_eq!(h.wanted, Level { now: 500 * MIB, peak: 500 * MIB }, "at one time, not the sum of all");
        assert_eq!(h.alloc(Class::Card, 4000 * MIB, 16), None);
    }

    /// Any order of allocations and frees: none overlap, all are aligned and inside, and in the end the room is whole.
    #[test]
    fn allocations_never_overlap_and_all_room_comes_back() {
        // (In a small heap too, where they press into each other's parts.)
        for (size, card) in [(3840 * MIB, 736 * MIB), (1200 * MIB, 400 * MIB)] {
            let mut h = Heap::new(0, AT, size, card, RAYS);
            let mut x = 0x9E37_79B9_7F4A_7C15u64;
            let mut roll = |n: u64| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x % n
            };
            let mut held: Vec<(u64, u64)> = Vec::new();
            for _ in 0..20_000 {
                if roll(5) < 3 && held.len() < 400 {
                    let (len, align) = (roll(6 * MIB) + 1, 1 << roll(17));
                    let class = if roll(3) == 0 { Class::Ram } else { Class::Card };
                    let Some(at) = h.alloc(class, len, align) else {
                        assert!(h.longest() < len + 2 * align.max(4), "refused though there is room");
                        continue;
                    };
                    assert_eq!(at % align, 0);
                    assert!(at >= AT && at + len <= AT + size);
                    assert!(held.iter().all(|&(s, n)| at + len <= s || s + n <= at));
                    held.push((at, len));
                } else if !held.is_empty() {
                    let (at, len) = held.swap_remove(roll(held.len() as u64) as usize);
                    assert!(h.size_of(at) >= len);
                    h.free(at);
                    h.free(at);
                }
            }
            held.iter().for_each(|&(at, _)| h.free(at));
            assert_eq!((h.low, h.wanted.now, h.ram.now, h.held.now), (0, 0, 0, 0));
            assert_eq!((h.astray.bytes, h.pressed.bytes), (0, 0));
            assert_eq!(h.space.free, BTreeMap::from([(AT, size)]));
        }
    }

    /// What the title's other code reads in the object.
    #[test]
    fn the_object_says_what_is_handed_out() {
        let mut object = [0u64; 20];
        let mut h = heap();
        h.guest = object.as_mut_ptr() as usize;
        h.alloc(Class::Card, 3 * MIB, 16).unwrap();
        h.alloc(Class::Ram, 5 * MIB, 16).unwrap();
        h.alloc_high(Class::Ram, MIB, 16).unwrap();
        // SAFETY: an object of ours, long enough for all three fields.
        unsafe { h.tell() };
        assert_eq!([LOW, END, HIGH].map(|at| object[at / 8]), [8 * MIB, 3839 * MIB, MIB]);
    }

    #[test]
    fn a_class_holds_for_its_call_alone() {
        let now = || MAKING.with(Cell::get);
        making(Class::Ram, || {
            assert_eq!(now(), Class::Ram);
            making(Class::Card, || assert_eq!(now(), Class::Card));
            assert_eq!(now(), Class::Ram);
        });
        assert_eq!(now(), Class::Card);
    }
}
