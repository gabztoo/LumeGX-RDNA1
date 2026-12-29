//! A title of our own in memory laid out as the table says: contexts that
//! hand out bytes, pages with their references and chains, batches; it calls
//! the detours where the title's code reaches them, with functions of its
//! own behind them. A card's memory takes what the feed is told. Each
//! script runs twice, pages whole and pages cut, and what every enqueued
//! list reads from the card must be the same bytes, and the title's.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Mutex;

use super::super::*;
use super::*;

const PAGE: usize = 0x4000;
const PAGES_IN_POOL: usize = 40;

/// The tests use the module's statics: one at a time.
static ONE: Mutex<()> = Mutex::new(());

thread_local! {
    static TITLE: RefCell<*mut Title> = const { RefCell::new(std::ptr::null_mut()) };
    /// What was told while no title runs.
    static TOLD: RefCell<Vec<(usize, usize)>> = const { RefCell::new(Vec::new()) };
}

fn title() -> &'static mut Title {
    // SAFETY: the test's title, alive while its script runs, on this thread.
    unsafe { &mut *TITLE.with_borrow(|t| *t) }
}

/// The feed: the card takes the title's bytes as they are now.
pub(super) fn told(from: usize, len: usize, _: Event) {
    if TITLE.with_borrow(|t| t.is_null()) {
        TOLD.with_borrow_mut(|t| t.push((from, from + len)));
        return;
    }
    let t = title();
    let at = from - t.pool;
    assert!(at + len <= PAGE * PAGES_IN_POOL, "outside the pool");
    // SAFETY: a range of the test's pool.
    t.card[at..at + len].copy_from_slice(unsafe { std::slice::from_raw_parts(from as *const u8, len) });
    t.sent += len;
}

/// The feed's check: the card against the title's memory.
pub(super) fn unlike(from: usize, to: usize) -> usize {
    let t = title();
    // SAFETY: a range of the test's pool.
    let now = unsafe { std::slice::from_raw_parts(from as *const u8, to - from) };
    now.iter().zip(&t.card[from - t.pool..]).filter(|(a, b)| a != b).count()
}

/// Every second close is the render thread's own.
pub(super) fn recording() -> bool {
    title().closes += 1;
    title().closes % 2 == 0
}

struct Rng(u64);
impl Rng {
    fn next(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 11) % below as u64) as usize
    }
}

/// Bytes handed out and named by a list: where, how many, the page's record.
type Block = (usize, usize, usize);

struct Context {
    memory: Box<[u64]>,
    compute: bool,
    batch: usize,
    /// Where the next page taken and the next page freed are linked.
    taken: usize,
    freed: usize,
    /// What the batch's lists read, and blocks bound with a reference.
    reads: Vec<Block>,
    bound: Vec<Block>,
    /// Blocks bound before a kick and still bound: the kick told them, so
    /// (without the switches too) nothing may be written there after it.
    settled: Vec<Block>,
    /// Whether it kicked since its last close.
    kicked: bool,
}

struct Title {
    pool: usize,
    rng: Rng,
    records: Box<[[u64; 11]]>,
    free: VecDeque<usize>,
    contexts: Vec<Context>,
    /// Closed batches in the order they are enqueued, and whether they are
    /// a compute context's (which the compute queues' function enqueues).
    waiting: VecDeque<(usize, Vec<Block>, bool)>,
    /// Blocks held beyond their context's close.
    held: Vec<Block>,
    leaked: Vec<Box<[u64]>>,
    card: Vec<u8>,
    sent: usize,
    /// What the lists read of the card, and whether it was the title's.
    read: Vec<u8>,
    wrong: usize,
    blocks: usize,
    late: usize,
    closes: usize,
    /// Writes to a page after its context's close, which the title never
    /// does.
    after: bool,
    /// Blocks of a page kept at a kick may be held beyond the close, which
    /// the title is not seen to do.
    holds_on: bool,
}

fn get(at: usize) -> usize {
    // SAFETY: a word of the test's memory.
    unsafe { load(at) }
}
fn put(at: usize, v: usize) {
    // SAFETY: a word of the test's memory.
    unsafe { (at as *mut usize).write_unaligned(v) }
}
fn put32(at: usize, v: usize) {
    // SAFETY: a word of the test's memory.
    unsafe { (at as *mut u32).write_unaligned(v as u32) }
}

fn table() -> &'static HeapEvents {
    &TABLE.get().unwrap().0
}

impl Title {
    fn state(&self, c: usize) -> usize {
        let at = table().page_ends.takes[usize::from(self.contexts[c].compute)].1;
        self.contexts[c].memory.as_ptr() as usize + at
    }
    fn context(&self, address: usize) -> usize {
        self.contexts.iter().position(|c| (c.memory.as_ptr() as usize..c.memory.as_ptr() as usize + 0x1_3000).contains(&address)).unwrap()
    }
    fn new_batch(&mut self, c: usize) -> usize {
        let old = self.contexts[c].batch;
        let words = vec![0u64; 64].into_boxed_slice();
        let (batch, entry) = (words.as_ptr() as usize, words.as_ptr() as usize + 0x100);
        self.leaked.push(words);
        let tp = &table().transient;
        put(batch + tp.batch_entries_at, entry);
        let c = &mut self.contexts[c];
        (c.batch, c.taken, c.freed) = (batch, entry + tp.entry_taken_at, entry + tp.entry_freed_at);
        old
    }
    fn count(&self, record: usize) -> usize {
        get(record + 0x20) as u32 as usize
    }
    /// A reference let go through context `c`: the last puts the page on
    /// the freed chain of its batch.
    fn release(&mut self, c: usize, record: usize) {
        let n = self.count(record) - 1;
        put32(record + 0x20, n);
        if n == 0 {
            let tp = &table().transient;
            put(record + tp.page_next_at, 0);
            put(self.contexts[c].freed, record);
            self.contexts[c].freed = record + tp.page_next_at;
        }
    }
    fn hand_out(&mut self, c: usize, size: usize, align: usize) -> Block {
        let (state, tp) = (self.state(c), &table().transient);
        let bump = || {
            let (cursor, left) = (get(state + tp.cursor_at), get(state + tp.left_at) as u32 as usize);
            let to = cursor.wrapping_sub(size) & !(align - 1);
            (cursor != 0 && cursor - to <= left).then(|| {
                put(state + tp.cursor_at, to);
                put32(state + tp.left_at, left - (cursor - to));
                to
            })
        };
        if let Some(at) = bump() {
            return (at, size, get(state + tp.page_at));
        }
        let old = get(state + tp.page_at);
        let context = self.contexts[c].memory.as_ptr() as usize;
        let hook = if self.contexts[c].compute { taking_page_compute } else { taking_page };
        let record = hook(context, 0, 0);
        put(state + tp.page_at, record);
        let room = if self.rng.next(2) == 0 { PAGE } else { PAGE - 24 };
        put(state + tp.cursor_at, get(record + tp.page_memory_at) + room);
        put32(state + tp.left_at, room);
        let at = bump().unwrap();
        if old != 0 {
            self.release(c, old);
        }
        (at, size, record)
    }
    fn write(&mut self, (at, size, _): Block) {
        for i in 0..size {
            // SAFETY: a block of the test's pool.
            unsafe { ((at + i) as *mut u8).write(self.rng.next(255) as u8 + 1) };
        }
    }
    /// The card runs the lists of a batch being enqueued.
    fn run(&mut self, reads: &[Block]) {
        for &(at, size, _) in reads {
            let of = at - self.pool;
            // SAFETY: a block of the test's pool.
            let title = unsafe { std::slice::from_raw_parts(at as *const u8, size) };
            self.wrong += usize::from(self.card[of..of + size] != *title);
            self.read.extend_from_slice(&self.card[of..of + size]);
            self.blocks += 1;
        }
    }
    /// The pages on a batch's freed chains go back to the free list.
    fn give_back(&mut self, batch: usize) {
        let tp = &table().transient;
        let mut record = get(get(batch + tp.batch_entries_at) + tp.entry_freed_at);
        while record != 0 {
            self.free.push_back(record);
            record = get(record + tp.page_next_at);
        }
    }
    fn enqueue_next(&mut self) {
        let Some((batch, reads, compute)) = self.waiting.pop_front() else { return };
        if self.rng.next(12) == 0 {
            discarding(0, batch);
            return;
        }
        RUNNING.set(reads);
        if compute { enqueueing_batch(0, batch, 0) } else { enqueueing_lists(batch, 0, 0) };
    }
    /// Room for a script's next step: the queue goes on while pages are few.
    fn breathe(&mut self) {
        while self.free.len() < 12 {
            if self.waiting.is_empty() {
                for c in 0..self.contexts.len() {
                    self.close(c);
                }
                let held = std::mem::take(&mut self.held);
                for b in held {
                    self.release(0, b.2);
                }
                self.close(0);
            }
            self.enqueue_next();
        }
    }
    /// A context is closed and gives its page back; its batch waits.
    fn close(&mut self, c: usize) {
        if self.contexts[c].compute {
            // (No detour stands at a compute context's close.)
            let state = self.state(c);
            self.contexts[c].let_go_of_bound(c);
            self.leave(c, state);
            let reads = std::mem::take(&mut self.contexts[c].reads);
            let batch = self.new_batch(c);
            self.waiting.push_back((batch, reads, true));
            return;
        }
        let batch = context_closed(self.contexts[c].memory.as_ptr() as usize, 0xAB00);
        assert_eq!(batch, self.contexts[c].batch);
        let reads = std::mem::take(&mut self.contexts[c].reads);
        self.new_batch(c);
        if self.after
            && let Some(&b) = reads.last()
        {
            self.write(b);
        }
        self.contexts[c].kicked = false;
        self.waiting.push_back((batch, reads, false));
    }
    fn leave(&mut self, c: usize, state: usize) {
        let tp = &table().transient;
        let record = get(state + tp.page_at);
        if record != 0 {
            put(state + tp.page_at, 0);
            put(state + tp.cursor_at, 0);
            put32(state + tp.left_at, 0);
            self.release(c, record);
        }
    }
    fn trim(&mut self, state: usize) {
        let tp = &table().transient;
        let (cursor, left) = (get(state + tp.cursor_at), get(state + tp.left_at) as u32 as usize);
        let by = (cursor % tp.trim).min(left);
        put(state + tp.cursor_at, cursor - by);
        put32(state + tp.left_at, left - by);
    }
    fn step(&mut self) {
        self.breathe();
        let c = self.rng.next(self.contexts.len());
        match self.rng.next(40) {
            0..=27 => {
                let size = [16, 24, 48, 256, 700, 2048, 5000, 9000][self.rng.next(8)];
                let align = [8, 16, 64, 256][self.rng.next(4)];
                let b = self.hand_out(c, size, align);
                // Some are written later, before their context closes.
                if self.rng.next(5) != 0 {
                    self.write(b);
                    self.contexts[c].reads.push(b);
                }
                // (The compute queues' enqueue tells freed pages only.)
                if !self.contexts[c].compute && self.rng.next(3) == 0 {
                    put32(b.2 + 0x20, self.count(b.2) + 1);
                    self.contexts[c].bound.push(b);
                }
            }
            28..=30 if !self.contexts[c].bound.is_empty() => {
                // A bound block is filled late, in a page that may be left.
                let i = self.rng.next(self.contexts[c].bound.len());
                let b = self.contexts[c].bound[i];
                if self.rng.next(2) == 0 {
                    self.write(b);
                    self.contexts[c].reads.push(b);
                    self.late += 1;
                } else {
                    self.contexts[c].bound.swap_remove(i);
                    self.release(c, b.2);
                }
            }
            31 if !self.contexts[c].bound.is_empty() && (self.holds_on || !self.contexts[c].kicked) => {
                // Held beyond the context's close, by nobody's slot. (Not
                // of a page kept at a kick: a close tells no such page while
                // it is held, with the switches or without.)
                let b = self.contexts[c].bound.pop().unwrap();
                self.held.push(b);
            }
            32 if !self.held.is_empty() => {
                let b = self.held.swap_remove(0);
                self.release(c, b.2);
            }
            33 | 34 => {
                // A kick, which keeps the page. (What waits goes first, as
                // the title's queue has it.)
                while !self.waiting.is_empty() {
                    self.enqueue_next();
                }
                let state = self.state(c);
                if self.contexts[c].compute { kicking_async(state, 0, 0) } else { kicking(state, 0, 0) };
            }
            35..=37 => self.close(c),
            _ => self.enqueue_next(),
        }
    }
}

impl Context {
    fn let_go_of_bound(&mut self, c: usize) {
        for b in std::mem::take(&mut self.bound).into_iter().chain(std::mem::take(&mut self.settled)) {
            title().release(c, b.2);
        }
    }
}

thread_local! {
    /// What the lists of the batch being enqueued read.
    static RUNNING: Cell<Vec<Block>> = const { Cell::new(Vec::new()) };
}

// The title's functions behind the detours.

extern "system" fn a_take(context: usize, _: usize, _: usize) -> usize {
    let t = title();
    let c = t.context(context);
    let record = t.free.pop_front().expect("no free page");
    put32(record + 0x20, 1);
    put(record + table().transient.page_next_taken_at, 0);
    put(t.contexts[c].taken, record);
    t.contexts[c].taken = record + table().transient.page_next_taken_at;
    record
}
extern "system" fn a_list_close(cmdbuf: usize, _: usize, _: usize, _: usize) -> u64 {
    let t = title();
    let c = t.context(cmdbuf);
    // The barriers it sends may open a list, which is handed bytes.
    if t.rng.next(3) == 0 {
        let b = t.hand_out(c, 24, 8);
        t.write(b);
        t.contexts[c].reads.push(b);
    }
    7
}
extern "system" fn a_context_close(context: usize, keep: usize) -> usize {
    assert_eq!(keep as u8, 0);
    let t = title();
    let c = t.context(context);
    t.contexts[c].let_go_of_bound(c);
    let state = t.state(c);
    assert_eq!(list_closed(state, 0, 0, 0), 7);
    t.leave(c, state);
    t.contexts[c].batch
}
fn a_kick_of(state: usize, enqueue: fn(usize)) {
    let t = title();
    let c = t.context(state);
    t.trim(state);
    t.contexts[c].kicked = true;
    // (Nor may a page kept here be held already, as above.)
    let kept = get(state + table().transient.page_at);
    let (let_go, held) = std::mem::take(&mut t.held).into_iter().partition(|b| !t.holds_on && b.2 == kept);
    t.held = held;
    for b in Vec::<Block>::from(let_go) {
        t.release(c, b.2);
    }
    let mut bound = std::mem::take(&mut t.contexts[c].bound);
    t.contexts[c].settled.append(&mut bound);
    let reads = std::mem::take(&mut t.contexts[c].reads);
    RUNNING.set(reads);
    let batch = t.contexts[c].batch;
    enqueue(batch);
    t.new_batch(c);
}
extern "system" fn a_kick(state: usize, _: usize, _: usize) -> u64 {
    list_closed(state, 0, 0, 0);
    a_kick_of(state, |batch| _ = enqueueing_lists(batch, 0, 0));
    0
}
extern "system" fn a_kick_async(state: usize, _: usize, _: usize) -> u64 {
    a_kick_of(state, |batch| _ = enqueueing_batch(0, batch, 0));
    0
}
extern "system" fn an_enqueue(batch: usize, _: usize, _: usize) -> u64 {
    title().run(&RUNNING.take());
    title().give_back(batch);
    0
}
extern "system" fn an_enqueue_batch(_: usize, batch: usize, c: usize) -> u64 {
    an_enqueue(batch, c, 0)
}
extern "system" fn a_discard(_: usize, batch: usize) -> u64 {
    title().give_back(batch);
    0
}

/// The image's globals and the detours' originals, once.
fn image() -> usize {
    static MADE: OnceLock<usize> = OnceLock::new();
    *MADE.get_or_init(|| {
        let events = larp_game::hooks::hooks(larp_game::KNOWN_BUILDS[0].blake3).unwrap().heap_events.unwrap();
        let tp = events.transient;
        let image = Vec::leak(vec![0u64; (events.memory_pools.table + 0x1000) / 8]).as_ptr() as usize;
        let pool = Vec::leak(vec![0u64; PAGE * (PAGES_IN_POOL + 8) / 8]).as_ptr() as usize;
        put(image + tp.pool_base, pool.next_multiple_of(0x1_0000));
        put(image + tp.pool_size, PAGE * PAGES_IN_POOL);
        put32(image + tp.page_size, PAGE);
        put32(image + tp.page_count, PAGES_IN_POOL);
        for (row, f) in [
            (PAGE_TAKE, a_take as *const () as usize),
            (PAGE_TAKE_COMPUTE, a_take as *const () as usize),
            (LIST_CLOSE, a_list_close as *const () as usize),
            (CONTEXT_CLOSE, a_context_close as *const () as usize),
            (KICK, a_kick as *const () as usize),
            (KICK_ASYNC, a_kick_async as *const () as usize),
            (ENQUEUE_LISTS, an_enqueue as *const () as usize),
            (ENQUEUE_BATCH, an_enqueue_batch as *const () as usize),
            (DISCARD_BATCH, a_discard as *const () as usize),
        ] {
            ORIGINALS[row].store(f, Ordering::Release);
        }
        let _ = TABLE.set((events, image));
        heapfeed::hooked();
        image
    })
}

struct Ran {
    read: Vec<u8>,
    wrong: usize,
    blocks: usize,
    late: usize,
    sent: usize,
    counts: [u64; COUNTS.len()],
}

/// One script. `on`: the detours count; `used`: pages are cut; `lie`: each
/// end told is raised by so much after a context's close.
fn script(seed: u64, on: bool, used: bool, lie: usize) -> Ran {
    script_of(seed, Asked { used, count: on, early: Some(false) }, lie, false, false)
}

fn script_of(seed: u64, how: Asked, lie: usize, after: bool, holds_on: bool) -> Ran {
    let (on, used) = (how != Asked::default(), how.used);
    let image = image();
    let (t, _) = TABLE.get().unwrap();
    let pool = MARKS.pool(t, image).unwrap();
    for i in 0..PAGES_IN_POOL {
        pool.marks[i].store(0, Ordering::Relaxed);
        pool.ends[i].store(0, Ordering::Relaxed);
        pool.early[i].store(false, Ordering::Relaxed);
    }
    LAST_KEPT.lock().unwrap().clear();
    KEEPING.set(None);
    COUNTS.iter().for_each(|c| c.store(0, Ordering::Relaxed));
    ON.store(on, Ordering::Relaxed);
    USED.store(used, Ordering::Relaxed);
    EARLY.store(how.early == Some(true), Ordering::Relaxed);
    // SAFETY: the test's pool.
    unsafe { std::ptr::write_bytes(pool.base as *mut u8, 0, PAGE * PAGES_IN_POOL) };
    let mut title_ = Box::new(Title {
        pool: pool.base,
        rng: Rng(seed * 2 + 1),
        records: vec![[0; 11]; PAGES_IN_POOL].into(),
        free: VecDeque::new(),
        contexts: Vec::new(),
        waiting: VecDeque::new(),
        held: Vec::new(),
        leaked: Vec::new(),
        card: vec![0; PAGE * PAGES_IN_POOL],
        sent: 0,
        read: Vec::new(),
        wrong: 0,
        blocks: 0,
        late: 0,
        closes: 0,
        after,
        holds_on,
    });
    put(image + t.page_ends.records, title_.records.as_ptr() as usize);
    for (i, r) in title_.records.iter().enumerate() {
        let r = r.as_ptr() as usize;
        put(r + t.transient.page_memory_at, pool.base + i * PAGE);
        title_.free.push_back(r);
    }
    for compute in [false, false, false, true] {
        title_.contexts.push(Context {
            memory: vec![0u64; 0x1_3000 / 8].into(),
            compute,
            batch: 0,
            taken: 0,
            freed: 0,
            reads: Vec::new(),
            bound: Vec::new(),
            settled: Vec::new(),
            kicked: false,
        });
    }
    TITLE.set(&mut *title_);
    for c in 0..4 {
        title().new_batch(c);
    }
    for _ in 0..1500 {
        title().step();
        if lie != 0 {
            for e in &pool.ends {
                let end = e.load(Ordering::Relaxed);
                if end != 0 && end & 1 == 0 {
                    e.store(end + lie + 1, Ordering::Relaxed);
                }
            }
        }
    }
    ON.store(false, Ordering::Relaxed);
    USED.store(false, Ordering::Relaxed);
    EARLY.store(false, Ordering::Relaxed);
    TITLE.set(std::ptr::null_mut());
    Ran {
        read: std::mem::take(&mut title_.read),
        wrong: title_.wrong,
        blocks: title_.blocks,
        late: title_.late,
        sent: title_.sent,
        counts: std::array::from_fn(|i| COUNTS[i].load(Ordering::Relaxed)),
    }
}

#[test]
fn the_card_reads_the_same_whether_pages_go_whole_or_cut() {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let (mut whole, mut cut, mut blocks, mut late) = (0, 0, 0, 0);
    for seed in 1..200 {
        let a = script(seed, false, false, 0);
        let b = script(seed, true, true, 0);
        assert_eq!((a.wrong, b.wrong), (0, 0), "script {seed}");
        assert!(a.read == b.read, "script {seed}: the card read other bytes");
        assert!(b.sent <= a.sent, "script {seed}");
        assert_eq!([b.counts[REFUSED], b.counts[LEFT_OVER], b.counts[NOT_FITTING], b.counts[HELD_ON]], [0; 4], "script {seed}");
        assert!(b.counts[IN_USE] <= b.counts[WHOLE_WAY]);
        (whole, cut, blocks, late) = (whole + a.sent, cut + b.sent, blocks + b.blocks, late + b.late);
    }
    println!("{blocks} blocks read, {late} filled late; {whole} bytes sent whole, {cut} cut");
    assert!(blocks > 50_000 && late > 500 && cut < whole * 9 / 10);
}

#[test]
fn the_card_reads_the_same_when_recording_threads_send() {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut early = 0;
    for seed in 1..200 {
        let a = script(seed, false, false, 0);
        let cut = script(seed, true, true, 0);
        for used in [false, true] {
            let b = script_of(seed, Asked { used, count: false, early: Some(true) }, 0, false, false);
            assert_eq!(b.wrong, 0, "script {seed}");
            assert!(a.read == b.read, "script {seed}: the card read other bytes");
            // A discarded batch's pages may have gone up for nothing.
            let (most, spare) = (if used { cut.sent } else { a.sent }, PAGE * b.counts[EARLY_PAGES] as usize);
            assert!(b.sent >= most && b.sent <= most + spare, "script {seed}: {} against {most}", b.sent);
            assert_eq!([b.counts[REFUSED], b.counts[LEFT_OVER], b.counts[NOT_FITTING], b.counts[WRITTEN_AFTER], b.counts[HELD_ON]], [0; 5], "script {seed}");
            early += b.counts[EARLY_PAGES];
        }
    }
    assert!(early > 5_000, "{early}");
}

/// A page written after its context's close and before the enqueue: right
/// at the release, wrong when sent early, and then the check says so.
#[test]
fn a_page_written_after_it_was_sent_is_seen() {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let (mut wrong, mut seen) = (0, 0);
    for seed in 1..20 {
        assert_eq!(script_of(seed, Asked { used: true, ..Asked::default() }, 0, true, false).wrong, 0);
        let b = script_of(seed, Asked { used: true, count: false, early: Some(true) }, 0, true, false);
        (wrong, seen) = (wrong + b.wrong, seen + b.counts[WRITTEN_AFTER]);
    }
    assert!(wrong > 50 && seen > 50, "{wrong} wrong, {seen} seen");
}

/// A page kept at a kick and held beyond its context's close is not told at
/// that enqueue, whole or cut; the count says that it happened.
#[test]
fn a_kept_page_held_beyond_the_close_is_counted() {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let (mut wrong, mut held) = (0, 0);
    for seed in 1..40 {
        let count = Asked { count: true, ..Asked::default() };
        let b = script_of(seed, count, 0, false, true);
        assert!(b.wrong == 0 || b.counts[HELD_ON] > 0, "script {seed}: {} wrong, none counted", b.wrong);
        (wrong, held) = (wrong + b.wrong, held + b.counts[HELD_ON]);
    }
    assert!(wrong > 0 && held > 0, "{wrong} wrong, {held} held");
}

#[test]
fn counting_alone_sends_what_the_whole_way_sends() {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let (a, b) = (script(7, false, false, 0), script(7, true, false, 0));
    assert_eq!((a.sent, a.read == b.read), (b.sent, true));
    assert!(b.counts[IN_USE] < b.counts[WHOLE_WAY] && b.counts[PAGES] > 0);
}

/// The scripts see an end that is told too high.
#[test]
fn an_end_told_too_high_is_seen() {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let wrong: usize = (1..20).map(|seed| script(seed, true, true, 255).wrong).sum();
    assert!(wrong > 20, "{wrong}");
}

#[test]
fn a_page_begins_at_its_end_told_or_goes_whole() {
    let (m, top) = (0x2_0000, 0x4_0000);
    assert_eq!(first_used(m, top, 0), (m, Some(NOT_TOLD)));
    assert_eq!(first_used(m, top, m - 1), (m, Some(NOT_FITTING)));
    assert_eq!(first_used(m, top, top + 1), (m, Some(NOT_FITTING)));
    assert_eq!(first_used(m, top, m), (m, None));
    assert_eq!(first_used(m, top, 0x3_0033), (0x3_0000, None));
    assert_eq!(first_used(m, top, top), (top, None));
    assert_eq!(first_used(m + 24, top, m + 30), (m + 24, None));
}

#[test]
fn a_page_taken_again_knows_nothing_of_its_earlier_use() {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let (image, (t, _)) = (image(), TABLE.get().unwrap());
    let pool = MARKS.pool(t, image).unwrap();
    COUNTS[LEFT_OVER].store(0, Ordering::Relaxed);
    let memory = pool.base + 3 * PAGE;
    pool.marks[3].store(memory + 0x800, Ordering::Relaxed);
    pool.ends[3].store(memory + 0x400, Ordering::Relaxed);
    pool.early[3].store(true, Ordering::Relaxed);
    taken(pool, memory);
    assert_eq!((pool.marks[3].load(Ordering::Relaxed), pool.ends[3].load(Ordering::Relaxed)), (0, 0));
    assert!(!pool.early[3].load(Ordering::Relaxed));
    taken(pool, memory);
    assert_eq!(COUNTS[LEFT_OVER].load(Ordering::Relaxed), 1);
}

#[test]
fn a_state_that_does_not_add_up_tells_no_end() {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let (image, (t, _)) = (image(), TABLE.get().unwrap());
    let pool = MARKS.pool(t, image).unwrap();
    let memory = pool.base + 5 * PAGE;
    let state = |cursor, left| PageState { record: 1, memory, cursor, left };
    let told = |s| {
        pool.ends[5].store(1, Ordering::Relaxed);
        ended(pool, s);
        pool.ends[5].swap(0, Ordering::Relaxed)
    };
    assert_eq!(told(state(memory + 0x100, 0x100)), memory + 0x100);
    assert_eq!(told(state(memory + 0x100, 0x80)), 0);
    assert_eq!(told(state(memory + PAGE + 16, PAGE + 16)), 0);
    assert_eq!(told(PageState { record: 1, memory: memory + 8, cursor: memory + 8, left: 0 }), 1);
}

/// The title's pools as its own structures hold them: the region's write-back
/// goes up without their free records, any other range is left to the caller.
#[test]
fn the_pool_region_goes_up_without_its_free_records() {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let (image, (t, _)) = (image(), TABLE.get().unwrap());
    let (f, m) = (&t.frame_heaps, &t.memory_pools);
    let region = 0x5000_0000;
    put(image + f.gpupool, region);
    put(image + f.gpupool_size, 0x4000);
    TOLD.take();
    // SAFETY: the test's image, laid out as the table says.
    let written = |address, len| unsafe { pool_region_written(t, image, address, len) };
    assert!(!written(region, 0x4000), "no pool made yet");
    // Two pools: 4 records of 0x200 at +0x100, 3 of 0x400 at +0x2000; the
    // free ones run on for 0x400 bytes and more.
    let (map_a, map_b) = ([1u8, 0, 0, 0xFF], [0u8, 0xFE, 1]);
    let made = [(&map_a[..], region + 0x100, 0x200), (&map_b[..], region + 0x2000, 0x400)].map(|(map, records, stride)| {
        let d = vec![0u64; 6].into_boxed_slice();
        let at = d.as_ptr() as usize;
        put(at + m.map_at, map.as_ptr() as usize);
        put(at + m.records_at, records);
        put32(at + m.stride_at, stride);
        put32(at + m.count_at, map.len());
        d
    });
    for (i, d) in made.iter().enumerate() {
        put(image + m.table + 8 * i, d.as_ptr() as usize);
    }
    put32(image + m.count, 2);
    assert!(!written(region, 0x800) && !written(region + 0x100, 0x3F00));
    assert!(TOLD.take().is_empty());
    assert!(written(region, 0x4000));
    let sent = [(0, 0x300), (0x700, 0x2000), (0x2800, 0x4000)].map(|(a, b)| (region + a, region + b));
    assert_eq!(TOLD.take(), sent);
    put32(image + m.count, 0);
}

#[test]
fn what_each_switch_asks_for() {
    assert_eq!(asked(None, None), Asked { used: USED_DEFAULT, count: false, early: None });
    assert_eq!(asked(Some("0"), Some("0")), Asked { used: false, count: false, early: Some(false) });
    assert_eq!(asked(Some(" 1 "), Some("0")), Asked { used: true, count: false, early: Some(false) });
    assert_eq!(asked(Some("count"), None), Asked { used: false, count: true, early: None });
    assert_eq!(asked(Some("0"), Some("1")), Asked { used: false, count: false, early: Some(true) });
}

#[test]
fn by_itself_pages_go_early_only_into_mapped_memory_and_past_a_short_copy() {
    assert_eq!(early_by_itself(true, true), EARLY_DEFAULT);
    assert!(!early_by_itself(false, true) && !early_by_itself(true, false) && !early_by_itself(false, false));
}
