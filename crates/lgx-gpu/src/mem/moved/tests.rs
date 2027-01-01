//! Tests of [`Moved`] with the real pager: a model of the card (no card), and the card itself (skipped without
//! `LGX_STREAM_ON_CARD=1` or without a card).

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::AtomicBool;

use ash::vk::Handle;
use lgx_vk::card_store::{GRANT, Slab};

use super::*;
use crate::mem::receivers::{Pager, Stand};

const ARENA: u64 = 160 * PAGE;
/// The title's RAM is this many bytes a buffer: chunks lie across two.
const PIECE: u64 = 48 * PAGE;
/// Handles of the model's buffers: the rings, the pieces of RAM from 10, the slabs from 1000.
const RING: u64 = 1;
const BACK: u64 = 2;
const PIECES: u64 = 10;
const SLABS: u64 = 1000;

fn zeroed(len: u64) -> *mut u8 {
    let layout = std::alloc::Layout::from_size_align(len as usize, GRANT as usize).unwrap();
    // SAFETY: a layout of some bytes; kept to the end of the process.
    let p = unsafe { std::alloc::alloc_zeroed(layout) };
    assert!(!p.is_null());
    p
}

/// A page and the card memory it is to show, or RAM.
type Bind = (u64, Option<(u64, u64)>);

/// The page table as asked for. Like the real one, a bind is only queued.
struct Asked {
    base: u64,
    binds: Mutex<Vec<Bind>>,
    /// The next bind is refused.
    refuse: AtomicBool,
}

impl View for Arc<Asked> {
    fn source(&self, at: u64) -> Option<(vk::Buffer, u64, u64)> {
        let offset = at.checked_sub(self.base).filter(|&o| o < ARENA)?;
        Some((vk::Buffer::from_raw(PIECES + offset / PIECE), offset % PIECE, PIECE - offset % PIECE))
    }
    fn show_card(&self, pages: &[CardPages]) -> lgx_vk::Result<()> {
        if self.refuse.swap(false, Ordering::Relaxed) {
            return Err(lgx_vk::Error::NoMemoryType);
        }
        let mut binds = lock(&self.binds);
        for p in pages {
            assert!(p.at.is_multiple_of(PAGE) && p.len.is_multiple_of(PAGE) && p.offset.is_multiple_of(PAGE));
            binds.extend((0..p.len / PAGE).map(|k| ((p.at - self.base) / PAGE + k, Some((p.memory.as_raw(), p.offset + k * PAGE)))));
        }
        Ok(())
    }
    fn show_ram(&self, ranges: &[(u64, u64)]) -> lgx_vk::Result<()> {
        lock(&self.binds).extend(ranges.iter().flat_map(|&(at, len)| (0..len / PAGE).map(move |k| ((at - self.base) / PAGE + k, None))));
        Ok(())
    }
}

/// What a title submission reads of a chunk: its address, its number, and the word of each 4 KiB when it was submitted.
type Read = (u64, u32, Vec<u32>);

/// One submission on the card's queue.
struct Sent {
    binds: Vec<Bind>,
    steps: Vec<Step>,
    batch: Option<u64>,
    reads: Vec<Read>,
}

/// The title, its queue and the card.
struct World {
    base: u64,
    m: &'static Moved,
    pager: Pager,
    asked: Arc<Asked>,
    memory: HashMap<u64, *mut u8>,
    pages: Vec<Option<(u64, u64)>>,
    /// Live chunks: address -> (bytes, number).
    live: BTreeMap<u64, (u64, u32)>,
    /// Chunks that are loaded and not placed yet.
    loading: Vec<(u64, u64, u32)>,
    /// Slabs the title cuts chunks out of itself: address and bytes.
    slabs: Vec<(u64, u64)>,
    /// Which of the live chunks are ray-tracing structures: written again and not told of.
    trees: BTreeSet<u64>,
    /// Bytes of the store taken by a range far from the arena.
    filled: u64,
    card: std::collections::VecDeque<Sent>,
    held: Vec<Vec<Read>>,
    since: Option<Instant>,
    /// Held submissions that have gone.
    left: u64,
    submitted: u64,
    done: u64,
    stamp: u32,
    chunks: u32,
}

/// How the store is set up, and what else happens in [`any_order`].
#[derive(Clone, Copy, Debug, Default)]
struct Way {
    paged: bool,
    /// Chunks refused for room are tried again.
    retry: bool,
    /// By a thread beside the title's and the card's.
    beside: bool,
    /// Pages of card memory there are for the arena's 160 (0: more than it needs).
    room: u64,
    trees: bool,
    /// And go to the card.
    on_card: bool,
    /// Slabs are emptied into the others now and then.
    gather: bool,
}

impl World {
    fn new(drift: bool, slabs: u64, all: bool) -> World {
        World::keeping(drift, slabs, all, false)
    }

    fn keeping(drift: bool, slabs: u64, all: bool, keep: bool) -> World {
        World::made(drift, slabs, all, keep, Way::default())
    }

    /// A range far away has all card memory but for `room` pages.
    fn far(&self) -> u64 {
        self.base + (1 << 40)
    }

    fn made(drift: bool, slabs: u64, all: bool, keep: bool, way: Way) -> World {
        let base = zeroed(ARENA) as u64;
        let asked = Arc::new(Asked { base, binds: Mutex::default(), refuse: AtomicBool::new(false) });
        let (ring, back) = (zeroed(GRANT), zeroed(2 * GRANT));
        let mut memory = HashMap::from([(RING, ring), (BACK, back)]);
        memory.extend((0..ARENA.div_ceil(PIECE)).map(|k| (PIECES + k, (base + k * PIECE) as *mut u8)));
        // (A small ring, so that it is full now and then.)
        let ring = Ring::new(vk::Buffer::from_raw(RING), ring, 128 << 10);
        let back = drift.then(|| Ring::new(vk::Buffer::from_raw(BACK), back, 2 * GRANT));
        let m: &'static Moved = Box::leak(Box::new(Moved::new(Box::new(asked.clone()), ring, back, base..base + ARENA, all).keeping(keep).paged(way.paged).retrying(way.retry).with_trees(way.on_card)));
        for k in 0..slabs {
            memory.insert(SLABS + k, zeroed(SLAB));
            lock(&m.book).store.add_slab(Slab::new(vk::DeviceMemory::from_raw(SLABS + k), vk::Buffer::from_raw(SLABS + k)));
        }
        let filled = if way.room == 0 { 0 } else { slabs * SLAB - way.room * PAGE };
        if filled > 0 {
            lock(&m.book).store.place(base + (1 << 40), filled, &[]).unwrap();
        }
        World {
            trees: BTreeSet::new(),
            filled,
            base,
            m,
            pager: Pager::over_moved(base, ARENA, m),
            asked,
            memory,
            pages: vec![None; (ARENA / PAGE) as usize],
            live: BTreeMap::new(),
            loading: Vec::new(),
            slabs: Vec::new(),
            card: Default::default(),
            held: Vec::new(),
            since: None,
            left: 0,
            submitted: 0,
            done: 0,
            stamp: 0,
            chunks: 0,
        }
    }

    /// The title fills `[at, at + len)` of chunk `number` with a new value; the later one is the larger.
    fn fill(&mut self, at: u64, len: u64, number: u32) {
        self.stamp += 1;
        // SAFETY: inside the arena, whole words.
        unsafe { std::slice::from_raw_parts_mut(at as *mut u32, (len / 4) as usize) }.fill((self.stamp << 8) | (number & 0xff));
    }

    fn load(&mut self, bytes: u64, family: Option<&'static str>) -> Option<u64> {
        let at = self.pager.alloc(bytes, true)?;
        self.chunks += 1;
        self.fill(at, bytes, self.chunks);
        self.m.place(at..at + bytes, Placer { caller: 0x10, family, textures: family.is_none(), trees: false });
        self.live.insert(at, (bytes, self.chunks));
        Some(at)
    }

    /// Half of a chunk is there; the rest comes with [`World::arrive`].
    fn begin(&mut self, bytes: u64) {
        if let Some(at) = self.pager.alloc(bytes, true) {
            self.chunks += 1;
            self.fill(at, bytes / 8 * 4, self.chunks);
            self.loading.push((at, bytes, self.chunks));
        }
    }

    /// Places a chunk of 4 KiB in a slab; one that was there before is written over, which the title does only when the
    /// card is past it. (`place`: where in the slab.)
    fn cut(&mut self, slab: (u64, u64), place: u64) {
        let at = slab.0 + place % (slab.1 / 4096) * 4096;
        if self.live.contains_key(&at) && !(self.card.is_empty() && self.held.is_empty()) {
            return;
        }
        self.chunks += 1;
        self.fill(at, 4096, self.chunks);
        self.m.place(at..at + 4096, Placer { caller: 0x20, family: None, textures: false, trees: false });
        self.live.insert(at, (4096, self.chunks));
        self.trees.remove(&at);
    }

    /// The same for a ray-tracing structure.
    fn cut_tree(&mut self, slab: (u64, u64), place: u64) {
        let at = slab.0 + place % (slab.1 / 4096) * 4096;
        if self.live.contains_key(&at) && !(self.card.is_empty() && self.held.is_empty()) {
            return;
        }
        self.chunks += 1;
        self.fill(at, 4096, self.chunks);
        self.m.place(at..at + 4096, Placer { caller: 0x30, trees: true, ..Default::default() });
        self.live.insert(at, (4096, self.chunks));
        // (Those on the card: what changes them is told of, as the unpacking is.)
        if !self.m.trees {
            self.trees.insert(at);
        }
    }

    /// The title gives the pager a slab back with all that is in it.
    fn free_slab(&mut self, k: usize) {
        let (at, bytes) = self.slabs.swap_remove(k);
        self.live.retain(|&a, _| a < at || a >= at + bytes);
        self.trees.retain(|&a| a < at || a >= at + bytes);
        let done = self.done;
        self.pager.free_at(at, bytes, true, &self.stands(), &mut |_| done);
    }

    fn arrive(&mut self) {
        if !self.loading.is_empty() {
            let (at, bytes, number) = self.loading.remove(0);
            self.fill(at, bytes, number);
            self.m.place(at..at + bytes, Placer { caller: 0x10, family: Some("test"), textures: false, trees: false });
            self.live.insert(at, (bytes, number));
        }
    }

    fn stands(&self) -> [Stand; 1] {
        [Stand { queue: 0, point: self.submitted, held: (!self.held.is_empty()).then_some(self.left + self.held.len() as u64), left: self.left }]
    }

    fn free(&mut self, at: u64) {
        let (bytes, _) = self.live.remove(&at).unwrap();
        let done = self.done;
        self.pager.free_at(at, bytes, true, &self.stands(), &mut |_| done);
    }

    fn reads(&self) -> Vec<Read> {
        self.live.iter().map(|(&at, &(bytes, number))| (at, number, (0..bytes / 4096).map(|k| Self::word((at + k * 4096) as *const u8)).collect())).collect()
    }

    fn word(p: *const u8) -> u32 {
        // SAFETY: callers name words of the model's memory.
        unsafe { p.cast::<u32>().read() }
    }

    /// The title submits work that reads every live chunk.
    fn submit(&mut self) {
        let reads = self.reads();
        if self.since.is_some() {
            self.held.push(reads);
        } else {
            self.send(reads);
        }
    }

    /// The prologue is recorded, the binds are made, and the work goes to the card.
    fn send(&mut self, reads: Vec<Read>) {
        let steps = self.m.take();
        let binds = std::mem::take(&mut *lock(&self.asked.binds));
        let batch = steps.is_some().then(|| self.m.batch_sent().unwrap());
        self.submitted += 1;
        self.card.push_back(Sent { binds, steps: steps.unwrap_or_default(), batch, reads });
    }

    fn unhold(&mut self) {
        self.since = None;
        while !self.held.is_empty() {
            self.let_one_go();
        }
    }

    /// The first held submission goes; the rest stay held.
    fn let_one_go(&mut self) {
        if !self.held.is_empty() {
            let reads = self.held.remove(0);
            self.send(reads);
            self.left += 1;
        }
    }

    /// What the card reads at title address `at`.
    fn seen(&self, at: u64) -> u32 {
        let offset = at - self.base;
        match self.pages[(offset / PAGE) as usize] {
            Some((slab, o)) => Self::word(self.memory[&slab].wrapping_add((o + offset % PAGE) as usize)),
            None => Self::word(at as *const u8),
        }
    }

    /// The card runs its oldest submission.
    fn run_one(&mut self) {
        let Some(s) = self.card.pop_front() else { return };
        for (page, to) in s.binds {
            self.pages[page as usize] = to;
        }
        // Copies with no barrier between them may run in any order: backwards here.
        for group in s.steps.split(|s| !matches!(s, Step::Copy { .. })) {
            for step in group.iter().rev() {
                let Step::Copy { src, src_offset, dst, dst_offset, len } = *step else { unreachable!() };
                let (from, to) = (self.memory[&src.as_raw()].wrapping_add(src_offset as usize), self.memory[&dst.as_raw()].wrapping_add(dst_offset as usize));
                // SAFETY: inside the model's buffers, which do not overlap.
                unsafe { std::ptr::copy_nonoverlapping(from, to, len as usize) };
            }
        }
        for (at, number, words) in s.reads {
            for (k, was) in words.into_iter().enumerate() {
                let seen = self.seen(at + 4096 * k as u64);
                assert_eq!(seen & 0xff, number & 0xff, "chunk {number} at {at:#x}, block {k}: another chunk's bytes");
                assert!(seen >= was, "chunk {number} at {at:#x}, block {k}: {seen:#x}, older than {was:#x} when the work was submitted");
            }
        }
        self.done += 1;
        if let Some(b) = s.batch {
            self.m.done(b);
        }
        self.m.compare_ready();
    }

    /// The slab that was to be emptied goes once it is, and a new one with other bytes comes: whoever still reads or
    /// writes the old one is found out.
    fn renew_emptied(&mut self) {
        let gone = lock(&self.m.book).store.take_empty(usize::MAX);
        for slab in gone {
            // SAFETY: the model's slab, of this size.
            unsafe { std::ptr::write_bytes(self.memory[&slab.memory.as_raw()], 0, SLAB as usize) };
            let mut b = lock(&self.m.book);
            b.store.add_slab(Slab::new(slab.memory, slab.buffer));
            b.given += 1;
        }
    }

    fn collect(&mut self) {
        let done = self.done;
        self.pager.collect_at(&self.stands(), &mut |_| done);
    }

    /// Everything told of so far is on the card, and the card is idle.
    fn settle(&mut self) {
        self.unhold();
        // (A chunk's way back takes the copy to compare, the comparison and the bind.)
        for _ in 0..12 {
            self.submit();
            while !self.card.is_empty() {
                self.run_one();
            }
            self.collect();
        }
    }
}

/// A small generator (xorshift), the same numbers every run.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

/// Thousands of placements, writes, frees, holds and submissions in any order: what the card reads of a chunk is never
/// older than when the work was submitted and never another chunk's, and in the end it is what RAM holds.
fn any_order(drift: bool, seed: u64, all: bool, keep: bool) {
    any_order_in(drift, seed, all, keep, Way::default());
}

/// Ends the thread beside the test, also where the test fails.
struct Stop<'a>(&'a AtomicBool);

impl Drop for Stop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

fn any_order_in(drift: bool, seed: u64, all: bool, keep: bool, way: Way) {
    let w = World::made(drift, 2, all, keep, way);
    let (m, stop, turns) = (w.m, &AtomicBool::new(false), &AtomicU64::new(0));
    if !way.beside {
        return run_in_any_order(w, drift, seed, all, keep, way, turns);
    }
    std::thread::scope(|s| {
        s.spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                if way.gather {
                    m.gather(0);
                }
                m.retry();
                m.reveal();
                turns.fetch_add(1, Ordering::Relaxed);
                std::thread::yield_now();
            }
        });
        let _stop = Stop(stop);
        run_in_any_order(w, drift, seed, all, keep, way, turns);
    });
}

/// `turns`: how often the thread beside has tried chunks again.
fn run_in_any_order(mut w: World, drift: bool, seed: u64, all: bool, keep: bool, way: Way, turns: &AtomicU64) {
    let mut dice = Dice(seed);
    let mut refused = false;
    for step in 0..6000 {
        // (The card is some submissions behind, not ever more of them: then no chunk would come back.)
        while w.card.len() > 8 {
            w.run_one();
        }
        if keep && dice.below(50) == 0 {
            w.m.let_go(|s| s.aged(false));
        }
        if way.retry {
            // (What is alive is drawn.)
            w.live.keys().for_each(|&at| w.m.saw(at));
            // (On a busy machine too the thread beside gets its turns.)
            if way.beside && step % 20 == 0 {
                let (now, since) = (turns.load(Ordering::Relaxed), Instant::now());
                while turns.load(Ordering::Relaxed) < now + 2 {
                    assert!(since.elapsed() < Duration::from_secs(60), "the thread beside is gone");
                    std::thread::yield_now();
                }
            }
            if !way.beside && way.gather && dice.below(10) == 0 {
                let trees = |w: &World| -> Vec<u64> {
                    let b = lock(&w.m.book);
                    let on_card = |s: u64| b.shared.get(&(s & !(PAGE - 1))).is_some_and(|p| p.on_card);
                    b.small.iter().filter(|(s, c)| c.family == TREES && !c.released && on_card(**s)).map(|(&s, _)| s).collect()
                };
                let before = trees(&w);
                w.m.gather(0);
                assert_eq!(trees(&w), before, "taken out");
            }
            w.renew_emptied();
            if !way.beside && dice.below(6) == 0 {
                w.m.retry();
                w.m.reveal();
            }
        }
        match dice.below(100) {
            0..5 if all => w.begin(4096 * (1 + dice.below(15)) - 4 * dice.below(9)),
            5..9 if all => w.arrive(),
            24..29 if all => match dice.below(12) {
                0 if w.slabs.len() < 6 => {
                    let bytes = [8 * 4096, PAGE, 2 * PAGE][dice.below(3) as usize];
                    w.slabs.extend(w.pager.alloc(bytes, true).map(|at| (at, bytes)));
                }
                1 if !w.slabs.is_empty() => {
                    let k = dice.below(w.slabs.len() as u64) as usize;
                    w.free_slab(k);
                }
                _ if !w.slabs.is_empty() => {
                    let slab = w.slabs[dice.below(w.slabs.len() as u64) as usize];
                    if way.trees && dice.below(4) == 0 {
                        w.cut_tree(slab, dice.below(64));
                    } else {
                        w.cut(slab, dice.below(64));
                    }
                }
                _ => {}
            },
            0..12 => {
                let bytes = PAGE + 4 * (1 + dice.below(20 * PAGE / 4 - 1));
                // One bind is refused, half way.
                if step > 3000 && !refused {
                    refused = true;
                    w.asked.refuse.store(true, Ordering::Relaxed);
                }
                let family = (dice.below(8) != 0).then_some("test");
                w.load(bytes, family);
            }
            12..24 => {
                let one = w.live.iter().nth(dice.below(w.live.len().max(1) as u64) as usize).map(|(&at, _)| at);
                if let Some(at) = one.filter(|&at| !w.slabs.iter().any(|s| (s.0..s.0 + s.1).contains(&at))) {
                    w.free(at);
                }
            }
            24..55 => {
                if let Some((&at, &(bytes, number))) = w.live.iter().nth(dice.below(w.live.len().max(1) as u64) as usize) {
                    let most = if dice.below(10) == 0 { bytes } else { 3 * 4096 };
                    let from = 4 * dice.below(bytes / 4);
                    let len = (4 * (1 + dice.below(most / 4))).min(bytes - from) & !3;
                    if len > 0 {
                        w.fill(at + from, len, number);
                        if !w.trees.contains(&at) {
                            w.m.written(at + from, len);
                        }
                    }
                }
            }
            55..75 => w.submit(),
            // A prologue recorded and not sent.
            75..77 => drop(w.m.take()),
            77..80 if w.since.is_none() => w.since = Some(Instant::now()),
            77..82 => w.let_one_go(),
            82..84 => w.unhold(),
            84..90 => w.collect(),
            _ => w.run_one(),
        }
    }
    while !w.loading.is_empty() {
        w.arrive();
    }
    w.settle();
    for (&at, &(bytes, number)) in &w.live {
        for k in 0..bytes / 4096 {
            assert_eq!(w.seen(at + k * 4096), World::word((at + k * 4096) as *const u8), "chunk {number} at {at:#x}, block {k}");
        }
    }
    {
        let b = lock(&w.m.book);
        assert!(b.moved["test"].0 > if way.room > 0 { 20 } else { 100 }, "{:?} moved", b.moved);
        assert!(b.left[if all { Left::Textures } else { Left::Family } as usize].0 > if all { 3 } else { 10 });
        assert!(way.room > 0 || way.gather || (b.store.counts().ram_bytes > 0 && b.shared.values().any(|p| p.on_card && p.chunks > 1)) == all);
        assert!(way.retry || b.left[Left::Bind as usize].0 == 1);
        assert!(b.store.counts().unusable > 0);
        assert!(way.room == 0 || b.left[Left::Room as usize].0 > 20, "{:?} left", b.left);
        // (By blocks of [`GRANT`], of which there are two here, room hardly comes free for a chunk that was refused:
        // `a_refused_chunk_gets_to_the_card_later` has that.)
        assert!(if way.retry { !way.paged || b.retried.0 > 5 } else { b.retried.0 == 0 }, "{:?} tried again, seed {seed:#x}, {way:?}, left {:?}", b.retried, b.left);
        assert_eq!(b.left[Left::Trees as usize].0 > 5, way.trees && !way.on_card);
        assert_eq!(b.moved.get(TREES).is_some_and(|t| t.0 > 5), way.on_card, "{:?} moved", b.moved);
        // (A slab with a ray-tracing structure in it stays.)
        let (gathered, given) = if way.on_card { (20, 3) } else { (50, 20) };
        assert_eq!((b.gathered.0 > gathered, b.given > given), (way.gather, way.gather), "{:?} gathered, {} slabs given back", b.gathered, b.given);
        assert!(b.store.counts().ring_bytes > 0 && b.store.counts().unsent > 0);
        assert_eq!(b.drifts, 0);
        assert_eq!(b.compared > 0, drift);
        assert_eq!((b.kept > 100, b.let_go > 100), (keep, keep), "{} kept, {} let go", b.kept, b.let_go);
    }
    // All given back: every page shows RAM and every grant is free, but for those that failed a bind.
    while !w.slabs.is_empty() {
        w.free_slab(0);
    }
    while let Some((&at, _)) = w.live.first_key_value() {
        w.free(at);
    }
    w.settle();
    w.m.let_go(|s| s.aged(true));
    if w.filled > 0 {
        lock(&w.m.book).store.unplace(w.far(), w.filled);
    }
    w.settle();
    if way.gather {
        w.renew_emptied();
    }
    assert_eq!((w.pager.usage().free, w.pager.usage().retired), (ARENA, 0));
    assert!(w.pages.iter().all(Option::is_none));
    let b = lock(&w.m.book);
    assert_eq!((b.live, b.chunks.len()), (Tally::default(), 0));
    assert_eq!((b.small.len(), b.shared.len(), b.in_ram.len()), (0, 0, 0));
    assert_eq!(b.store.free_bytes(), 2 * SLAB - b.store.counts().unusable * if way.paged { PAGE } else { GRANT });
}

#[test]
fn the_card_reads_what_the_title_wrote_in_any_order() {
    for seed in 1..=3 {
        any_order(false, seed * 0x9E37_79B9, false, false);
    }
}

#[test]
fn so_it_does_with_small_chunks_that_share_pages() {
    std::thread::scope(|s| {
        for seed in 1..=6 {
            s.spawn(move || any_order(seed % 2 == 0, seed * 0x9E37_79B9, true, false));
        }
    });
}

/// With card memory by the page, and with ray-tracing structures among the small chunks.
#[test]
fn so_it_does_by_the_page_and_with_ray_trees() {
    std::thread::scope(|s| {
        for seed in 1..=8 {
            let way = Way { paged: seed % 4 != 0, trees: seed > 2, ..Default::default() };
            s.spawn(move || any_order_in(seed % 2 == 0, seed * 0x9E37_79B9, true, seed > 6, way));
        }
    });
}

/// With ray-tracing structures on the card too ([`TREES_ON_CARD`]).
#[test]
fn so_it_does_with_ray_trees_on_the_card() {
    std::thread::scope(|s| {
        for seed in 1..=8 {
            let way = Way { paged: seed % 4 != 0, trees: true, on_card: true, retry: seed > 4, room: if seed > 4 { 64 } else { 0 }, ..Default::default() };
            s.spawn(move || any_order_in(seed % 2 == 0, seed * 0x9E37_79B9, true, seed == 3, way));
        }
    });
}

/// One that found no room is not tried again, alone or in a page with others: the card may unpack it meanwhile.
#[test]
fn ray_trees_change_places_once_at_most() {
    for bytes in [3 * PAGE, 4096] {
        for room in [true, false] {
            let way = Way { paged: true, retry: true, on_card: true, room: 32, ..Default::default() };
            let mut w = World::made(false, 1, true, false, way);
            let first = if room { 8 } else { 32 } * PAGE;
            let first = w.load(first, Some("test")).unwrap();
            let at = w.pager.alloc(bytes, true).unwrap();
            w.fill(at, bytes, 1);
            w.m.place(at..at + bytes, Placer { caller: 0x30, trees: true, ..Default::default() });
            if bytes == 4096 {
                w.fill(at + 4096, 4096, 2);
                w.m.place(at + 4096..at + 8192, Placer { caller: 0x20, ..Default::default() });
            }
            w.settle();
            assert_eq!(lock(&w.m.book).chunks.contains_key(&at), room);
            w.free(first);
            w.settle();
            w.m.saw(at);
            w.m.retry();
            assert_eq!(lock(&w.m.book).chunks.contains_key(&at), room, "tried again");
        }
    }
}

/// With too little card memory, where refused chunks are tried again while the card reads them.
#[test]
fn so_it_does_where_chunks_are_tried_again() {
    std::thread::scope(|s| {
        for seed in 1..=8 {
            let way = Way { paged: seed % 4 != 0, retry: true, beside: seed > 4, room: 64, trees: seed % 3 == 0, ..Default::default() };
            s.spawn(move || any_order_in(seed % 2 == 0, seed * 0x9E37_79B9, true, false, way));
        }
    });
}

/// Where slabs are emptied into the others while the card reads what lies in them.
#[test]
fn so_it_does_where_slabs_are_emptied() {
    std::thread::scope(|s| {
        for seed in 1..=24 {
            let way = Way { paged: true, retry: true, beside: seed > 12, trees: seed % 3 == 0, on_card: seed % 6 == 0, gather: true, ..Default::default() };
            s.spawn(move || any_order_in(false, seed * 0x9E37_79B9, seed != 1, false, way));
        }
    });
}

#[test]
fn a_nearly_full_card_is_told_from_one_with_room() {
    let budget = 7000 << 20;
    let at = |left: u64| stands(budget - (256 << 20) - (left << 20), budget, 256 << 20);
    assert_eq!([600, 512, 511, 256, 255, 0].map(at), [Stands::Wide, Stands::Wide, Stands::Between, Stands::Between, Stands::Narrow, Stands::Narrow]);
    assert_eq!(stands(budget + 1, budget, 0), Stands::Narrow);
}

/// A chunk refused for room gets to the card once another went, and is read from RAM until its copy is there. One that
/// goes while its copy is under way is never shown.
#[test]
fn a_refused_chunk_gets_to_the_card_later() {
    for paged in [false, true] {
        let mut w = World::made(false, 1, false, false, Way { paged, retry: true, room: 32, ..Default::default() });
        let on_card = |w: &World, at: u64| w.pages[((at - w.base) / PAGE) as usize].is_some();
        let a = w.load(32 * PAGE, Some("test")).unwrap();
        // (A kind not known to be final is not tried again.)
        let [b, other] = [Some("test"), None].map(|f| w.load(32 * PAGE, f).unwrap());
        w.settle();
        assert!(on_card(&w, a) && !on_card(&w, b));
        w.m.retry();
        assert_eq!(lock(&w.m.book).chunks.len(), 1, "no room yet");
        w.free(a);
        w.settle();
        w.m.retry();
        assert_eq!(lock(&w.m.book).chunks.len(), 0, "no draw named it, and little is free");
        w.m.saw(b);
        w.m.retry();
        assert!(lock(&w.m.book).chunks.contains_key(&b));
        w.submit();
        w.m.reveal();
        assert!(lock(&w.asked.binds).is_empty(), "its copy is not made");
        let number = w.live[&b].1;
        w.fill(b + PAGE, 64, number);
        w.m.written(b + PAGE, 64);
        w.run_one();
        w.m.reveal();
        assert!(!lock(&w.asked.binds).is_empty());
        w.settle();
        assert!(on_card(&w, b) && !on_card(&w, other));
        assert!((0..32 * PAGE / 4096).all(|k| w.seen(b + k * 4096) == World::word((b + k * 4096) as *const u8)));
        {
            let book = lock(&w.m.book);
            assert_eq!((book.retried, book.live), (Tally(1, 32 * PAGE), Tally(1, 32 * PAGE)));
            assert!(!book.in_ram.contains_key(&b));
        }
        let c = w.load(32 * PAGE, Some("test")).unwrap();
        w.free(b);
        w.settle();
        w.m.saw(c);
        w.m.retry();
        w.submit();
        w.free(c);
        w.settle();
        w.m.reveal();
        w.settle();
        assert!(w.pages.iter().all(Option::is_none));
        let book = lock(&w.m.book);
        assert_eq!((book.chunks.len(), book.live, book.retried.0, book.store.free_bytes()), (0, Tally::default(), 1, 32 * PAGE));
    }
}

/// So does a page of small chunks, whole, with what is placed in it while its copy is under way; one with a ray-tracing
/// structure in it does not.
#[test]
fn a_refused_page_of_small_chunks_gets_to_the_card_later() {
    for (paged, tree) in [(false, false), (true, false), (true, true)] {
        let mut w = World::made(false, 1, true, false, Way { paged, retry: true, room: 32, ..Default::default() });
        let a = w.load(32 * PAGE, Some("test")).unwrap();
        w.settle();
        let page = w.pager.alloc(PAGE, true).unwrap();
        w.slabs.push((page, PAGE));
        let on_card = |w: &World| w.pages[((page - w.base) / PAGE) as usize].is_some();
        let put = |w: &mut World, k: u64, trees: bool| {
            w.fill(page + k * 4096, 4096, 7 + k as u32);
            w.m.place(page + k * 4096..page + (k + 1) * 4096, Placer { caller: 0x20, trees, ..Default::default() });
        };
        put(&mut w, 0, false);
        put(&mut w, 1, tree);
        w.settle();
        assert!(!on_card(&w));
        w.free(a);
        w.settle();
        w.m.saw(page);
        w.m.retry();
        assert_eq!(lock(&w.m.book).chunks.contains_key(&page), !tree);
        put(&mut w, 2, false);
        w.submit();
        w.run_one();
        w.m.reveal();
        w.settle();
        assert_eq!(on_card(&w), !tree);
        put(&mut w, 3, false);
        w.settle();
        assert!((0..4).all(|k| w.seen(page + k * 4096) == World::word((page + k * 4096) as *const u8)));
        w.free_slab(0);
        w.settle();
        let b = lock(&w.m.book);
        assert_eq!((b.chunks.len(), b.shared.len(), b.small.len(), b.in_ram.len(), b.live), (0, 0, 0, 0, Tally::default()));
        assert_eq!(b.store.free_bytes(), 32 * PAGE);
    }
}

/// A ray-tracing structure placed in a page the card has: the page shows RAM again, for good, and what lies around it
/// stays on the card.
#[test]
fn a_ray_tree_takes_its_page_off_the_card() {
    for paged in [false, true] {
        let mut w = World::made(false, 1, true, false, Way { paged, ..Default::default() });
        let shown = |w: &World, at: u64| (0..3).map(|k| w.pages[((at - w.base) / PAGE + k) as usize].is_some()).collect::<Vec<_>>();
        let trees = Placer { caller: 0x30, trees: true, ..Default::default() };
        let at = w.pager.alloc(3 * PAGE, true).unwrap();
        w.slabs.push((at, 3 * PAGE));
        w.fill(at, 3 * PAGE, 1);
        w.m.place(at..at + 3 * PAGE, Placer { caller: 0x10, family: Some("test"), ..Default::default() });
        w.settle();
        assert_eq!(shown(&w, at), [true; 3]);
        let tree = at + PAGE + 0x2000;
        w.fill(tree, 4096, 2);
        w.m.place(tree..tree + 4096, trees);
        w.settle();
        assert_eq!(shown(&w, at), [true, false, true]);
        // Not told of.
        w.fill(tree, 4096, 3);
        assert_eq!(w.seen(tree), World::word(tree as *const u8));
        // Another in its page stays with it; its neighbours still get what is written to them.
        let small = Placer { caller: 0x20, ..Default::default() };
        for k in [PAGE + 0x4000, 2 * PAGE + 0x1000] {
            w.fill(at + k, 4096, 4);
            w.m.place(at + k..at + k + 4096, small);
        }
        w.fill(at, 64, 5);
        w.m.written(at, 64);
        w.settle();
        assert_eq!(shown(&w, at), [true, false, true]);
        assert!((0..3 * PAGE / 4096).all(|k| w.seen(at + k * 4096) == World::word((at + k * 4096) as *const u8)));
        w.free_slab(0);
        w.settle();
        // In a page of small chunks, which the first of them took to the card.
        let page = w.pager.alloc(PAGE, true).unwrap();
        w.slabs.push((page, PAGE));
        for (k, by) in [(0, small), (1, small), (2, trees), (3, small)] {
            w.fill(page + k * 4096, 4096, 6);
            w.m.place(page + k * 4096..page + (k + 1) * 4096, by);
            w.settle();
            assert_eq!(w.pages[((page - w.base) / PAGE) as usize].is_some(), k < 2);
        }
        w.free_slab(0);
        w.settle();
        let b = lock(&w.m.book);
        assert_eq!((b.chunks.len(), b.shared.len(), b.small.len(), b.in_ram.len(), b.live), (0, 0, 0, 0, Tally::default()));
        assert_eq!(b.store.free_bytes(), SLAB);
    }
}

/// With pages that stay on the card between two chunks ([`KEEP_PAGES`]).
#[test]
fn so_it_does_where_pages_are_kept() {
    std::thread::scope(|s| {
        for seed in 1..=8 {
            s.spawn(move || any_order(seed % 2 == 0, seed * 0x9E37_79B9, seed > 3, true));
        }
    });
}

/// A chunk placed where one was takes a copy and no change of pages; for the CPU, and for what stays in RAM, the pages
/// show RAM again.
#[test]
fn a_chunk_on_kept_pages_changes_none() {
    let mut w = World::keeping(false, 1, false, true);
    let changes = |w: &World| lock(&w.asked.binds).len();
    let at = w.load(3 * PAGE, Some("test")).unwrap();
    w.settle();
    w.free(at);
    w.settle();
    assert!(w.pages.iter().any(Option::is_some), "kept");
    assert_eq!(w.load(3 * PAGE, Some("test")), Some(at));
    assert_eq!(changes(&w), 0);
    w.settle();
    w.free(at);
    w.settle();
    assert_eq!(w.load(3 * PAGE, None), Some(at), "a kind that stays");
    assert_eq!(changes(&w), 3);
    w.settle();
    assert!(w.pages.iter().all(Option::is_none));
}

#[test]
fn so_it_does_while_its_copies_are_compared() {
    any_order(true, 0x1234_5678_9ABC, false, false);
}

/// The comparison finds a write nobody told of, once, and names its kind.
#[test]
fn a_write_not_told_is_found() {
    let mut w = World::new(true, 1, false);
    let at = w.load(3 * PAGE, Some("test")).unwrap();
    w.settle();
    w.fill(at + 2 * PAGE + 8, 16, 1);
    w.free(at);
    assert_eq!(w.pager.usage().retired, 1, "kept until it is compared");
    w.settle();
    assert_eq!(w.pager.usage().retired, 0);
    let b = lock(&w.m.book);
    assert_eq!((b.compared, b.drifts, b.drift.get("test")), (1, 1, Some(&1)));
}

/// The same of a small chunk, whose page others share: only its own bytes are compared.
#[test]
fn a_write_not_told_into_a_small_chunk_is_found() {
    let mut w = World::new(true, 1, true);
    let seen = |w: &World| {
        let b = lock(&w.m.book);
        (b.compared, b.drifts)
    };
    let [a, b] = [0x3000, 0x5000].map(|n| w.load(n, Some("test")).unwrap());
    assert_eq!(a / PAGE, b / PAGE);
    w.settle();
    assert_eq!(lock(&w.m.book).shared[&(a & !(PAGE - 1))].chunks, 2);
    w.free(a);
    w.settle();
    assert_eq!(seen(&w), (1, 0));
    assert!(w.pages.iter().any(Option::is_some), "the other chunk's page stays");
    w.fill(b + 0x1000, 16, 2);
    w.free(b);
    w.settle();
    assert_eq!(seen(&w), (2, 1));
    assert!(w.pages.iter().all(Option::is_none));
}

/// Ray-tracing structures stay in RAM, whole pages of them and small ones, and what is small and shares a page with one.
#[test]
fn ray_trees_stay_in_ram() {
    let mut w = World::new(false, 1, true);
    let trees = Placer { caller: 0x30, trees: true, ..Default::default() };
    for bytes in [3 * PAGE, PAGE, 4096] {
        let at = w.pager.alloc(bytes, true).unwrap();
        w.fill(at, bytes, 1);
        w.m.place(at..at + bytes, trees);
        if bytes == 4096 {
            w.fill(at + 4096, 4096, 2);
            w.m.place(at + 4096..at + 8192, Placer { caller: 0x20, ..Default::default() });
        }
    }
    let b = lock(&w.m.book);
    assert_eq!(b.left[Left::Trees as usize], Tally(3, 4 * PAGE + 4096));
    assert_eq!(b.left[Left::Room as usize], Tally(1, 4096));
    assert!(b.chunks.is_empty() && lock(&w.asked.binds).is_empty());
}

/// What is not whole pages of a known kind stays in RAM, and is counted.
#[test]
fn what_does_not_qualify_stays_in_ram() {
    let mut w = World::new(false, 1, false);
    w.load(PAGE, Some("test")).unwrap();
    w.load(3 * PAGE, None).unwrap();
    w.m.place(0x1000..0x1000 + 3 * PAGE, Placer { caller: 0x20, family: Some("test"), textures: false, trees: false });
    lock(&w.m.book).store.bind_failed();
    w.load(3 * PAGE, Some("test")).unwrap();
    let b = lock(&w.m.book);
    let left = |why: Left| b.left[why as usize];
    assert_eq!((left(Left::Small), left(Left::Family)), (Tally(1, PAGE), Tally(1, 3 * PAGE)));
    assert_eq!((left(Left::Foreign), left(Left::Stopped)), (Tally(1, 3 * PAGE), Tally(1, 3 * PAGE)));
    assert_eq!(b.callers[&0x10], Tally(2, 4 * PAGE));
    assert!(b.chunks.is_empty() && lock(&w.asked.binds).is_empty());
}

// --- On the card ------------------------------------------------------------------------------------------------------

/// The title's words at `at`, through the card's page table.
fn on_the_card(card: &crate::tex::on_card::Card, at: u64, words: usize) -> Vec<u32> {
    let len = 4 * words as u64;
    let out = lgx_vk::HostBuffer::new(&card.host.dev, len, vk::BufferUsageFlags::TRANSFER_DST, false).unwrap();
    let (buffer, offset, room) = card.host.memory.buffer_at(at).unwrap();
    assert!(room >= len);
    card.run(|cb| {
        // SAFETY: a recording command buffer; both ranges are inside their buffers.
        unsafe { card.host.dev.raw.cmd_copy_buffer(cb, buffer, out.buffer, &[vk::BufferCopy { src_offset: offset, dst_offset: 0, size: len }]) };
    });
    out.bytes().chunks_exact(4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect()
}

fn until(what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < Duration::from_secs(10), "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The pager and the queues as the game has them; `None` without the switch or a card.
fn on_card() -> Option<(crate::tex::on_card::Card, &'static Pager, &'static Moved)> {
    if !larp_core::switch::on(STREAM_ON_CARD) {
        eprintln!("skipped: {STREAM_ON_CARD} is not set");
        return None;
    }
    let card = crate::tex::on_card::Card::get()?;
    crate::obj::host().unwrap();
    static PAGER: OnceLock<Pager> = OnceLock::new();
    let pager = PAGER.get_or_init(|| Pager::open(1 << 30).unwrap());
    let m = made().expect("made with the pager");
    until("no slab was made", || lock(&m.book).store.slabs().1 > 8);
    Some((card, pager, m))
}

fn put(at: u64, words: usize, value: u32) {
    // SAFETY: the test's chunk, backed by the pager.
    unsafe { std::slice::from_raw_parts_mut(at as *mut u32, words) }.fill(value);
}

/// A placed chunk is read from card memory at its own address, a write told of gets there, and once it is given back
/// the card reads RAM at that address again.
#[test]
fn a_placed_chunk_is_read_from_card_memory() {
    let Some((card, pager, m)) = on_card() else { return };
    let words = 3 * GRANT as usize / 8;
    let bytes = 4 * words as u64 + 100;
    let at = pager.alloc(bytes, true).unwrap();
    put(at, words, 7);
    placed(std::slice::from_ref(&(at..at + bytes)), Placer { caller: 0, family: Some("test"), textures: false, trees: false });
    assert!(crate::sub::send_stream_now(), "the copy goes with the title's prologue");
    assert!(card.host.memory.on_card(at) && card.host.memory.on_card(at + bytes - 1));
    assert!(on_the_card(&card, at, words).iter().all(|&w| w == 7));
    // Not told of: only RAM has it, so what the card reads is its own memory.
    put(at + PAGE, 4, 8);
    assert_eq!(on_the_card(&card, at + PAGE, 5), [7, 7, 7, 7, 7]);
    crate::mem::written(at + PAGE, 8);
    assert!(crate::sub::send_stream_now());
    assert_eq!(on_the_card(&card, at + PAGE, 5), [8, 8, 7, 7, 7]);
    crate::mem::written(at + PAGE + 8, 8);
    crate::sub::send_stream_now();
    pager.free(at, bytes, true);
    until("the chunk never came back", || {
        crate::sub::send_stream_now();
        pager.free(pager.alloc(PAGE + 1, true).unwrap(), PAGE + 1, true);
        !lock(&m.book).chunks.contains_key(&at)
    });
    crate::sub::send_stream_now();
    assert!(!card.host.memory.on_card(at));
    put(at, 4, 9);
    assert_eq!(on_the_card(&card, at, 5), [9, 9, 9, 9, 7], "RAM at the title's address");
}

/// A chunk that found the store full is on the card once another went, byte for byte, and what is written meanwhile too.
/// Wants `LGX_CHUNK_RETRY=1` and `LGX_SLABS_MIB=16`, and goes with `LGX_CHUNK_PAGES` 0 and 1.
#[test]
fn a_refused_chunk_is_read_from_card_memory_later() {
    if !larp_core::switch::on(CHUNK_RETRY) || crate::mem::heap::slabs_most() != Some(SLAB) {
        eprintln!("skipped: {CHUNK_RETRY}=1 and {}=16 are not set", crate::mem::heap::SLABS_MIB);
        return;
    }
    let Some((card, pager, m)) = on_card() else { return };
    // (Not a whole number of 2 MiB, so that both ways of handing out memory have ends to put somewhere.)
    let bytes = 4 * GRANT - 3 * PAGE;
    let words = bytes as usize / 4;
    let value = |at: u64, k: usize| (at >> 16) as u32 ^ (k as u32).wrapping_mul(0x9E37_79B1);
    let mut placed_ones = Vec::new();
    let late = loop {
        assert!(placed_ones.len() < 16, "never full");
        let at = pager.alloc(bytes, true).unwrap();
        // SAFETY: the test's chunk, backed by the pager.
        unsafe { std::slice::from_raw_parts_mut(at as *mut u32, words) }.iter_mut().enumerate().for_each(|(k, w)| *w = value(at, k));
        placed(std::slice::from_ref(&(at..at + bytes)), Placer { caller: 0, family: Some("test"), textures: false, trees: false });
        crate::sub::send_stream_now();
        if !card.host.memory.on_card(at) {
            break at;
        }
        placed_ones.push(at);
    };
    let again = || {
        drawn(late);
        crate::sub::send_stream_now();
        pager.free(pager.alloc(PAGE + 1, true).unwrap(), PAGE + 1, true);
    };
    // (Two of them: by whole grants the late one may touch one more than another gives back.)
    placed_ones.drain(..2).for_each(|at| pager.free(at, bytes, true));
    let mut n = 0;
    until("the chunk never got to the card", || {
        // The title writes all the while.
        n += 1;
        put(late + 8 * PAGE, 4, n);
        crate::mem::written(late + 8 * PAGE, 16);
        again();
        card.host.memory.on_card(late)
    });
    // (The change of pages goes with a submission.)
    crate::mem::written(late, 4);
    assert!(crate::sub::send_stream_now());
    let step = GRANT as usize / 4;
    for from in (0..words).step_by(step) {
        let got = on_the_card(&card, late + 4 * from as u64, step.min(words - from));
        for (k, w) in got.into_iter().enumerate() {
            let k = from + k;
            let written = (8 * PAGE as usize / 4..8 * PAGE as usize / 4 + 4).contains(&k);
            assert_eq!(w, if written { n } else { value(late, k) }, "word {k}");
        }
    }
    // Not told of: the card reads its own memory.
    put(late, 1, 0x55);
    assert_eq!(on_the_card(&card, late, 1), [value(late, 0)]);
    placed_ones.push(late);
    placed_ones.iter().for_each(|&at| pager.free(at, bytes, true));
    until("the chunks never came back", || {
        again();
        placed_ones.iter().all(|at| !lock(&m.book).chunks.contains_key(at))
    });
}

/// What the card wrote into a placed chunk is in RAM once it is brought back, also where a later write told of copies the
/// bytes around it from RAM.
#[test]
fn what_the_card_wrote_comes_back_to_ram() {
    let Some((card, pager, _)) = on_card() else { return };
    let (bytes, tree) = (3 * PAGE, 0x4100u64);
    let at = pager.alloc(bytes, true).unwrap();
    put(at, bytes as usize / 4, 0x0102_0006);
    placed(std::slice::from_ref(&(at..at + bytes)), Placer { caller: 0, family: Some("test"), textures: false, trees: false });
    assert!(crate::sub::send_stream_now());
    // SAFETY: the test's chunk, backed by the pager.
    let ram = |at: u64| unsafe { (at as *const u32).read_volatile() };
    card.run(|cb| {
        let mut s = crate::rec::state::ListState::new(0);
        s.record_into(Some(cb));
        let (buffer, offset, _) = card.host.memory.buffer_at(at + tree).unwrap();
        // SAFETY: a recording command buffer; the range is inside its buffer.
        unsafe { card.host.dev.raw.cmd_fill_buffer(cb, buffer, offset, PAGE, 6) };
        crate::rec::home::bring(&mut s, std::slice::from_ref(&(at + tree..at + tree + PAGE)));
    });
    assert_eq!([0, tree - 4, tree, tree + PAGE - 4, tree + PAGE].map(|n| ram(at + n)), [0x0102_0006, 0x0102_0006, 6, 6, 0x0102_0006]);
    crate::mem::written(at, bytes);
    crate::sub::send_stream_now();
    assert_eq!(on_the_card(&card, at + tree - 4, 2), [0x0102_0006, 6]);
}

/// F4 on the real queue: a chunk freed while the graphics queue holds an operation stays in card memory until the
/// operation has run.
#[test]
fn a_held_queue_keeps_a_freed_chunk() {
    let Some((_card, pager, m)) = on_card() else { return };
    let fence = crate::obj::FenceRef::make(0).unwrap();
    let bytes = 2 * PAGE;
    let at = pager.alloc(bytes, true).unwrap();
    put(at, 16, 5);
    placed(std::slice::from_ref(&(at..at + bytes)), Placer { caller: 0, family: Some("test"), textures: false, trees: false });
    crate::sub::send_stream_now();
    crate::obj::host().unwrap().wait(0, fence.clone(), 1);
    pager.free(at, bytes, true);
    let again = || {
        crate::sub::send_stream_now();
        pager.free(pager.alloc(PAGE + 1, true).unwrap(), PAGE + 1, true);
    };
    for _ in 0..20 {
        again();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(lock(&m.book).chunks.contains_key(&at), "given back under a held operation");
    fence.reach(1);
    crate::sub::recheck_all();
    until("the chunk never came back", || {
        again();
        !lock(&m.book).chunks.contains_key(&at)
    });
}
