//! The title's address space on the card: which memory stands behind an address, how it is dealt out, and when it may be
//! another's.
//!
//! The title has one kind of address for the processor and the card and stores it in views, tables and root arguments. So
//! the card gets the same space: reserved buffers ("windows"), one for each [`STEP`] of it that is used. A window is two
//! steps long, so what begins in one and is no longer than a step ends in it. **An address becomes the card's by one
//! table entry and one addition** ([`Space::card`]), with no lock, no search and nothing noted for the list that asks.
//!
//! **Dealing out.** Memory stands behind an address in pieces of 64 KiB ([`GRANULE`], a tile), from the first
//! [`Space::hold`] on. The pieces come from heaps of [`HEAP`] bytes.
//!
//! **What programs write** gets memory of the card's that the processor does not see ([`Home::Alone`]), as buffers of the
//! card's have anywhere: the processor seldom writes there. What new memory a granule gets is said by whoever holds it first; one that
//! things of both kinds lie in works either way, as each granule says for itself how it is written.
//!
//! **Two homes.** A granule's bytes lie in memory of the card's ([`Home::Card`]) or are the title's own, opened for the card
//! where they lie ([`Home::Title`]): for what processor and card both use at any time. A granule has one home. Whoever
//! wants the other one while it is held is told so ([`Refused::OtherHome`]), and nothing is done.
//!
//! **What the processor writes.** Where it can write the card's memory in place, a stretch is written there when the title
//! says it is done with it ([`Space::write`]); that is right for the reason it is on the console: the title does not write
//! what a list still reads. Where it cannot, the stretch is marked, and the next submission copies what is marked
//! ([`Space::changed`], [`crate::changed`]). Everything else is the same for both.
//!
//! **Giving back.** Lists note nothing. A granule nobody holds any more is kept until every list begun up to the frame it
//! was let go in is through ([`Space::through`]), and is dealt out again only then. Held again before that, it stays as it is.
//!
//! What makes heaps, windows and mappings is behind [`Card`]; this module has no device.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::atomic::Ordering::{AcqRel, Acquire, Relaxed, Release};
use std::sync::atomic::{AtomicU32, AtomicU64};
use std::sync::{Mutex, MutexGuard, OnceLock};

use crate::changed::{Changed, Marks};

/// Title addresses lie below this.
pub const SPAN: u64 = 1 << 47;
/// How far apart windows begin, and the longest thing that surely lies in one.
pub const STEP: u64 = 2 << 30;
/// How much is given memory at a time: a tile of D3D12's.
pub const GRANULE: u64 = 64 << 10;
/// The bytes of a heap.
pub const HEAP: u64 = 4 << 20;
/// Bytes of heaps with nothing in them that stay for the next who asks.
const SPARE: u64 = 48 << 20;

const PER: u64 = STEP / GRANULE;
const TILES: u32 = (HEAP / GRANULE) as u32;

/// A window that begins so many granules earlier than its step has this many times that added to its number
/// ([`Space::on_grid`]).
pub const EARLIER: u32 = 1 << 20;

/// A change of what a window's tile shows. They are to reach the card in this order, before any list that is submitted
/// after them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mapping {
    /// Tile `tile` of window `window` shows tile `at` of heap `heap`.
    Shows { window: u32, tile: u32, heap: u32, at: u32 },
    /// It shows nothing.
    Nothing { window: u32, tile: u32 },
}

/// What makes the memory.
pub trait Card: Send + Sync {
    /// Makes window `window`, `2 * STEP` bytes long with nothing behind them: the card's address of its first byte.
    fn window(&self, window: u32) -> Result<u64, String>;
    /// Makes heap `heap` of [`HEAP`] bytes, the card's `alone` or not: where the processor writes it in place, 0 where it
    /// cannot.
    fn heap(&self, heap: u32, alone: bool) -> Result<usize, String>;
    fn map(&self, mappings: &[Mapping]);
    /// Heap `heap` can go once the card has the mappings given so far.
    fn gone(&self, heap: u32);
    /// Copies `len` bytes of title memory to memory [`Self::heap`] gave. (Nothing where they cannot be read.)
    ///
    /// # Safety
    /// `to` has room for them.
    unsafe fn copy(&self, from: u64, to: *mut u8, len: usize);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Home {
    /// Memory of the card's, which the processor writes in place where it can.
    Card,
    /// Memory of the card's alone. (The same home as [`Home::Card`]: a granule may be held as either.)
    Alone,
    Title,
}

/// Why nothing was done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Past the span, of no length, or longer than a step.
    Outside,
    /// Some of it is held, and has the other home.
    OtherHome,
    /// The title's bytes there are not opened for the card.
    NotOpened,
    /// The host made no memory.
    NoMemory(String),
}

struct Part {
    /// The card's address of the window.
    card: u64,
    /// The processor's address of each granule's memory; [`UNSEEN`] where it has none; 0 with no memory.
    memory: Box<[AtomicU64]>,
    /// The opened block a granule belongs to, and one. 0: none.
    block: Box<[AtomicU32]>,
    marks: Box<[OnceLock<Box<Marks>>]>,
}

/// In [`Part::memory`]: there is memory the processor does not see. (No address: those are on 64 KiB.)
const UNSEEN: u64 = 1;

/// Title memory opened for the card.
#[derive(Clone, Copy)]
struct Block {
    from: u64,
    to: u64,
    card: u64,
}

/// Heap and tile.
type Tile = (u32, u32);

struct Granule {
    holds: u32,
    home: Home,
    tile: Option<Tile>,
    /// The frame it was let go in, while nobody holds it.
    left: u64,
}

struct Heap {
    cpu: usize,
    alone: bool,
    used: u32,
    /// What places in the windows still show each tile.
    shown: Vec<Vec<(u32, u32)>>,
}

#[derive(Default)]
struct Books {
    granules: HashMap<u64, Granule>,
    heaps: BTreeMap<u32, Heap>,
    next_heap: u32,
    /// The lowest first, so that the last heaps run empty.
    free: BTreeSet<Tile>,
    /// Those of heaps the processor does not see.
    free_alone: BTreeSet<Tile>,
    /// What each place shows.
    shows: HashMap<(u32, u32), Tile>,
    leaving: VecDeque<(u64, u64)>,
    /// Windows made that begin earlier.
    earlier: BTreeSet<u32>,
    counts: Counts,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Bytes with memory of the card's behind them, and bytes of its heaps.
    pub held: u64,
    pub heaps: u64,
    /// Tiles mapped since the start.
    pub mapped: u64,
    /// Bytes of heaps the processor does not see, and how often something of one kind came into memory of the other.
    pub alone: u64,
    pub mixed: u64,
}

pub struct Space<C> {
    card: C,
    parts: Box<[OnceLock<Box<Part>>]>,
    blocks: Box<[OnceLock<Block>]>,
    blocks_used: Mutex<usize>,
    books: Mutex<Books>,
    /// The frame that is being recorded.
    frame: AtomicU64,
    moved: AtomicU64,
    changed: Changed,
    /// What is to be zero before what changed is copied, where the processor cannot write it.
    cleared: Mutex<Vec<(u64, u64)>>,
}

/// The most blocks of title memory that can be opened.
const BLOCKS: usize = 4096;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn inside(address: u64, len: u64) -> bool {
    len != 0 && len <= STEP && address.checked_add(len).is_some_and(|end| end <= SPAN)
}

fn granules(address: u64, len: u64) -> std::ops::RangeInclusive<u64> {
    address / GRANULE..=(address + len - 1) / GRANULE
}

impl<C: Card> Space<C> {
    pub fn new(card: C) -> Self {
        Space {
            card,
            parts: (0..SPAN / STEP).map(|_| OnceLock::new()).collect(),
            blocks: (0..BLOCKS).map(|_| OnceLock::new()).collect(),
            blocks_used: Mutex::new(0),
            books: Mutex::default(),
            frame: AtomicU64::new(0),
            moved: AtomicU64::new(0),
            changed: Changed::default(),
            cleared: Mutex::default(),
        }
    }

    pub fn host(&self) -> &C {
        &self.card
    }

    fn part(&self, step: u64) -> Option<&Part> {
        self.parts.get(step as usize)?.get().map(|p| &**p)
    }

    /// Made if it is not there. Only under the books' lock.
    fn part_made(&self, step: u64) -> Result<&Part, Refused> {
        let cell = &self.parts[step as usize];
        if cell.get().is_none() {
            let card = self.card.window(step as u32).map_err(Refused::NoMemory)?;
            let _ = cell.set(Box::new(Part {
                card,
                memory: (0..PER).map(|_| AtomicU64::new(0)).collect(),
                block: (0..PER).map(|_| AtomicU32::new(0)).collect(),
                marks: (0..PER).map(|_| OnceLock::new()).collect(),
            }));
        }
        Ok(cell.get().expect("made above"))
    }

    fn block_at(&self, part: &Part, granule: u64) -> Option<&Block> {
        match part.block[(granule % PER) as usize].load(Acquire) {
            0 => None,
            n => self.blocks[n as usize - 1].get(),
        }
    }

    /// The card's address of a title address with memory behind it.
    #[inline]
    pub fn card(&self, address: u64) -> Option<u64> {
        let part = self.part(address / STEP)?;
        let g = address / GRANULE;
        if part.memory[(g % PER) as usize].load(Acquire) != 0 {
            return Some(part.card + address % STEP);
        }
        self.block_at(part, g).map(|b| b.card + (address - b.from))
    }

    /// A number that changes when memory went from behind an address, or an address of the card's stands for it no longer.
    /// Whoever keeps what [`Self::card`] said reads this first and asks again when it is another.
    #[inline]
    pub fn moved(&self) -> u64 {
        self.moved.load(Acquire)
    }

    /// The title's own memory `from..to` is open for the card at its address `card`. Both ends lie on granules.
    pub fn opened(&self, from: u64, to: u64, card: u64) -> Result<(), Refused> {
        if from >= to || to > SPAN || !from.is_multiple_of(GRANULE) || !to.is_multiple_of(GRANULE) {
            return Err(Refused::Outside);
        }
        let _books = lock(&self.books);
        let mut used = lock(&self.blocks_used);
        let cell = self.blocks.get(*used).ok_or_else(|| Refused::NoMemory("too many blocks opened".into()))?;
        for step in from / STEP..=(to - 1) / STEP {
            self.part_made(step)?;
        }
        let _ = cell.set(Block { from, to, card });
        *used += 1;
        for g in from / GRANULE..to / GRANULE {
            self.part_made(g / PER)?.block[(g % PER) as usize].store(*used as u32, Release);
        }
        self.moved.fetch_add(1, Release);
        Ok(())
    }

    /// Something lies in these bytes from now on, until [`Self::let_go`]. All of it or nothing. The caller writes what the
    /// card is to find in them ([`Self::write`]): new memory has any bytes at first. What lies around them in the same
    /// granules is the title's when this returns: programs read past the end of small things, and find there what they
    /// would on the console.
    pub fn hold(&self, address: u64, len: u64, home: Home) -> Result<(), Refused> {
        if !inside(address, len) {
            return Err(Refused::Outside);
        }
        let alone = home == Home::Alone;
        let home = if alone { Home::Card } else { home };
        let mut b = lock(&self.books);
        for g in granules(address, len) {
            if b.granules.get(&g).is_some_and(|it| it.holds != 0 && it.home != home) {
                return Err(Refused::OtherHome);
            }
        }
        match home {
            Home::Title => {
                // One block, so that the bytes are in a row for the card too.
                let block = self.part(address / STEP).and_then(|p| self.block_at(p, address / GRANULE));
                if block.is_none_or(|k| address + len > k.to) {
                    return Err(Refused::NotOpened);
                }
                // A granule on its way out may still be read at its old place by lists that run.
                if granules(address, len).any(|g| b.granules.get(&g).is_some_and(|it| it.tile.is_some())) {
                    return Err(Refused::OtherHome);
                }
            }
            Home::Card | Home::Alone => {
                for step in address / STEP..=(address + len - 1) / STEP {
                    self.part_made(step)?;
                }
                let new = granules(address, len).filter(|g| b.granules.get(g).is_none_or(|it| it.tile.is_none())).count();
                while b.free_of(alone).len() < new {
                    self.heap_made(&mut b, alone)?;
                }
            }
        }
        let mut mappings = Vec::new();
        let mut around = Vec::new();
        let (first, end) = (address / STEP, address + len);
        for g in granules(address, len) {
            let mut it = b.granules.remove(&g).unwrap_or(Granule { holds: 0, home, tile: None, left: 0 });
            it.home = home;
            it.holds += 1;
            if home == Home::Card {
                let place = ((g / PER) as u32, (g % PER) as u32);
                let tile = match it.tile {
                    Some(tile) => {
                        b.counts.mixed += u64::from(b.heaps.get(&tile.0).is_some_and(|h| h.alone != alone));
                        tile
                    }
                    None => {
                        let tile = b.free_of(alone).pop_first().expect("made above");
                        let heap = b.heaps.get_mut(&tile.0).expect("a free tile's heap is there");
                        heap.used += 1;
                        let cpu = match heap.cpu {
                            0 => UNSEEN,
                            at => at as u64 + u64::from(tile.1) * GRANULE,
                        };
                        b.show(place, tile, &mut mappings);
                        b.counts.held += GRANULE;
                        it.tile = Some(tile);
                        self.part_made(g / PER)?.memory[(g % PER) as usize].store(cpu, Release);
                        // (Where the title's own memory was opened, the card's address is another one now.)
                        self.moved.fetch_add(1, Release);
                        let (from, to) = (g * GRANULE, (g + 1) * GRANULE);
                        around.extend([(from, address.max(from)), (end.min(to), to)].into_iter().filter(|(a, b)| a < b));
                        tile
                    }
                };
                // Past the seam, the window it began in shows it as well.
                if g / PER != first {
                    b.show((first as u32, (g - first * PER) as u32), tile, &mut mappings);
                }
            }
            b.granules.insert(g, it);
        }
        b.counts.mapped += mappings.len() as u64;
        // (Under the lock: a tile's mappings are in the order they were decided in.)
        if !mappings.is_empty() {
            self.card.map(&mappings);
        }
        // (Under the lock too: whoever has something there next writes it after this.)
        for (from, to) in around {
            self.write(from, to - from);
        }
        Ok(())
    }

    /// Where bytes that are held lie a whole number of `element`s into a window: its number and the place in it. A typed view
    /// begins on an element of its buffer. A granule is 4 bytes more than a multiple of 12, so of the windows that begin
    /// none, one or two granules earlier one fits texels of three floats on any four bytes.
    pub fn on_grid(&self, address: u64, len: u64, element: u64) -> Option<(u32, u64)> {
        // (Room for the two granules at a window's end.)
        if !inside(address, len + 2 * GRANULE) || element == 0 {
            return None;
        }
        let step = address / STEP;
        let earlier = (0..3).find(|n| (address % STEP + n * GRANULE).is_multiple_of(element))?;
        let window = step as u32 + earlier as u32 * EARLIER;
        let mut b = lock(&self.books);
        let tiles: Vec<_> = granules(address, len).map(|g| b.granules.get(&g).and_then(|it| it.tile).map(|t| (g, t))).collect::<Option<_>>()?;
        if earlier != 0 {
            if !b.earlier.contains(&window) {
                self.card.window(window).ok()?;
                b.earlier.insert(window);
            }
            let mut mappings = Vec::new();
            for (g, tile) in tiles {
                b.show((window, (g - step * PER + earlier) as u32), tile, &mut mappings);
            }
            b.counts.mapped += mappings.len() as u64;
            if !mappings.is_empty() {
                self.card.map(&mappings);
            }
        }
        Some((window, address % STEP + earlier * GRANULE))
    }

    fn heap_made(&self, b: &mut Books, alone: bool) -> Result<(), Refused> {
        let n = b.next_heap;
        let cpu = self.card.heap(n, alone).map_err(Refused::NoMemory)?;
        b.next_heap += 1;
        b.heaps.insert(n, Heap { cpu, alone, used: 0, shown: vec![Vec::new(); TILES as usize] });
        b.free_of(alone).extend((0..TILES).map(|t| (n, t)));
        b.counts.heaps += HEAP;
        b.counts.alone += u64::from(alone) * HEAP;
        Ok(())
    }

    /// What lay there is gone. (The bytes of a [`Self::hold`], as they were given.)
    pub fn let_go(&self, address: u64, len: u64) {
        if !inside(address, len) {
            return;
        }
        let mut b = lock(&self.books);
        let frame = self.frame.load(Relaxed);
        for g in granules(address, len) {
            let Some(it) = b.granules.get_mut(&g).filter(|it| it.holds != 0) else {
                debug_assert!(false, "let go and not held: {g:#x}");
                continue;
            };
            it.holds -= 1;
            if it.holds == 0 {
                it.left = frame;
                b.leaving.push_back((frame, g));
            }
        }
    }

    /// The title ended a frame: the number of the one that begins.
    pub fn frame(&self) -> u64 {
        // (Under the lock, so that what is let go is in the order of its frames.)
        let _b = lock(&self.books);
        self.frame.fetch_add(1, Relaxed) + 1
    }

    /// The card is through with every list begun in frame `frame` or before it, and none of those is still being
    /// recorded: what was let go up to then can be others'.
    pub fn through(&self, frame: u64) {
        let mut b = lock(&self.books);
        let mut unseen = Vec::new();
        while let Some(&(left, g)) = b.leaving.front().filter(|(left, _)| *left <= frame) {
            b.leaving.pop_front();
            // (Held again since, or let go again later: then another entry stands for it.)
            if b.granules.get(&g).is_none_or(|it| it.holds != 0 || it.left != left) {
                continue;
            }
            let it = b.granules.remove(&g).expect("looked at above");
            let Some(tile) = it.tile else { continue };
            if let Some(part) = self.part(g / PER) {
                if part.memory[(g % PER) as usize].swap(0, AcqRel) == UNSEEN {
                    unseen.push(g);
                }
            }
            self.moved.fetch_add(1, Release);
            let heap = b.heaps.get_mut(&tile.0).expect("a tile in use has its heap");
            heap.used -= 1;
            let alone = heap.alone;
            b.free_of(alone).insert(tile);
            b.counts.held -= GRANULE;
        }
        // What is still owed there would else be copied over what the next one's programs write.
        if !unseen.is_empty() {
            unseen.sort_unstable();
            self.changed.forget(&unseen, |g| self.marks_made(g));
        }
        self.heaps_go(&mut b);
    }

    /// Heaps with nothing in them go, but for [`SPARE`] bytes of them.
    fn heaps_go(&self, b: &mut Books) {
        let empty: Vec<u32> = b.heaps.iter().filter(|(_, h)| h.used == 0).map(|(n, _)| *n).collect();
        for &n in empty.iter().skip((SPARE / HEAP) as usize) {
            let heap = b.heaps.remove(&n).expect("listed above");
            let mut mappings = Vec::new();
            for &place in heap.shown.iter().flatten() {
                b.shows.remove(&place);
                mappings.push(Mapping::Nothing { window: place.0, tile: place.1 });
            }
            for t in 0..TILES {
                b.free_of(heap.alone).remove(&(n, t));
            }
            b.counts.heaps -= HEAP;
            b.counts.alone -= u64::from(heap.alone) * HEAP;
            if !mappings.is_empty() {
                self.card.map(&mappings);
            }
            self.card.gone(n);
        }
    }

    /// The title is done with these bytes of its memory: the card is to have them. Written in place where that can be,
    /// else marked for [`Self::changed`]. What has no memory of the card's behind it is left out: it has no copy. Somebody
    /// holds the bytes until this returns.
    pub fn write(&self, address: u64, len: u64) {
        if len == 0 || address.checked_add(len).is_none_or(|end| end > SPAN) {
            return;
        }
        let (mut at, end) = (address, address + len);
        while at < end {
            let g = at / GRANULE;
            let to = ((g + 1) * GRANULE).min(end);
            if let Some(part) = self.part(g / PER) {
                match part.memory[(g % PER) as usize].load(Acquire) {
                    0 => {}
                    UNSEEN => self.changed.told(at, to, |g| self.marks(g)),
                    // SAFETY: the granule's memory, mapped as long as it is held.
                    cpu => unsafe { self.card.copy(at, (cpu + at % GRANULE) as *mut u8, (to - at) as usize) },
                }
            }
            at = to;
        }
    }

    /// The bytes are zero for the lists sent from now on, but for what is written after this. Of something new that somebody
    /// holds: what programs write there, and no list reads yet.
    pub fn clear(&self, address: u64, len: u64) {
        if !inside(address, len) {
            return;
        }
        let end = address + len;
        // (What was owed there is what lay around another thing.)
        self.changed.untold(address, end, |g| self.marks_made(g));
        for g in granules(address, len) {
            let (from, to) = (address.max(g * GRANULE), end.min((g + 1) * GRANULE));
            let memory = self.part(g / PER).map_or(0, |p| p.memory[(g % PER) as usize].load(Acquire));
            match memory {
                0 => {}
                UNSEEN => {
                    let mut cleared = lock(&self.cleared);
                    match cleared.last_mut().filter(|last| last.1 == from && from % STEP != 0) {
                        Some(last) => last.1 = to,
                        None => cleared.push((from, to)),
                    }
                }
                // SAFETY: the granule's memory, mapped as long as it is held.
                cpu => unsafe { std::ptr::write_bytes((cpu + from % GRANULE) as *mut u8, 0, (to - from) as usize) },
            }
        }
    }

    /// What a submission has to make zero ahead of what [`Self::changed`] says: from, to, each in one window. Asked for first.
    pub fn cleared(&self) -> Vec<(u64, u64)> {
        std::mem::take(&mut *lock(&self.cleared))
    }

    /// A submission could not: it is owed still.
    pub fn clear_again(&self, ranges: &[(u64, u64)]) {
        lock(&self.cleared).splice(0..0, ranges.iter().copied());
    }

    fn marks_made(&self, g: u64) -> Option<&Marks> {
        self.part(g / PER)?.marks[(g % PER) as usize].get().map(|m| &**m)
    }

    /// Of a granule whose window is there.
    fn marks(&self, granule: u64) -> &Marks {
        let part = self.part(granule / PER).expect("only granules with memory are marked");
        part.marks[(granule % PER) as usize].get_or_init(Box::default)
    }

    /// What a submission has to copy from title memory first: from, to, each in one window. Nothing where the processor
    /// writes in place.
    pub fn changed(&self) -> Vec<(u64, u64)> {
        let mut out = Vec::new();
        for (from, to) in self.changed.take(|g| self.marks(g)) {
            let mut at = from;
            while at < to {
                let step = at / STEP;
                let end = ((step + 1) * STEP).min(to);
                // (What was let go since has no memory, and nobody who reads it.)
                let mut g = at / GRANULE;
                while g * GRANULE < end {
                    let first = g;
                    while g * GRANULE < end && self.unseen(g) {
                        g += 1;
                    }
                    if g > first {
                        out.push((at.max(first * GRANULE), end.min(g * GRANULE)));
                    } else {
                        g += 1;
                    }
                }
                at = end;
            }
        }
        out
    }

    /// Whether all of `address..address + len` has memory the processor does not see.
    pub fn all_unseen(&self, address: u64, len: u64) -> bool {
        len != 0 && inside(address, len) && granules(address, len).all(|g| self.unseen(g))
    }

    fn unseen(&self, g: u64) -> bool {
        self.part(g / PER).is_some_and(|p| p.memory[(g % PER) as usize].load(Acquire) == UNSEEN)
    }

    pub fn counts(&self) -> Counts {
        lock(&self.books).counts
    }
}

impl Books {
    fn free_of(&mut self, alone: bool) -> &mut BTreeSet<Tile> {
        if alone { &mut self.free_alone } else { &mut self.free }
    }

    fn show(&mut self, place: (u32, u32), tile: Tile, mappings: &mut Vec<Mapping>) {
        if let Some(old) = self.shows.insert(place, tile) {
            if old == tile {
                return;
            }
            if let Some(heap) = self.heaps.get_mut(&old.0) {
                heap.shown[old.1 as usize].retain(|p| *p != place);
            }
        }
        self.heaps.get_mut(&tile.0).expect("its heap is there").shown[tile.1 as usize].push(place);
        mappings.push(Mapping::Shows { window: place.0, tile: place.1, heap: tile.0, at: tile.1 });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A card of plain memory: what its windows show is looked up as the card would.
    #[derive(Default)]
    struct Fake {
        in_place: bool,
        /// Where reading ends: addresses made up here are no memory.
        title: Mutex<(u64, u64)>,
        heaps: Mutex<HashMap<u32, Box<[u64]>>>,
        tiles: Mutex<HashMap<(u32, u32), Tile>>,
        gone: Mutex<Vec<u32>>,
        full: Mutex<bool>,
    }

    const FIRST: u64 = 1 << 50;

    impl Card for Fake {
        fn window(&self, window: u32) -> Result<u64, String> {
            Ok(FIRST + u64::from(window) * 2 * STEP)
        }
        fn heap(&self, heap: u32, alone: bool) -> Result<usize, String> {
            if *lock(&self.full) {
                return Err("full".into());
            }
            // (Aligned as D3D12 aligns, so that no address is taken for a mark.)
            let bytes = vec![0u64; (HEAP / 8) as usize].into_boxed_slice();
            let at = bytes.as_ptr() as usize;
            lock(&self.heaps).insert(heap, bytes);
            Ok(if self.in_place && !alone { at } else { 0 })
        }
        fn map(&self, mappings: &[Mapping]) {
            let mut tiles = lock(&self.tiles);
            for m in mappings {
                match *m {
                    Mapping::Shows { window, tile, heap, at } => tiles.insert((window, tile), (heap, at)),
                    Mapping::Nothing { window, tile } => tiles.remove(&(window, tile)),
                };
            }
        }
        unsafe fn copy(&self, from: u64, to: *mut u8, len: usize) {
            let (a, b) = *lock(&self.title);
            if a <= from && from + len as u64 <= b {
                // SAFETY: the test's memory, and the caller's.
                unsafe { std::ptr::copy_nonoverlapping(from as *const u8, to, len) };
            }
        }
        fn gone(&self, heap: u32) {
            assert!(!lock(&self.tiles).values().any(|t| t.0 == heap), "a heap went that a window still shows");
            lock(&self.heaps).remove(&heap);
            lock(&self.gone).push(heap);
        }
    }

    impl Fake {
        fn tile(&self, card: u64) -> Option<Tile> {
            let at = card - FIRST;
            lock(&self.tiles).get(&((at / (2 * STEP)) as u32, (at % (2 * STEP) / GRANULE) as u32)).copied()
        }
        fn byte(&self, card: u64) -> u8 {
            let (heap, tile) = self.tile(card).expect("mapped");
            let at = u64::from(tile) * GRANULE + card % GRANULE;
            lock(&self.heaps)[&heap][(at / 8) as usize].to_le_bytes()[(at % 8) as usize]
        }
    }

    fn space(in_place: bool) -> Space<Fake> {
        Space::new(Fake { in_place, ..Fake::default() })
    }

    const A: u64 = 0x1_2345_0000;

    #[test]
    fn an_address_is_the_windows_beginning_and_what_lies_past_the_step() {
        let s = space(true);
        assert_eq!(s.card(A), None);
        s.hold(A + 100, 200_000, Home::Card).unwrap();
        assert_eq!(s.card(A + 5), Some(FIRST + (A / STEP) * 2 * STEP + A % STEP + 5));
        assert_eq!(s.card(A - 1), None);
        assert_eq!(s.counts().held, 4 * GRANULE);
    }

    #[test]
    fn what_lies_over_a_seam_is_in_a_row_for_the_card() {
        let s = space(true);
        let from = 3 * STEP - GRANULE;
        // The part past the seam was there first, on its own.
        s.hold(3 * STEP, GRANULE, Home::Card).unwrap();
        s.hold(from, 3 * GRANULE, Home::Card).unwrap();
        let card = s.card(from).unwrap();
        for i in 1..3 {
            let own = s.card(from + i * GRANULE).unwrap();
            assert_ne!(own, card + i * GRANULE);
            assert_eq!(s.host().tile(card + i * GRANULE), s.host().tile(own));
        }
    }

    #[test]
    fn memory_is_anothers_only_once_the_card_is_through_with_the_frame() {
        let s = space(true);
        s.hold(A, GRANULE, Home::Card).unwrap();
        s.frame();
        let (before, tile) = (s.moved(), s.host().tile(s.card(A).unwrap()));
        s.let_go(A, GRANULE);
        s.through(0);
        assert!(s.card(A).is_some());
        // Somebody else gets other memory until then.
        s.hold(A + STEP, GRANULE, Home::Card).unwrap();
        assert_ne!(s.host().tile(s.card(A + STEP).unwrap()), tile);
        s.through(1);
        assert_eq!(s.card(A), None);
        assert_ne!(s.moved(), before);
        s.hold(A + 2 * STEP, GRANULE, Home::Card).unwrap();
        assert_eq!(s.host().tile(s.card(A + 2 * STEP).unwrap()), tile);
    }

    #[test]
    fn what_is_held_again_stays_and_waits_for_its_last_frame() {
        let s = space(true);
        s.hold(A, GRANULE, Home::Card).unwrap();
        s.let_go(A, GRANULE);
        s.hold(A, GRANULE, Home::Card).unwrap();
        s.through(0);
        assert!(s.card(A).is_some());
        s.frame();
        s.let_go(A, GRANULE);
        s.through(0);
        assert!(s.card(A).is_some());
        s.through(1);
        assert_eq!(s.card(A), None);
    }

    #[test]
    fn a_granule_two_lie_in_stays_until_both_are_gone() {
        let s = space(true);
        s.hold(A, 100, Home::Card).unwrap();
        s.hold(A + 100, 100, Home::Card).unwrap();
        s.let_go(A, 100);
        s.through(0);
        assert!(s.card(A).is_some());
        s.let_go(A + 100, 100);
        s.through(0);
        assert_eq!(s.card(A), None);
    }

    #[test]
    fn a_granule_has_one_home() {
        let s = space(true);
        assert_eq!(s.hold(A, 8, Home::Title), Err(Refused::NotOpened));
        s.opened(A, A + 4 * GRANULE, 1 << 60).unwrap();
        s.hold(A + GRANULE, 8, Home::Title).unwrap();
        assert_eq!(s.card(A + GRANULE + 3), Some((1 << 60) + GRANULE + 3));
        assert_eq!(s.hold(A, 2 * GRANULE, Home::Card), Err(Refused::OtherHome));
        // Nothing of what was refused was done.
        assert_eq!(s.counts().held, 0);
        s.hold(A, GRANULE, Home::Card).unwrap();
        assert_eq!(s.hold(A, 8, Home::Title), Err(Refused::OtherHome));
        // While lists may read the card's memory there, the title's is not named in its place.
        s.let_go(A, GRANULE);
        assert_eq!(s.hold(A, 8, Home::Title), Err(Refused::OtherHome));
        s.through(0);
        assert_eq!(s.card(A), Some(1 << 60));
        s.hold(A, 8, Home::Title).unwrap();
    }

    #[test]
    fn with_no_memory_to_be_had_nothing_is_held() {
        let s = space(true);
        *lock(&s.host().full) = true;
        assert!(matches!(s.hold(A, GRANULE, Home::Card), Err(Refused::NoMemory(_))));
        assert_eq!((s.card(A), s.counts()), (None, Counts::default()));
        *lock(&s.host().full) = false;
        s.hold(A, GRANULE, Home::Card).unwrap();
        for (at, len) in [(SPAN, 1), (0, 0), (A, STEP + 1), (u64::MAX, 2)] {
            assert_eq!(s.hold(at, len, Home::Card), Err(Refused::Outside));
        }
    }

    #[test]
    fn empty_heaps_go_when_no_window_shows_them() {
        let s = space(true);
        let len = SPARE + 3 * HEAP;
        s.hold(A, len, Home::Card).unwrap();
        s.let_go(A, len);
        s.through(0);
        assert_eq!(lock(&s.host().gone).len(), 3);
        assert_eq!(s.counts().heaps, SPARE);
        s.hold(A, len, Home::Card).unwrap();
        assert_eq!(s.counts().held, len.next_multiple_of(GRANULE));
    }

    /// Title memory, on a granule.
    fn title(bytes: usize) -> (Vec<u8>, u64) {
        let v: Vec<u8> = (0..bytes + GRANULE as usize).map(|i| (i * 7 + i / 251) as u8).collect();
        let at = (v.as_ptr() as u64).next_multiple_of(GRANULE);
        (v, at)
    }

    #[test]
    fn what_the_title_wrote_is_there_at_once_where_it_can_be_written_in_place() {
        let s = space(true);
        let (_v, at) = title(3 * GRANULE as usize);
        *lock(&s.host().title) = (at, at + 3 * GRANULE);
        s.hold(at + 10, GRANULE, Home::Card).unwrap();
        // (What lies around it came with the hold; the last granule has no memory of the card's.)
        s.write(at + 10, GRANULE);
        for i in [0, 10, GRANULE - 1, GRANULE, 2 * GRANULE - 1] {
            // SAFETY: as above.
            assert_eq!(s.host().byte(s.card(at + i).unwrap()), unsafe { *((at + i) as *const u8) });
        }
        assert!(s.changed().is_empty());
    }

    #[test]
    fn where_it_cannot_a_submission_copies_each_byte_once() {
        let s = space(false);
        let (_v, at) = title(3 * GRANULE as usize);
        s.hold(at, 3 * GRANULE, Home::Card).unwrap();
        for _ in 0..3 {
            s.write(at + 10, GRANULE);
            s.write(at + 2 * GRANULE, 5);
        }
        assert_eq!(s.changed(), [(at + 10, at + 10 + GRANULE), (at + 2 * GRANULE, at + 2 * GRANULE + 5)]);
        assert!(s.changed().is_empty());
    }

    #[test]
    fn nothing_is_copied_to_where_no_memory_is_left() {
        let s = space(false);
        s.hold(A, GRANULE, Home::Card).unwrap();
        s.hold(A + GRANULE, GRANULE, Home::Card).unwrap();
        s.write(A, 2 * GRANULE);
        s.let_go(A, GRANULE);
        s.through(0);
        assert_eq!(s.changed(), [(A + GRANULE, A + 2 * GRANULE)]);
    }

    #[test]
    fn what_was_owed_to_the_one_before_is_not_copied_over_the_next() {
        let s = space(false);
        s.hold(A, 2 * GRANULE, Home::Card).unwrap();
        // (Whole blocks, and ends that fill none.)
        s.write(A + 3, GRANULE + 90);
        s.let_go(A, 2 * GRANULE);
        s.through(0);
        s.hold(A, 2 * GRANULE, Home::Card).unwrap();
        assert!(s.changed().is_empty());
        // The next one's own go as ever.
        s.write(A + 3, 40);
        assert_eq!(s.changed(), [(A + 3, A + 43)]);
    }

    #[test]
    fn what_lies_around_a_thing_in_new_memory_is_copied_once() {
        let s = space(false);
        s.hold(A + 100, 50, Home::Card).unwrap();
        assert_eq!(s.changed(), [(A, A + 100), (A + 150, A + GRANULE)]);
        s.hold(A + 200, 50, Home::Card).unwrap();
        assert!(s.changed().is_empty());
    }

    #[test]
    fn what_programs_write_has_memory_the_processor_does_not_see() {
        let s = space(true);
        let (_v, at) = title(3 * GRANULE as usize);
        *lock(&s.host().title) = (at, at + 3 * GRANULE);
        // One of each kind, and they meet in the granule between them: it is the first one's.
        s.hold(at, GRANULE + 100, Home::Alone).unwrap();
        s.changed();
        s.hold(at + GRANULE + 100, GRANULE, Home::Card).unwrap();
        assert_eq!((s.counts().alone, s.counts().heaps, s.counts().mixed), (HEAP, 2 * HEAP, 1));
        s.write(at + GRANULE + 100, GRANULE);
        assert_eq!(s.changed(), [(at + GRANULE + 100, at + 2 * GRANULE)]);
        // SAFETY: our own bytes.
        assert_eq!(s.host().byte(s.card(at + 2 * GRANULE + 9).unwrap()), unsafe { *((at + 2 * GRANULE + 9) as *const u8) });
        // Each kind's tiles go back to their own.
        s.let_go(at, GRANULE + 100);
        s.let_go(at + GRANULE + 100, GRANULE);
        s.through(0);
        s.hold(A, GRANULE, Home::Alone).unwrap();
        s.write(A, 16);
        assert_eq!(s.changed(), [(A, A + 16)]);
        assert_eq!(s.counts().heaps, 2 * HEAP);
    }

    #[test]
    fn what_programs_write_begins_as_zeros() {
        let s = space(true);
        let (_v, at) = title(2 * GRANULE as usize);
        *lock(&s.host().title) = (at, at + 2 * GRANULE);
        s.hold(at + 64, 128, Home::Card).unwrap();
        s.write(at + 64, 128);
        s.clear(at + 64, 128);
        assert!((64..192).all(|i| s.host().byte(s.card(at + i).unwrap()) == 0));
        // SAFETY: our own bytes.
        assert_eq!(s.host().byte(s.card(at + 192).unwrap()), unsafe { *((at + 192) as *const u8) });

        let s = space(false);
        s.hold(A, 100, Home::Card).unwrap();
        s.changed();
        // Marked as what lies around another thing, and then somebody's own.
        s.write(A, 300);
        s.hold(A + 100, GRANULE, Home::Card).unwrap();
        s.clear(A + 112, GRANULE - 12);
        assert_eq!(s.cleared(), [(A + 112, A + GRANULE + 100)]);
        assert_eq!(s.changed(), [(A, A + 112), (A + GRANULE + 100, A + 2 * GRANULE)]);
    }

    #[test]
    fn three_floats_begin_on_an_element_of_some_window() {
        let s = space(true);
        for at in (0..12).step_by(4).map(|i| A + i) {
            s.hold(at, 2 * GRANULE, Home::Card).unwrap();
            let (window, place) = s.on_grid(at, 2 * GRANULE, 12).unwrap();
            assert_eq!((place % 12, window % EARLIER), (0, (A / STEP) as u32));
            for i in 0..2 {
                let seen = s.host().tile(FIRST + u64::from(window) * 2 * STEP + place + i * GRANULE);
                assert_eq!(seen, s.host().tile(s.card(at + i * GRANULE).unwrap()));
            }
        }
        assert_eq!(s.on_grid(A + 1, 8, 12), None);
        assert_eq!(s.on_grid(A + 9 * GRANULE + 4, 8, 12), None);
    }
}
