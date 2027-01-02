//! Streamed chunks the card reads from its own memory (`LGX_STREAM_ON_CARD=1`).
//!
//! The title streams a chunk into RAM and then places it. From then on the card reads it every frame, over PCIe, which
//! costs a vertex-heavy pass many times what card memory does. A placed chunk of a kind that is final at that point is
//! therefore copied to the card, and the card's page table shows the copy at the chunk's own address. RAM keeps the
//! bytes and stays what the CPU reads and writes.
//!
//! - **Placed** ([`Moved::place`]): nothing reads the chunk yet, so its pages can change hands. Everything that does not
//!   qualify stays in RAM, where it is right, and is counted by the reason and by the title function that placed it.
//! - **Small** ones share pages with others of their kind, and nothing but such chunks. With `LGX_STREAM_ALL=1` a page of
//!   them goes to the card when the first is placed in it (none before is read any more), and stays while one lives.
//!   The title cuts the smallest itself out of slabs it has from the pager, and does not tell when one is free: what
//!   the pager is given back ends every chunk in it.
//!   The switch also takes the kinds that are not known to be final, but for textures, which are read once, when they
//!   are unpacked, and ray-tracing structures, which the title writes again and tells nobody.
//! - **Ray-tracing structures** are written again untold, so no page with a part of one is in card memory: one that is
//!   shows RAM again when the structure is placed in it, and stays there until it is empty. With `LGX_TREES_ON_CARD=1`
//!   they go to the card like other chunks: what writes them again is the card, which unpacks them where they lie, and
//!   the unpacked bytes come back to RAM (`crate::rec::home`). One that found no room stays in RAM for good: it may be
//!   unpacked while a later copy is under way.
//! - **Refused for room**: with `LGX_CHUNK_RETRY=1` a chunk of a kind known to be final, or a whole page of small ones,
//!   gets to the card later, when there is room. It is in use by then, so it is read from RAM until its copy is made, and shown only after that.
//! - **Written** ([`Moved::written`]): a CPU write told of inside a moved chunk goes to the card before the next submission.
//! - **Released** ([`Moved::released`]): copies nobody needs any more are cancelled.
//! - **Given back** ([`Moved::given_back`]): the card is past the chunk; its pages show RAM again before the pager hands
//!   them out. With `LGX_KEEP_PAGES=1` they show the card a while longer: most pages get another chunk soon, which then takes
//!   a copy and no change of pages (each is a wait for the card).
//!
//! `LGX_MEM_DRIFT=1` compares the card's copy with RAM when a chunk is given back. A difference is a writer nobody told
//! us of, or a write of the card's own.
//!
//! Locks: the pager's arena, then the gate of the small pages, then the book here. No call into the card's memory is made with the book locked.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use ash::vk;
use lgx_vk::card_store::{self, Refused, Ring, SLAB, Source, State, Step};
use lgx_vk::mem::{CardPages, PAGE};

use crate::counters::{Counter, add, bump};

pub const STREAM_ON_CARD: &str = "LGX_STREAM_ON_CARD";
/// Small chunks and the kinds not known to be final too.
pub const STREAM_ALL: &str = "LGX_STREAM_ALL";
pub const DRIFT: &str = "LGX_MEM_DRIFT";
pub const KEEP_PAGES: &str = "LGX_KEEP_PAGES";
/// How many times 64 MiB of wholly free slabs are kept before one is given back to the driver (at least [`SPARES`]; 8
/// without it).
const SLABS_KEPT: &str = "LGX_SLABS_KEPT";
/// Card memory by the page of 64 KiB in place of whole 2 MiB.
pub const CHUNK_PAGES: &str = "LGX_CHUNK_PAGES";
/// Chunks refused for want of room are tried again.
pub const CHUNK_RETRY: &str = "LGX_CHUNK_RETRY";
/// Ray-tracing structures go to card memory too.
pub const TREES_ON_CARD: &str = "LGX_TREES_ON_CARD";
/// Their kind, with the switch.
const TREES: &str = "ray trees";

/// Slabs kept wholly free, made by a thread of ours: what a burst of placements finds.
const SPARES: usize = (256 << 20) / SLAB as usize;
fn slabs_kept() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| std::env::var(SLABS_KEPT).ok().and_then(|v| v.parse().ok()).map_or(2 * SPARES, |n: usize| n.saturating_mul((64 << 20) / SLAB as usize).max(SPARES)))
}

/// With `LGX_GIVE_BACK`: what stays free in the slabs of a card that is nearly full, for the next chunks placed.
const FLOOR: u64 = 64 << 20;
/// The budget left, past what the images leave alone, under which a card is nearly full, and from which on slabs are
/// made ahead as without the switch. (Apart by more than what is made then, or the two would take turns.)
const NARROW: u64 = 256 << 20;
const WIDE: u64 = 512 << 20;
const _: () = assert!(WIDE - NARROW >= SPARES as u64 * SLAB);
/// What slabs leave of the budget while the card is nearly full: less than textures do, which may go, while a chunk in
/// RAM is read over the bus by every draw.
const LAST: u64 = 64 << 20;

/// How the card stands, with `LGX_GIVE_BACK`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stands {
    /// As without the switch.
    Wide,
    /// No slab is made beyond [`FLOOR`], none is given up.
    Between,
    /// Slabs are emptied and given back down to [`FLOOR`].
    Narrow,
}

fn stands(used: u64, budget: u64, headroom: u64) -> Stands {
    match budget.saturating_sub(used.saturating_add(headroom)) {
        left if left >= WIDE => Stands::Wide,
        left if left >= NARROW => Stands::Between,
        _ => Stands::Narrow,
    }
}

/// How often the budget is looked at, and how long it must be overrun before anything is given up.
const TICK: Duration = Duration::from_millis(200);
/// Pages no chunk came to in this time, up to twice as long, show RAM again ([`KEEP_PAGES`]).
const KEPT: Duration = Duration::from_secs(2);
/// The title takes chunks of this size and less out of slabs of its own (`xmem_resource_map_release_q`).
const SLAB_CHUNK: u64 = 0x800;
/// Tried again in one turn (each [`TICK`]) at most, but one chunk of any size.
const RETRY_BYTES: u64 = 8 << 20;
/// Left free by chunks no draw named lately: for new ones, which need no second change of pages, and for drawn ones.
const RETRY_SPARE: u64 = 32 << 20;
/// How long the marks of drawn chunks count as one time.
const MARKS: Duration = Duration::from_secs(1);
/// Differences logged one by one; then only at powers of two.
const SAID: u64 = 200;

/// The most the store takes of a card of `size` bytes.
fn most(size: u64) -> u64 {
    if let Some(n) = super::heap::slabs_most() {
        return n;
    }
    if let Some(p) = super::heap::plan(super::heap::card_gib()) {
        return p.slabs;
    }
    if size >= 15 << 30 { size / 4 } else { size / 8 }
}

/// The card's page table for title addresses, and the title's RAM as the card copies from it. `show_card` and `show_ram`
/// only queue: what is queued is made before the next submission runs.
pub trait View: Send + Sync {
    fn source(&self, at: u64) -> Option<(vk::Buffer, u64, u64)>;
    fn show_card(&self, pages: &[CardPages]) -> lgx_vk::Result<()>;
    fn show_ram(&self, ranges: &[(u64, u64)]) -> lgx_vk::Result<()>;
}

impl View for &'static lgx_vk::mem::TitleMemory {
    fn source(&self, at: u64) -> Option<(vk::Buffer, u64, u64)> {
        self.title_source(at)
    }
    fn show_card(&self, pages: &[CardPages]) -> lgx_vk::Result<()> {
        lgx_vk::mem::TitleMemory::show_card(self, pages)
    }
    fn show_ram(&self, ranges: &[(u64, u64)]) -> lgx_vk::Result<()> {
        lgx_vk::mem::TitleMemory::show_ram(self, ranges)
    }
}

/// Who placed a chunk: the return address in the title's image, and the kind if chunks placed there are known to be
/// final (`larp_game`, `StreamedChunks::final_places`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Placer {
    pub caller: usize,
    pub family: Option<&'static str>,
    /// Textures, which the card reads once, to unpack them.
    pub textures: bool,
    /// Ray-tracing structures. The title writes them again after it placed them and tells nobody, so that a copy
    /// would be old, and rays that follow an old tree can hang a card.
    pub trees: bool,
}

/// Why a placed chunk stayed in RAM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Left {
    /// One page or less: it shares pages with other chunks.
    Small,
    /// Not known to be final.
    Family,
    /// Not whole pages of the pager's.
    Foreign,
    /// The card has no view of its RAM to copy from.
    NoSource,
    /// No card memory made yet, or none to be had.
    Room,
    Pages,
    Stopped,
    Bind,
    /// Textures: read once.
    Textures,
    /// Ray-tracing structures: written again later.
    Trees,
}

const REASONS: [&str; 10] = ["small", "family", "foreign", "no source", "no room", "pages in use", "stopped", "bind refused", "textures", "ray trees"];

/// How far the comparison of a chunk about to be given back is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Check {
    NotYet,
    /// Bytes still to come back.
    Under(u64),
    Done,
}

struct Chunk {
    /// Its bytes, and those of its whole pages.
    len: u64,
    pages: u64,
    family: &'static str,
    /// Its pages in the title's RAM, in order.
    ram: Vec<Source>,
    released: bool,
    /// Its pages show the card's copy. Not yet: it was in use when it got card memory, and its copy is under way
    /// ([`Moved::retry`]).
    shown: bool,
    check: Check,
}

/// A placed chunk that stayed in RAM.
#[derive(Clone, Copy, Debug)]
struct InRam {
    len: u64,
    why: Left,
    by: Placer,
    /// Larger for one placed later.
    turn: u64,
}

/// When a draw last named an address, by the page of the arena: the time as counted by `now`, 0 for never. Read to rank
/// chunks only, so it may be wrong.
struct Drawn {
    marks: Box<[AtomicU8]>,
    now: AtomicU8,
}

impl Drawn {
    /// Whether one of `pages` was named in this time or the one before.
    fn lately(&self, pages: Range<usize>) -> bool {
        let now = self.now.load(Ordering::Relaxed);
        let before = if now > 1 { now - 1 } else { u8::MAX };
        self.marks.get(pages).is_some_and(|m| m.iter().map(|m| m.load(Ordering::Relaxed)).any(|m| m == now || m == before))
    }
}

/// A page of small chunks: how many of them were placed and not given back, and whether the card has it.
#[derive(Clone, Copy, Debug)]
struct Shared {
    chunks: u32,
    on_card: bool,
}

/// A small chunk placed in a [`Shared`] page.
#[derive(Clone, Copy, Debug)]
struct Small {
    len: u64,
    family: &'static str,
    released: bool,
    check: Check,
}

/// Chunks and their bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Tally(u64, u64);

impl Tally {
    fn add(&mut self, bytes: u64) {
        self.0 += 1;
        self.1 += bytes;
    }
}

struct Book {
    chunks: BTreeMap<u64, Chunk>,
    shared: BTreeMap<u64, Shared>,
    small: BTreeMap<u64, Small>,
    /// Placed chunks that stayed in RAM, and those whose copy is under way.
    in_ram: BTreeMap<u64, InRam>,
    turn: u64,
    store: State,
    live: Tally,
    moved: BTreeMap<&'static str, Tally>,
    left: [Tally; REASONS.len()],
    /// What stayed for its family or its size, by the place in the title that placed it.
    callers: BTreeMap<usize, Tally>,
    told_bytes: u64,
    /// Chunks compared, chunks with a difference by family, and differences seen.
    compared: u64,
    drift: BTreeMap<&'static str, u64>,
    drifts: u64,
    /// Ranges whose pages were kept, pages let go of, and chunks released that were never placed on kept pages, where the
    /// card would have read old bytes.
    kept: u64,
    let_go: u64,
    unplaced: u64,
    /// Chunks that got to the card after they were refused.
    retried: Tally,
    /// Chunks taken out of slabs that were to be emptied, and slabs given back.
    gathered: Tally,
    given: u64,
}

impl Book {
    fn stays(&mut self, at: u64, len: u64, by: Placer, why: Left) {
        self.turn += 1;
        self.left[why as usize].add(len);
        self.in_ram.insert(at, InRam { len, why, by, turn: self.turn });
    }

    /// Whether a ray-tracing structure lies in the page at `page`, where nothing else was placed since.
    fn tree_in(&self, page: u64) -> bool {
        self.in_ram.range(..page + PAGE).next_back().is_some_and(|(at, r)| at + r.len > page && r.why == Left::Trees)
    }

    /// Whether the chunk at `at` is one that stayed in RAM for want of room, may go to the card later, and has its pages
    /// for itself.
    fn waits_for_room(&self, at: u64, r: &InRam) -> bool {
        let end = at + r.len.next_multiple_of(PAGE);
        r.why == Left::Room
            && r.len >= PAGE
            && r.by.family.is_some_and(|f| f != TREES)
            && self.in_ram.range(at + 1..end).next().is_none()
            && self.shared.range(at..end).next().is_none()
            && self.chunks.range(..end).next_back().is_none_or(|(s, c)| s + c.pages <= at)
    }

    /// The same for the page of small chunks at `page`, which goes as a whole: when the first of those in it was placed.
    fn page_waits(&self, page: u64) -> Option<u64> {
        let free = self.shared.get(&page).is_some_and(|s| !s.on_card)
            && self.chunks.range(..page + PAGE).next_back().is_none_or(|(s, c)| s + c.pages <= page)
            && self.in_ram.range(..page).next_back().is_none_or(|(at, r)| at + r.len <= page);
        let all = || self.in_ram.range(page..page + PAGE);
        (free && all().all(|(at, r)| r.why == Left::Room && r.by.family != Some(TREES) && at + r.len <= page + PAGE)).then(|| all().map(|(_, r)| r.turn).min()).flatten()
    }

    /// What waits for room: when it was placed, its address and its whole pages.
    fn waiting(&self) -> impl Iterator<Item = (u64, u64, u64)> {
        let own = self.in_ram.iter().filter(|&(&at, r)| self.waits_for_room(at, r)).map(|(&at, r)| (r.turn, at, r.len.next_multiple_of(PAGE)));
        own.chain(self.shared.keys().filter_map(|&page| Some((self.page_waits(page)?, page, PAGE))))
    }
}

pub struct Moved {
    view: Box<dyn View>,
    /// The pager's arena: start and end.
    arena: [AtomicU64; 2],
    drift: bool,
    all: bool,
    keep: bool,
    /// [`TREES_ON_CARD`].
    trees: bool,
    /// What draws named, with [`CHUNK_RETRY`].
    drawn: Option<Drawn>,
    /// Held while pages are placed, shown or given back, and while kept ones go back to RAM. (Behind `gate`, before the
    /// book.)
    ages: Mutex<()>,
    /// Held while a page of small chunks changes hands.
    gate: Mutex<()>,
    book: Mutex<Book>,
    work: Condvar,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// `[skip, skip + len)` of the bytes `ram`.
fn part(ram: &[Source], skip: u64, len: u64) -> Vec<Source> {
    let mut start = 0u64;
    let of = |r: &Source| {
        let (s, e) = (start.max(skip), (start + r.len).min(skip + len));
        let piece = (s < e).then(|| Source { buffer: r.buffer, offset: r.offset + (s - start), len: e - s });
        start += r.len;
        piece
    };
    ram.iter().filter_map(of).collect()
}

/// The moved chunks that `[at, end)` touches, the last first.
fn over(chunks: &mut BTreeMap<u64, Chunk>, at: u64, end: u64) -> impl Iterator<Item = (u64, &mut Chunk)> {
    chunks.range_mut(..end).rev().map(|(&s, c)| (s, c)).take_while(move |(s, c)| s + c.pages > at)
}

impl Moved {
    fn new(view: Box<dyn View>, ring: Ring, back: Option<Ring>, arena: Range<u64>, all: bool) -> Moved {
        let drift = back.is_some();
        let book = Book {
            chunks: BTreeMap::new(),
            shared: BTreeMap::new(),
            small: BTreeMap::new(),
            in_ram: BTreeMap::new(),
            turn: 0,
            store: State::new(ring, back).fold_writes(larp_core::switch::on("LGX_FOLD_WRITES")),
            live: Tally::default(),
            moved: BTreeMap::new(),
            left: Default::default(),
            callers: BTreeMap::new(),
            told_bytes: 0,
            compared: 0,
            drift: BTreeMap::new(),
            drifts: 0,
            kept: 0,
            let_go: 0,
            unplaced: 0,
            retried: Tally::default(),
            gathered: Tally::default(),
            given: 0,
        };
        Moved { view, arena: [AtomicU64::new(arena.start), AtomicU64::new(arena.end)], drift, all, keep: false, trees: false, drawn: None, ages: Mutex::new(()), gate: Mutex::new(()), book: Mutex::new(book), work: Condvar::new() }
    }

    /// The pages of a chunk given back stay on the card for a while ([`KEEP_PAGES`]).
    fn keeping(mut self, on: bool) -> Moved {
        self.keep = on;
        self
    }

    /// Ray-tracing structures are chunks like others ([`TREES_ON_CARD`]).
    fn with_trees(mut self, on: bool) -> Moved {
        self.trees = on;
        self
    }

    /// Card memory by the page ([`CHUNK_PAGES`]). Before the first slab.
    fn paged(mut self, on: bool) -> Moved {
        let b = self.book.get_mut().unwrap_or_else(|e| e.into_inner());
        let store = std::mem::replace(&mut b.store, State::new(Ring::new(vk::Buffer::null(), std::ptr::null_mut(), 0), None));
        b.store = store.by_page(on);
        self
    }

    /// Chunks refused for want of room are tried again ([`CHUNK_RETRY`]).
    fn retrying(mut self, on: bool) -> Moved {
        let pages = (*self.arena[1].get_mut() - *self.arena[0].get_mut()) / PAGE;
        self.drawn = on.then(|| Drawn { marks: (0..pages).map(|_| AtomicU8::new(0)).collect(), now: AtomicU8::new(1) });
        self
    }

    /// A draw reads from `at`.
    fn saw(&self, at: u64) {
        let Some(d) = &self.drawn else { return };
        let Some(offset) = at.checked_sub(self.arena[0].load(Ordering::Relaxed)) else { return };
        if let Some(m) = d.marks.get((offset / PAGE) as usize) {
            let now = d.now.load(Ordering::Relaxed);
            if m.load(Ordering::Relaxed) != now {
                m.store(now, Ordering::Relaxed);
            }
        }
    }

    /// Kept pages show RAM again: those `which` names of the store.
    fn let_go(&self, which: impl FnOnce(&mut State) -> Vec<(u64, u64)>) {
        if !self.keep {
            return;
        }
        let _ages = lock(&self.ages);
        let pages = which(&mut lock(&self.book).store);
        if pages.is_empty() {
            return;
        }
        if let Err(e) = self.view.show_ram(&pages) {
            // (They stay kept, and are asked for again.)
            crate::obj::once!(error, error = %e, "lgx mem: kept pages do not go back to RAM");
            return;
        }
        let mut b = lock(&self.book);
        for (at, len) in pages {
            b.store.unplace(at, len);
            b.let_go += len / PAGE;
        }
    }

    /// `[at, at + len)` is read from RAM from here on: no page of it is kept.
    fn ram_only(&self, at: u64, len: u64) {
        let from = at & !(PAGE - 1);
        if self.near(at, len) {
            self.let_go(|s| s.kept(from, (at + len).next_multiple_of(PAGE) - from));
        }
    }

    /// The pager hands out `[at, at + len)` for the title's CPU alone: it is never placed.
    pub(super) fn handed_to_cpu(&self, at: u64, len: u64) {
        self.ram_only(at, len);
    }

    /// Whether `[at, at + len)` touches the pager's arena, which every moved chunk lies in.
    fn near(&self, at: u64, len: u64) -> bool {
        at < self.arena[1].load(Ordering::Relaxed) && at.saturating_add(len) > self.arena[0].load(Ordering::Relaxed)
    }

    // --- The life of a chunk ---------------------------------------------------------------------------------------

    /// The title placed the chunk at `range`: its bytes are written, and no work reads it yet.
    pub fn place(&self, range: Range<u64>, by: Placer) {
        let len = range.end.saturating_sub(range.start);
        if len == 0 {
            return;
        }
        crate::diag::tree_touched(range.start, len, "placed");
        crate::diag::tree_gone(range.start, len);
        let by = if self.trees && by.trees { Placer { caller: by.caller, family: Some(TREES), ..Placer::default() } } else { by };
        if self.all && len < PAGE {
            return self.place_small(range.start, len, by);
        }
        // Placed again, or a part of it was: the same pages, maybe other bytes.
        let again = self.near(range.start, len) && over(&mut lock(&self.book).chunks, range.start, range.end).next().is_some();
        if again && by.trees && self.back_to_ram(range.start, len) {
            return self.stays(range.start, len, by, Left::Trees);
        }
        if again {
            crate::obj::once!(warn, at = format_args!("{:#x}", range.start), len, caller = format_args!("{:#x}", by.caller), "lgx mem: a chunk in card memory was placed again; copied again");
            return self.written(range.start, len);
        }
        if let Err(why) = self.move_to_card(range.start, len, by) {
            self.stays(range.start, len, by, why);
        }
    }

    /// The chunk at `at` stays in RAM.
    fn stays(&self, at: u64, len: u64, by: Placer, why: Left) {
        bump(Counter::ChunksLeft);
        self.ram_only(at, len);
        let mut b = lock(&self.book);
        b.stays(at, len, by, why);
        if matches!(why, Left::Small | Left::Family | Left::Textures) {
            b.callers.entry(by.caller).or_default().add(len);
        }
    }

    /// The kind of a chunk placed by `by`, if it may go to the card.
    fn family(&self, by: Placer) -> Result<&'static str, Left> {
        match by.family {
            Some(f) => Ok(f),
            None if self.all && by.textures => Err(Left::Textures),
            None if self.all && by.trees => Err(Left::Trees),
            None if self.all => Ok("other"),
            None => Err(Left::Family),
        }
    }

    /// The pages `[at, at + len)` touches show RAM from the next submission on, and take no more copies: their chunks are
    /// cut there. RAM holds what the card's copies do, so work under way may read either. False: refused, all is as it was.
    fn back_to_ram(&self, at: u64, len: u64) -> bool {
        let _gate = lock(&self.gate);
        self.pages_back(at, len)
    }

    /// [`Moved::back_to_ram`] with `gate` held.
    fn pages_back(&self, at: u64, len: u64) -> bool {
        let (from, to) = (at & !(PAGE - 1), (at + len).next_multiple_of(PAGE));
        if !self.near(at, len) {
            return true;
        }
        let _ages = lock(&self.ages);
        // (None of them goes meanwhile: that takes `ages`, or `gate` for a page of small ones.)
        let hit: Vec<(u64, u64, u64, bool)> = over(&mut lock(&self.book).chunks, from, to).map(|(s, c)| (s, s.max(from), (s + c.pages).min(to), c.shown)).collect();
        let shown: Vec<(u64, u64)> = hit.iter().filter(|h| h.3).map(|h| (h.1, h.2 - h.1)).collect();
        if !shown.is_empty()
            && let Err(e) = self.view.show_ram(&shown)
        {
            crate::obj::once!(error, error = %e, at = format_args!("{at:#x}"), len, "lgx mem: pages of a ray-tracing structure do not go back to RAM; later writes to it are not seen on the card");
            return false;
        }
        let mut b = lock(&self.book);
        let b = &mut *b;
        for (s, from, to, shown) in hit {
            let Some(c) = b.chunks.remove(&s) else { continue };
            if !shown {
                // Its copy was under way: all of it stays where it is read, in RAM.
                b.store.unplace(s, c.pages);
                continue;
            }
            crate::obj::once!(info, at = format_args!("{at:#x}"), len, kind = c.family, "lgx mem: a ray-tracing structure was placed in a page in card memory; the page is read from RAM from here on");
            b.store.take_out(from, to - from, s, &c.ram);
            b.live.0 -= 1;
            b.live.1 -= to - from;
            for (p, pages) in [(s, from - s), (to, s + c.pages - to)] {
                if pages > 0 {
                    b.live.0 += 1;
                    b.chunks.insert(p, Chunk { len: (s + c.len - p).min(pages), pages, family: c.family, ram: part(&c.ram, p - s, pages), released: c.released, shown: true, check: c.check });
                }
            }
            if let Some(p) = b.shared.get_mut(&from) {
                p.on_card = false;
            }
            // (Their bytes do not come back from the card any more.)
            b.small.range_mut(from..to).filter(|(_, c)| matches!(c.check, Check::Under(_))).for_each(|(_, c)| c.check = Check::Done);
        }
        true
    }

    /// A chunk that shares its page was placed. The page goes to the card with the first of them: no other in it is read
    /// then, so its pages can change hands. Later ones are written into it, also those of kinds that would stay.
    fn place_small(&self, at: u64, len: u64, by: Placer) {
        let page = at & !(PAGE - 1);
        if at + len > page + PAGE || !self.near(page, PAGE) {
            if by.trees {
                self.back_to_ram(at, len);
            }
            return self.stays(at, len, by, if by.trees { Left::Trees } else { Left::Foreign });
        }
        let family = by.family.unwrap_or("other");
        let _gate = lock(&self.gate);
        if by.trees {
            self.pages_back(page, PAGE);
        }
        // In whole pages that are moved already (a slab, placed as one): their copy gets it.
        let whole = {
            let mut b = lock(&self.book);
            !b.shared.contains_key(&page) && over(&mut b.chunks, at, at + len).next().is_some()
        };
        if whole {
            return self.written(at, len);
        }
        let stays = {
            let mut b = lock(&self.book);
            let b = &mut *b;
            // (Of a structure that has more pages than this one, too.)
            let trees = by.trees || !b.shared.contains_key(&page) && b.tree_in(page);
            let small = Small { len, family, released: false, check: Check::NotYet };
            let again = b.small.insert(at, small).is_some();
            if let Some(s) = b.shared.get_mut(&page) {
                s.chunks += u32::from(!again);
                if let Some(c) = b.chunks.get(&page).filter(|_| s.on_card) {
                    // SAFETY: a chunk's pages have memory from its hand-out on.
                    unsafe { b.store.write(page, at - page, len, page as *const u8, &c.ram) };
                    if !again {
                        b.moved.entry(family).or_default().add(len);
                        bump(Counter::ChunksMoved);
                    }
                    return;
                }
                // (Its page is on its way to the card, and shows RAM until it is there.)
                if let Some(c) = b.chunks.get(&page).filter(|c| !c.shown) {
                    // SAFETY: as above.
                    unsafe { b.store.write(page, at - page, len, page as *const u8, &c.ram) };
                }
            } else {
                b.shared.insert(page, Shared { chunks: 1, on_card: !trees });
            }
            // (A page in RAM stays there while a chunk in it lives, but for [`Moved::retry`].)
            let stays = !b.shared[&page].on_card;
            if stays {
                b.stays(at, len, by, if trees { Left::Trees } else { Left::Room });
                bump(Counter::ChunksLeft);
            }
            stays
        };
        if stays {
            // (The page may be a kept one.)
            return self.ram_only(at, len);
        }
        match self.show_pages(page, PAGE, PAGE, "small") {
            Ok(()) => lock(&self.book).moved.entry(family).or_default().add(len),
            Err(why) => {
                if let Some(s) = lock(&self.book).shared.get_mut(&page) {
                    s.on_card = false;
                }
                self.stays(at, len, by, why);
            }
        }
    }

    fn move_to_card(&self, at: u64, len: u64, by: Placer) -> Result<(), Left> {
        if len < PAGE || len == PAGE && !self.all {
            return Err(Left::Small);
        }
        let family = self.family(by)?;
        self.show_pages(at, len, len.next_multiple_of(PAGE), family)
    }

    /// Gives the whole pages `[at, at + pages)`, of which `len` bytes are a chunk's, card memory with what RAM holds.
    fn show_pages(&self, at: u64, len: u64, pages: u64, family: &'static str) -> Result<(), Left> {
        let inside = at >= self.arena[0].load(Ordering::Relaxed) && at + pages <= self.arena[1].load(Ordering::Relaxed);
        if !at.is_multiple_of(PAGE) || !inside {
            return Err(Left::Foreign);
        }
        let ram = self.ram(at, pages).ok_or(Left::NoSource)?;
        let _ages = lock(&self.ages);
        let shown = {
            let mut b = lock(&self.book);
            let shown = b.store.place(at, pages, &ram).map_err(|e| match e {
                Refused::Room => Left::Room,
                Refused::Pages => Left::Pages,
                Refused::Stopped => Left::Stopped,
            })?;
            b.chunks.insert(at, Chunk { len, pages, family, ram, released: false, shown: true, check: Check::NotYet });
            b.live.add(pages);
            if family != "small" {
                b.moved.entry(family).or_default().add(len);
            }
            shown
        };
        let shown: Vec<CardPages> = shown.iter().map(|s| CardPages { at: s.at, len: s.len, memory: s.memory, offset: s.offset }).collect();
        if let Err(e) = self.view.show_card(&shown) {
            crate::obj::once!(error, error = %e, at = format_args!("{at:#x}"), len, "lgx mem: a chunk's pages were not bound to card memory; it stays in RAM");
            // (Some may have been queued.)
            let _ = self.view.show_ram(&[(at, pages)]);
            let mut b = lock(&self.book);
            b.store.condemn(at, pages);
            b.chunks.remove(&at);
            b.live.0 -= 1;
            b.live.1 -= pages;
            return Err(Left::Bind);
        }
        bump(Counter::ChunksMoved);
        self.work.notify_one();
        Ok(())
    }

    /// The RAM of the pages `[at, at + len)` as the card copies from it, in order.
    fn ram(&self, at: u64, len: u64) -> Option<Vec<Source>> {
        let (mut cur, end) = (at, at + len);
        let mut out = Vec::new();
        while cur < end {
            let (buffer, offset, room) = self.view.source(cur).filter(|s| s.2 > 0)?;
            let len = room.min(end - cur);
            out.push(Source { buffer, offset, len });
            cur += len;
        }
        Some(out)
    }

    // --- Tried again -----------------------------------------------------------------------------------------------

    /// Gives card memory to chunks that found none when they were placed, if there is room now: those that draws named
    /// first, then the oldest. The card reads them all the while, so nothing is shown yet: their copies go with the next
    /// submission, writes told of follow as for any chunk, and [`Moved::reveal`] does the rest.
    fn retry(&self) {
        let Some(drawn) = &self.drawn else { return };
        let picked: Vec<(u64, u64)> = {
            let b = lock(&self.book);
            if b.store.free_bytes() < PAGE {
                return;
            }
            let base = self.arena[0].load(Ordering::Relaxed);
            let page = |at: u64| (at.saturating_sub(base) / PAGE) as usize;
            let mut waits: Vec<(bool, u64, u64, u64)> = b.waiting().map(|(turn, at, pages)| (!drawn.lately(page(at)..page(at + pages)), turn, at, pages)).collect();
            waits.sort_unstable();
            let (mut taken, mut picked) = (0, Vec::new());
            for (idle, _, at, pages) in waits {
                let spare = taken + if idle { RETRY_SPARE } else { 0 };
                if (taken == 0 || taken + pages <= RETRY_BYTES) && b.store.fits(at, pages, spare) {
                    taken += pages;
                    picked.push((at, pages));
                }
                if taken >= RETRY_BYTES {
                    break;
                }
            }
            picked
        };
        for (at, pages) in picked {
            let Some(ram) = self.ram(at, pages) else { continue };
            let _gate = lock(&self.gate);
            let _ages = lock(&self.ages);
            let mut b = lock(&self.book);
            let b = &mut *b;
            // (It may be gone by now, or another is there.)
            let own = b.in_ram.get(&at).filter(|r| r.len.next_multiple_of(PAGE) == pages && b.waits_for_room(at, r)).map(|r| (r.len, r.by.family.unwrap_or("other")));
            let Some((len, family)) = own.or_else(|| b.page_waits(at).filter(|_| pages == PAGE).map(|_| (PAGE, "small"))) else { continue };
            if !b.store.kept(at, pages).is_empty() {
                continue;
            }
            let Ok(shown) = b.store.place(at, pages, &ram) else { continue };
            b.store.follow(at, pages, shown);
            b.chunks.insert(at, Chunk { len, pages, family, ram, released: false, shown: false, check: Check::NotYet });
        }
    }

    /// Chunks of [`Moved::retry`] whose copies the card has made show them from the next submission on. Work under way may
    /// read either: both hold the bytes.
    fn reveal(&self) {
        if self.drawn.is_none() || !lock(&self.book).store.arrived() {
            return;
        }
        // (Held over the change of pages: nobody gives them back or places small ones in them meanwhile.)
        let _gate = lock(&self.gate);
        let _ages = lock(&self.ages);
        let ready: Vec<(u64, u64, Vec<CardPages>)> = {
            let mut b = lock(&self.book);
            let b = &mut *b;
            let mut ready = Vec::new();
            for (at, len, shown) in b.store.followed() {
                // (Released: its pages go back as they are, in RAM.)
                let Some(c) = b.chunks.get_mut(&at).filter(|c| !c.shown && !c.released && c.pages == len) else { continue };
                c.shown = true;
                b.live.add(len);
                ready.push((at, len, shown.iter().map(|s| CardPages { at: s.at, len: s.len, memory: s.memory, offset: s.offset }).collect()));
            }
            ready
        };
        for (at, len, pages) in ready {
            let shown = self.view.show_card(&pages);
            if let Err(e) = &shown {
                crate::obj::once!(error, error = %e, at = format_args!("{at:#x}"), len, "lgx mem: a chunk tried again was not bound to card memory; it stays in RAM");
                // (Some may have been queued.)
                let _ = self.view.show_ram(&[(at, len)]);
            }
            let mut b = lock(&self.book);
            let b = &mut *b;
            if shown.is_ok() && let Some(page) = b.shared.get_mut(&at) {
                // (Those released meanwhile are not in the list any more.)
                page.on_card = true;
                while let Some((&s, r)) = b.in_ram.range(at..at + PAGE).next() {
                    let (len, family) = (r.len, r.by.family.unwrap_or("other"));
                    b.in_ram.remove(&s);
                    b.moved.entry(family).or_default().add(len);
                    b.retried.add(len);
                    bump(Counter::ChunksMoved);
                }
            } else if shown.is_ok() {
                b.in_ram.remove(&at);
                if let Some(c) = b.chunks.get(&at) {
                    b.moved.entry(c.family).or_default().add(c.len);
                    b.retried.add(c.len);
                }
                bump(Counter::ChunksMoved);
            } else {
                b.store.condemn(at, len);
                b.chunks.remove(&at);
                b.live.0 -= 1;
                b.live.1 -= len;
                b.in_ram.range_mut(at..at + len).for_each(|(_, r)| r.why = Left::Bind);
            }
        }
    }

    /// Takes the chunks out of a slab that is to be emptied, if the others have room for them and `floor` bytes: they are
    /// read from RAM from the next submission on, and [`Moved::retry`] brings them back into the others. RAM holds what the
    /// card's copies do, so work under way may read either.
    fn gather(&self, floor: u64) {
        if self.drawn.is_none() || self.keep || self.drift {
            return;
        }
        let _gate = lock(&self.gate);
        let _ages = lock(&self.ages);
        let out: BTreeMap<u64, u64> = {
            let mut b = lock(&self.book);
            let b = &mut *b;
            let pages = b.store.emptying(floor);
            // (One whose copy is under way is asked for again once it is shown; one released goes by itself.)
            let mut out = BTreeMap::new();
            for (at, len) in pages {
                let small = &b.small;
                let tree = |s: u64, c: &Chunk| c.family == TREES || c.family == "small" && small.range(s..s + PAGE).any(|(_, c)| c.family == TREES);
                out.extend(over(&mut b.chunks, at, at + len).filter(|(s, c)| c.shown && !c.released && !tree(*s, c)).map(|(s, c)| (s, c.pages)));
            }
            out
        };
        if out.is_empty() {
            return;
        }
        let pages: Vec<(u64, u64)> = out.into_iter().collect();
        if let Err(e) = self.view.show_ram(&pages) {
            crate::obj::once!(error, error = %e, "lgx mem: chunks do not go back to RAM; their slab stays");
            return;
        }
        let mut b = lock(&self.book);
        let b = &mut *b;
        for (at, pages) in pages {
            let Some(c) = b.chunks.remove(&at) else { continue };
            b.store.unplace(at, pages);
            b.live.0 -= 1;
            b.live.1 -= pages;
            b.gathered.add(pages);
            b.turn += 1;
            let waits = |len, family| InRam { len, why: Left::Room, by: Placer { family: Some(family), ..Placer::default() }, turn: b.turn };
            if let Some(p) = b.shared.get_mut(&at) {
                p.on_card = false;
                let small: Vec<(u64, InRam)> = b.small.range(at..at + PAGE).filter(|(_, c)| !c.released).map(|(&s, c)| (s, waits(c.len, c.family))).collect();
                b.in_ram.extend(small);
            } else if !c.released {
                b.in_ram.insert(at, waits(c.len, c.family));
            }
        }
    }

    /// The CPU wrote `[at, at + len)`. In chunks that are not moved there is nothing to do: the card reads RAM.
    pub fn written(&self, at: u64, len: u64) {
        if len == 0 || !self.near(at, len) {
            return;
        }
        crate::diag::tree_touched(at, len, "written");
        let mut b = lock(&self.book);
        let Book { chunks, store, told_bytes, .. } = &mut *b;
        for (s, c) in over(chunks, at, at + len).filter(|(_, c)| !c.released) {
            let (from, to) = (at.max(s), (at + len).min(s + c.pages));
            *told_bytes += to - from;
            // SAFETY: a chunk's pages have memory from its hand-out on: the pager's arena gives none back.
            unsafe { store.write(s, from - s, to - from, s as *const u8, &c.ram) };
        }
    }

    /// The title released the chunk at `[at, at + len)`. `held`: a queue holds work back, which may still need copies
    /// that are not on the card; without it whatever needs them has them in front already.
    pub fn released(&self, at: u64, len: u64, held: bool) {
        if !self.near(at, len) {
            return;
        }
        crate::diag::tree_touched(at, len, "released");
        crate::diag::tree_gone(at, len);
        let mut b = lock(&self.book);
        if self.keep {
            let from = at & !(PAGE - 1);
            b.unplaced += u64::from(!b.store.kept(from, (at + len).next_multiple_of(PAGE) - from).is_empty());
        }
        while let Some((&s, _)) = b.in_ram.range(at..at + len).next() {
            b.in_ram.remove(&s);
        }
        b.small.range_mut(at..at + len).for_each(|(_, c)| c.released = true);
        // (Others live in the page of small ones.)
        if len < PAGE && self.all {
            return;
        }
        let Book { chunks, store, shared, .. } = &mut *b;
        for (s, c) in over(chunks, at, at + len).filter(|(s, _)| !shared.contains_key(s)) {
            c.released = true;
            // (A copy that is to be compared must be whole.)
            if !held && !self.drift {
                store.cancel(s, c.pages);
            }
        }
    }

    /// The card is past the released chunk at `[at, at + len)`: its pages show RAM again from the next submission on.
    /// False: not yet, ask again (its copy is being compared, or the bind was refused).
    pub fn given_back(&self, at: u64, len: u64) -> bool {
        if !self.near(at, len) {
            return true;
        }
        if self.all && !self.small_given_back(at, len) {
            return false;
        }
        let _ages = lock(&self.ages);
        let pages: Vec<(u64, u64)> = {
            let mut b = lock(&self.book);
            let Book { chunks, store, shared, .. } = &mut *b;
            let mut wait = false;
            let mut pages = Vec::new();
            // (Never shown: its pages are RAM's already.)
            let hidden: Vec<(u64, u64)> = over(chunks, at, at + len).filter(|(_, c)| !c.shown).map(|(s, c)| (s, c.pages)).collect();
            for (s, n) in hidden {
                store.unplace(s, n);
                chunks.remove(&s);
            }
            // (A page still shared is that of other chunks.)
            for (s, c) in over(chunks, at, at + len).filter(|(s, _)| !shared.contains_key(s)) {
                if self.drift && c.check == Check::NotYet {
                    c.check = Check::Under(c.len);
                    store.check(s, c.len);
                }
                wait |= matches!(c.check, Check::Under(_));
                pages.push((s, c.pages));
            }
            if wait {
                return false;
            }
            pages
        };
        let pages = self.kept(pages);
        if pages.is_empty() {
            return true;
        }
        if let Err(e) = self.view.show_ram(&pages) {
            crate::obj::once!(error, error = %e, at = format_args!("{at:#x}"), len, "lgx mem: a released chunk's pages do not go back to RAM; they are not handed out until they do");
            return false;
        }
        let mut b = lock(&self.book);
        for (s, n) in pages {
            b.store.unplace(s, n);
            if b.chunks.remove(&s).is_some() {
                b.live.0 -= 1;
                b.live.1 -= n;
            }
        }
        true
    }

    /// Keeps the pages of the chunks `pages`, which are gone then ([`KEEP_PAGES`]); those that have to show RAM.
    fn kept(&self, pages: Vec<(u64, u64)>) -> Vec<(u64, u64)> {
        if !self.keep {
            return pages;
        }
        let mut b = lock(&self.book);
        let b = &mut *b;
        pages
            .into_iter()
            .filter(|&(s, n)| {
                let kept = b.store.keep(s, n);
                if kept {
                    b.kept += 1;
                    if b.chunks.remove(&s).is_some() {
                        b.live.0 -= 1;
                        b.live.1 -= n;
                    }
                }
                !kept
            })
            .collect()
    }

    /// [`Moved::given_back`] for the small chunks in `[at, at + len)`. A page with none left shows RAM again.
    fn small_given_back(&self, at: u64, len: u64) -> bool {
        if lock(&self.book).small.range(at..at + len).next().is_none() {
            return true;
        }
        let _gate = lock(&self.gate);
        // Pages, and how many chunks go from each.
        let mut from: BTreeMap<u64, u32> = BTreeMap::new();
        let empty: Vec<(u64, u64)> = {
            let mut b = lock(&self.book);
            let Book { store, small, shared, .. } = &mut *b;
            let mut wait = false;
            for (&s, c) in small.range_mut(at..at + len) {
                let page = s & !(PAGE - 1);
                *from.entry(page).or_default() += 1;
                if self.drift && c.check == Check::NotYet && shared.get(&page).is_some_and(|p| p.on_card) {
                    c.check = Check::Under(c.len);
                    store.check(s, c.len);
                }
                wait |= matches!(c.check, Check::Under(_));
            }
            if wait {
                return false;
            }
            from.iter().filter(|(page, n)| shared.get(page).is_some_and(|p| p.on_card && p.chunks <= **n)).map(|(&page, _)| (page, PAGE)).collect()
        };
        let empty = self.kept(empty);
        if !empty.is_empty() && let Err(e) = self.view.show_ram(&empty) {
            crate::obj::once!(error, error = %e, at = format_args!("{at:#x}"), "lgx mem: a page of small chunks does not go back to RAM; it is not handed out until it does");
            return false;
        }
        let mut b = lock(&self.book);
        let b = &mut *b;
        for (page, _) in empty {
            b.store.unplace(page, PAGE);
            if b.chunks.remove(&page).is_some() {
                b.live.0 -= 1;
                b.live.1 -= PAGE;
            }
        }
        let gone: Vec<u64> = b.small.range(at..at + len).map(|(&s, _)| s).collect();
        gone.iter().for_each(|s| _ = b.small.remove(s));
        for (page, n) in from {
            if let Some(p) = b.shared.get_mut(&page) {
                p.chunks = p.chunks.saturating_sub(n);
                if p.chunks == 0 {
                    b.shared.remove(&page);
                }
            }
        }
        true
    }

    /// The title gave `[at, at + len)` back to a slab of its own: it may write there before it places anything.
    fn in_a_slab(&self, at: u64) {
        if let Some(c) = lock(&self.book).small.get_mut(&at).filter(|c| c.check == Check::NotYet) {
            c.check = Check::Done;
        }
    }

    // --- Submissions -----------------------------------------------------------------------------------------------

    fn take(&self) -> Option<Vec<Step>> {
        lock(&self.book).store.take()
    }

    fn batch_sent(&self) -> Option<u64> {
        lock(&self.book).store.sent()
    }

    /// The card is past `batch`.
    fn done(&self, batch: u64) {
        let arrived = {
            let mut b = lock(&self.book);
            b.store.done(batch);
            b.store.arrived()
        };
        if self.drift || arrived {
            self.work.notify_one();
        }
    }

    // --- The thread ------------------------------------------------------------------------------------------------

    /// Compares what came back from the card with RAM. The pager keeps the pages until this is done, so RAM holds what
    /// the title left there.
    fn compare_ready(&self) {
        let ready: Vec<_> = {
            let mut b = lock(&self.book);
            let ready = b.store.ready();
            ready.into_iter().map(|r| (r, b.store.back_at(&r))).collect()
        };
        for (r, card) in ready {
            // SAFETY: the chunk's pages have memory (as in `written`); the slice of the read-back ring is this copy's until
            // it is given back below.
            let drift = unsafe { card_store::compare(r.at as *const u8, card, r.len) };
            let mut b = lock(&self.book);
            b.store.compared(r);
            let Book { chunks, small, compared, drift: by_family, drifts, .. } = &mut *b;
            let of_small = small.range_mut(..=r.at).next_back().filter(|(s, c)| r.at < *s + c.len);
            let found = match of_small {
                Some((&s, c)) => Some((s, c.len, c.family, &mut c.check)),
                None => chunks.range_mut(..=r.at).next_back().map(|(&s, c)| (s, c.len, c.family, &mut c.check)),
            };
            let Some((s, len, family, check)) = found else { continue };
            if let Check::Under(left) = *check {
                let left = left.saturating_sub(r.len);
                *check = if left == 0 { Check::Done } else { Check::Under(left) };
                *compared += u64::from(left == 0);
            }
            let Some(d) = drift else { continue };
            *drifts += 1;
            *by_family.entry(family).or_default() += 1;
            bump(Counter::ChunkDrift);
            if *drifts <= SAID || drifts.is_power_of_two() {
                tracing::warn!(
                    family,
                    chunk = format_args!("{s:#x}"),
                    len,
                    offset = format_args!("{:#x}", r.at - s + d.offset),
                    blocks = d.blocks,
                    ram = format_args!("{:08x?}", d.ram),
                    card = format_args!("{:08x?}", d.card),
                    n = *drifts,
                    "lgx mem: a chunk's copy on the card is not what RAM holds: a write nobody told of, or one of the card's own"
                );
            }
        }
    }

    /// Keeps [`SPARES`] slabs ready while the card's budget has room for them, and gives up the empty ones while it is
    /// overrun. What is left of the others is still handed out then: it is the card's already, and a chunk refused it is
    /// read over the bus for as long as it lives.
    fn tend(&self, dev: &lgx_vk::Device, over_since: &mut Option<Instant>) {
        let (used, budget, size) = super::heap::card_budget(dev, true);
        let stands = if super::heap::gives_back() { stands(used, budget, super::heap::headroom(size)) } else { Stands::Wide };
        *over_since = if used > budget { over_since.or_else(|| Some(Instant::now())) } else { None };
        let drain = over_since.is_some_and(|t| t.elapsed() >= TICK);
        if stands == Stands::Narrow && !drain {
            self.gather(FLOOR);
        }
        let empty = {
            let mut b = lock(&self.book);
            let free = b.store.free_bytes();
            let keep = match stands {
                _ if drain => 0,
                // (Of what is free in slabs that are in use, too.)
                Stands::Narrow => {
                    let whole = b.store.slabs().2;
                    whole - whole.min((free.saturating_sub(FLOOR) / SLAB) as usize)
                }
                _ => slabs_kept(),
            };
            let empty = b.store.take_empty(keep);
            b.given += empty.len() as u64;
            empty
        };
        if !empty.is_empty() {
            let memory: Vec<String> = empty.iter().map(|s| format!("{:x}", ash::vk::Handle::as_raw(s.memory))).collect();
            tracing::info!(memory = %memory.join(" "), drain, "lgx mem: slabs of streamed chunks go back to the driver");
        }
        empty.into_iter().for_each(|s| card_store::free_slab(dev, s));
        if drain {
            self.let_go(|s| s.aged(true));
        }
        while !drain {
            let (held, spare, failed, free) = {
                let b = lock(&self.book);
                let (held, _, spare) = b.store.slabs();
                (held as u64, spare, b.store.failed(), b.store.free_bytes())
            };
            let (used, budget, size) = super::heap::card_budget(dev, true);
            let headroom = super::heap::headroom(size);
            let (enough, left) = if stands == Stands::Wide { (spare >= SPARES, headroom) } else { (free >= FLOOR, headroom.min(LAST)) };
            if failed || enough || (held + 1) * SLAB > most(size) || used + SLAB + left > budget {
                return;
            }
            match card_store::make_slab(dev) {
                Ok(s) => lock(&self.book).store.add_slab(s),
                Err(e) => {
                    crate::obj::once!(warn, error = %e, held, "lgx mem: the card gave no memory for streamed chunks; more of them stay in RAM");
                    return;
                }
            }
        }
    }

    fn run(&self, dev: &lgx_vk::Device) {
        let mut over_since = None;
        let mut aged = Instant::now();
        let (mut tried, mut marked) = (Instant::now(), Instant::now());
        loop {
            if aged.elapsed() >= KEPT {
                aged = Instant::now();
                self.let_go(|s| s.aged(false));
            }
            self.compare_ready();
            crate::diag::trees_checked();
            self.tend(dev, &mut over_since);
            self.reveal();
            if let Some(d) = self.drawn.as_ref().filter(|_| tried.elapsed() >= TICK) {
                tried = Instant::now();
                self.retry();
                if marked.elapsed() >= MARKS {
                    marked = Instant::now();
                    d.now.store(d.now.load(Ordering::Relaxed).wrapping_add(1).max(1), Ordering::Relaxed);
                }
            }
            drop(self.work.wait_timeout(lock(&self.book), TICK));
        }
    }

    fn report(&self) {
        let mib = |b: u64| b >> 20;
        let b = lock(&self.book);
        let k = b.store.counts();
        let (slabs, free, _) = b.store.slabs();
        let list = |t: &Tally| format!("{} ({} MiB)", t.0, mib(t.1));
        let moved: Vec<String> = b.moved.iter().map(|(f, t)| format!("{f}: {}", list(t))).collect();
        let left: Vec<String> = REASONS.iter().zip(&b.left).filter(|(_, t)| t.0 > 0).map(|(r, t)| format!("{r}: {}", list(t))).collect();
        let mut callers: Vec<_> = b.callers.iter().collect();
        callers.sort_by_key(|(_, t)| std::cmp::Reverse(t.1));
        let callers: Vec<String> = callers.iter().map(|(at, t)| format!("title+{at:#x}: {}", list(t))).collect();
        tracing::info!(
            now = %list(&b.live),
            slabs,
            free_grants = free,
            free_mib = mib(b.store.free_bytes()),
            unusable_grants = k.unusable,
            moved = %moved.join(", "),
            left_in_ram = %left.join(", "),
            left_by_caller = %callers.join(", "),
            copies = k.copies,
            from_ram_mib = mib(k.ram_bytes),
            from_ring_kib = k.ring_bytes >> 10,
            told_kib = b.told_bytes >> 10,
            merged = k.merged,
            past_the_ring = k.from_ram,
            cancelled = k.cancelled,
            unsent = k.unsent,
            kept = b.kept,
            kept_pages_let_go = b.let_go,
            never_placed_on_kept = b.unplaced,
            "lgx mem: streamed chunks in card memory"
        );
        if self.drift {
            tracing::info!(chunks_compared = b.compared, differences = b.drifts, by_family = ?b.drift, "lgx mem: chunks on the card compared with RAM ({DRIFT})");
        }
    }

    /// Where the chunks alive now lie, once a minute.
    fn report_alive(&self) {
        let mib = |b: u64| b >> 20;
        let list = |t: &Tally| format!("{} ({} MiB)", t.0, mib(t.1));
        let b = lock(&self.book);
        let (mut alive, mut may, mut copying) = ([Tally::default(); REASONS.len()], Tally::default(), Tally::default());
        b.in_ram.values().for_each(|r| alive[r.why as usize].add(r.len));
        b.waiting().for_each(|(.., pages)| may.add(pages));
        b.chunks.values().filter(|c| !c.shown).for_each(|c| copying.add(c.len));
        let in_ram: Vec<String> = REASONS.iter().zip(&alive).filter(|(_, t)| t.0 > 0).map(|(r, t)| format!("{r}: {}", list(t))).collect();
        let moved = b.moved.values().fold(Tally::default(), |a, t| Tally(a.0 + t.0, a.1 + t.1));
        tracing::info!(
            on_card = %list(&b.live),
            in_ram = %in_ram.join(", "),
            may_be_tried_again = %list(&may),
            copying = %list(&copying),
            free_mib = mib(b.store.free_bytes()),
            retried = %list(&b.retried),
            moved = %list(&moved),
            gathered = %list(&b.gathered),
            slabs_given_back = b.given,
            "lgx mem: streamed chunks alive (retried, moved, gathered, given back: since the start)"
        );
    }
}

// --- The process's -----------------------------------------------------------------------------------------------------

static MOVED: OnceLock<Option<Moved>> = OnceLock::new();
/// Why nothing is moved although the switch is set.
static WHY_RAM: OnceLock<&'static str> = OnceLock::new();

/// Leaves every chunk in RAM, for `why`: the title's writes would not be told. Before the pager opens.
pub fn keep_in_ram(why: &'static str) {
    let _ = WHY_RAM.set(why);
}

/// Whether ray-tracing structures go to the card: only where what the card unpacks comes back to RAM, and not where the
/// light without rays is drawn: nothing reads them then, and they kept what is drawn out of the slabs.
pub fn trees_on_card() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(TREES_ON_CARD) && crate::rec::home::trees_on() && !(crate::trees::frees() && crate::trees::simple_at_start()))
}

/// The process's, once [`start`] made it. (Asked on paths that also run while the host is being made.)
fn made() -> Option<&'static Moved> {
    MOVED.get()?.as_ref()
}

/// The pager opened its arena over `arena`: with the switch, chunks placed in it are moved from now on.
pub(super) fn start(arena: Range<u64>) -> Option<&'static Moved> {
    let m = MOVED.get_or_init(|| {
        if !larp_core::switch::on(STREAM_ON_CARD) {
            return None;
        }
        if let Some(why) = WHY_RAM.get() {
            tracing::error!(why, "lgx mem: streamed chunks stay in RAM ({STREAM_ON_CARD})");
            return None;
        }
        let host = crate::host::vk()?;
        let dev = host.dev.clone();
        let make = || -> lgx_vk::Result<Moved> {
            // Both are kept to the end of the process, as this is.
            let ring = std::mem::ManuallyDrop::new(lgx_vk::HostBuffer::new(&dev, card_store::RING, vk::BufferUsageFlags::TRANSFER_SRC, false)?);
            let back = if larp_core::switch::on(DRIFT) { Some(card_store::read_back(&dev, card_store::BACK)?) } else { None };
            let memory: &'static lgx_vk::mem::TitleMemory = &host.memory;
            Ok(Moved::new(Box::new(memory), Ring::new(ring.buffer, ring.ptr, card_store::RING), back, arena.clone(), larp_core::switch::on(STREAM_ALL)).keeping(larp_core::switch::on(KEEP_PAGES)).paged(larp_core::switch::on(CHUNK_PAGES)).retrying(larp_core::switch::on(CHUNK_RETRY)).with_trees(trees_on_card()))
        };
        match make() {
            Ok(m) => Some(m),
            Err(e) => {
                tracing::error!(error = %e, "lgx mem: streamed chunks stay in RAM ({STREAM_ON_CARD})");
                None
            }
        }
    });
    let m = m.as_ref()?;
    static WORKER: OnceLock<()> = OnceLock::new();
    WORKER.get_or_init(|| {
        tracing::info!(drift = m.drift, by_page = larp_core::switch::on(CHUNK_PAGES), tried_again = m.drawn.is_some(), "lgx mem: placed chunks of known kinds go to card memory ({STREAM_ON_CARD})");
        let dev: Arc<lgx_vk::Device> = match crate::host::vk() {
            Some(h) => h.dev.clone(),
            None => return,
        };
        if let Err(e) = std::thread::Builder::new().name("lgx card store".into()).spawn(move || m.run(&dev)) {
            tracing::error!(error = %e, "lgx mem: the card store's thread did not start; streamed chunks stay in RAM");
        }
    });
    Some(m)
}

/// Physical chunks placed by `by`.
pub fn placed(ranges: &[Range<u64>], by: Placer) {
    if let Some(m) = made() {
        ranges.iter().for_each(|r| m.place(r.clone(), by));
    }
}

/// The title released the chunks `ranges`. (What it had from the pager comes back through [`Moved::released`].)
pub fn slab_released(ranges: &[Range<u64>]) {
    if let Some(m) = made().filter(|m| m.all && m.drift) {
        ranges.iter().filter(|r| r.end - r.start <= SLAB_CHUNK).for_each(|r| m.in_a_slab(r.start));
    }
}

/// Whether chunks of less than a page and of one page may be moved too.
pub(super) fn small_too(m: &Moved) -> bool {
    m.all
}

/// Whether the page of `at` shows card memory.
pub fn holds(at: u64) -> bool {
    made().is_some_and(|m| over(&mut lock(&m.book).chunks, at, at + 1).next().is_some_and(|(_, c)| c.shown))
}

/// A draw's index or vertex buffer lies at `at`: its chunk is among the first to be tried again.
pub fn drawn(at: u64) {
    if let Some(m) = made() {
        m.saw(at);
    }
}

/// Of a page in the pager's arena that shows RAM: why, and who placed the chunk there.
pub fn left_at(page: u64) -> Option<String> {
    let m = made().filter(|m| m.near(page, 1))?;
    let b = lock(&m.book);
    let (_, &InRam { len, why, by: Placer { caller, .. }, .. }) = b.in_ram.range(..page + PAGE).next_back().filter(|(s, r)| **s + r.len > page)?;
    Some(format!("streamed, {} (title+{caller:#x}{})", REASONS[why as usize], if len < PAGE { ", small" } else { "" }))
}

/// The title's CPU wrote `[at, at + len)`.
pub fn written(at: u64, len: u64) {
    if let Some(m) = made() {
        m.written(at, len);
    }
}

/// Records the copies due, in front of a submission: the `copies` of `lgx_vk::mem::TitleMemory::record_due`, which has the
/// barriers around it. Whether the command buffer has to be sent. What is recorded and not told of with [`sent`] is
/// recorded again by the next call.
pub fn record(d: &ash::Device, cb: vk::CommandBuffer) -> bool {
    let Some(steps) = made().and_then(Moved::take) else { return false };
    let bytes: u64 = steps.iter().map(|s| if let Step::Copy { len, .. } = s { *len } else { 0 }).sum();
    add(Counter::ChunkCopyKib, bytes >> 10);
    crate::rec::trail::note_other(cb, "streamed chunks (steps, bytes)", steps.len() as u64, bytes);
    // SAFETY: `cb` is recording outside a pass (the prologue's); slabs, rings and the arena's imports outlive its run.
    unsafe { card_store::record(d, cb, &steps) };
    true
}

/// What [`record`] recorded last was submitted on `lane` at `point`.
pub fn sent(lane: usize, point: u64) {
    let Some(m) = made() else { return };
    if let Some(batch) = m.batch_sent() {
        super::retire::retire_on(lane, point, super::retire::Thing::Run(Box::new(move |_| m.done(batch))));
    }
}

/// Whether copies wait for a submission.
pub fn due() -> bool {
    made().is_some_and(|m| lock(&m.book).store.due())
}

/// The binds queued for the last submissions were refused by the driver: nothing more is moved.
pub fn binds_refused() {
    if let Some(m) = made() {
        lock(&m.book).store.bind_failed();
        tracing::error!("lgx mem: page binds refused; no more chunks go to card memory");
    }
}

/// Bytes free in the slabs of streamed chunks.
pub fn free_on_card() -> u64 {
    made().map_or(0, |m| lock(&m.book).store.free_bytes())
}

/// The report's line, every 30 s, and what is alive, every other time.
pub fn report() {
    static TIMES: AtomicU64 = AtomicU64::new(0);
    if let Some(m) = made() {
        m.report();
        if TIMES.fetch_add(1, Ordering::Relaxed) % 2 == 1 {
            m.report_alive();
        }
    }
}

#[cfg(test)]
mod tests;
