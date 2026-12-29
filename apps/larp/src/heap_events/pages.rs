//! How much of a transient page is sent (`LARP_PAGES_USED`), and when
//! (`LARP_PAGES_EARLY`).
//!
//! The title hands bytes out of a page from its end down. When a context
//! lets go of a page, because it is full or because the context is closed,
//! the cursor says where the lowest byte handed out lies: nothing below it
//! was written in this lifetime of the page, and no list was given an
//! address there. The cursor is read at those two moments and kept beside
//! the page ([`Pool::ends`]) until its release, so that the release sends
//! from there and not from the page's first byte.
//!
//! What this rests on (read in the title's code): every hand-out goes
//! through one page state per context and only lowers its cursor; bytes are
//! handed out of a page by the one context that holds it; a page's bytes
//! handed out earlier may be written later, or live on under another
//! context's reference, but they lie above the end. Where the end was not
//! told or does not fit the page, the whole page goes, as without the
//! switch, and is counted.
//!
//! A page on the freed chain of a batch has no user left: nothing writes
//! it again before it is released, taken anew once the card has passed the
//! batch, and filled by its next holder. So it can go up as soon as it is
//! on the chain. A recording thread closes its context at the end of its
//! stretch of work, long before the render thread enqueues the batch; with
//! `LARP_PAGES_EARLY` it sends the batch's freed pages there, and the
//! release passes over them. With the feed's check on (`LARP_HEAP_CHECK=1`,
//! diagnostics builds) the release compares such a page once more.

use std::cell::Cell;
use std::sync::{OnceLock, PoisonError};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

use larp_game::hooks::{Function, PageEnds};
use larp_hle::heapfeed::{self, Event};

use super::{CONTEXT_CLOSE, LIST_CLOSE, LAST_KEPT, MARKS, ORIGINALS, PAGE_TAKE, PAGE_TAKE_COMPUTE, PageState, Pool, TABLE, global, load, original, page_state, pool_narrow, walk_freed};

/// What is asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Asked {
    /// `LARP_PAGES_USED` (on; `0`: whole pages): only the used part of a page is sent.
    used: bool,
    /// `LARP_PAGES_USED=count`: pages are sent whole and counted, for a
    /// run to compare with.
    count: bool,
    /// `LARP_PAGES_EARLY` (`1`; `0`: at their release): finished pages are sent by the recording
    /// thread that closes the context. `None`: nothing set, [`heap_made`] decides.
    early: Option<bool>,
}

/// What holds where `LARP_PAGES_USED` is not set.
const USED_DEFAULT: bool = true;
/// What holds where `LARP_PAGES_EARLY` is not set and the heap is written straight into card
/// memory. Where it goes through the copy queue, recording threads and the submitting one would
/// meet at the queue of copies, and a compute submission would wait for copies it does not need:
/// off there. Off too with `LARP_FED_POOL_NARROW=0`: threads would wait behind that long copy.
const EARLY_DEFAULT: bool = true;

fn asked(used: Option<&str>, early: Option<&str>) -> Asked {
    let used = used.map(str::trim).or(USED_DEFAULT.then_some("1"));
    Asked { used: used == Some("1"), count: used == Some("count"), early: early.map(|v| v.trim() == "1") }
}

/// Whether the four detours are in: ends are told, and the counts kept.
static ON: AtomicBool = AtomicBool::new(false);
/// Whether only the used part is sent.
static USED: AtomicBool = AtomicBool::new(false);
/// Whether recording threads send the pages they finished. Set before the title runs, or once
/// by [`heap_made`]: each batch of pages is sent whole one way or the other, so it may begin then.
static EARLY: AtomicBool = AtomicBool::new(false);
/// Whether [`heap_made`] may turn that on.
static BY_THE_HEAP: AtomicBool = AtomicBool::new(false);

/// Whether pages are sent early where nothing is set: the heap is `mapped` (written straight into
/// card memory) and the pools' free records are left out (`narrow`).
fn early_by_itself(mapped: bool, narrow: bool) -> bool {
    EARLY_DEFAULT && mapped && narrow
}

/// The fed heap is made, `mapped` or not (`heapfeed::when_made`, once a run).
pub(super) fn heap_made(mapped: bool) {
    if BY_THE_HEAP.load(Ordering::Relaxed) && ON.load(Ordering::Relaxed) && early_by_itself(mapped, pool_narrow()) {
        EARLY.store(true, Ordering::Relaxed);
        tracing::info!("constant pages: sent by the recording threads that filled them, as the heap is written straight into card memory (LARP_PAGES_EARLY)");
    }
}

/// Whether the used part alone is sent, for the line of all such switches.
pub(super) fn used_state() -> Result<(), String> {
    if USED.load(Ordering::Relaxed) { Ok(()) } else { Err(off_why("LARP_PAGES_USED")) }
}

/// The same for the early send, once the heap is made, `mapped` or not.
pub(super) fn early_state(mapped: bool) -> Result<(), String> {
    match (EARLY.load(Ordering::Relaxed), BY_THE_HEAP.load(Ordering::Relaxed), mapped) {
        (true, ..) => Ok(()),
        (_, true, false) => Err("the heap goes by copies".to_owned()),
        (_, true, true) if !pool_narrow() => Err("LARP_FED_POOL_NARROW is off".to_owned()),
        _ => Err(off_why("LARP_PAGES_EARLY")),
    }
}

fn off_why(name: &str) -> String {
    if ON.load(Ordering::Relaxed) || larp_core::switch::is_set(name) { larp_hle::speedset::unset_or_set(name) } else { "not placed".to_owned() }
}

/// Bytes handed to the feed.
pub(super) fn tell(from: usize, len: usize, event: Event) {
    #[cfg(test)]
    tests::told(from, len, event);
    #[cfg(not(test))]
    heapfeed::written(from, len, event);
}

/// Since the last line: pages sent at their release and while still held;
/// the bytes the whole way sends for them; the bytes of their used parts; of the pages,
/// those sent whole because no end was told, and because the end told does
/// not fit; ends that did not fit when they were told; marks left from an
/// earlier lifetime when a page was taken again; nanoseconds of the enqueue
/// hook on the render thread, in all and after the last close of a
/// recording thread's context in each frame; the most of the latter; of the
/// pages, those sent by recording threads, and their nanoseconds for it;
/// with the feed's check, pages written after they were sent early; pages
/// kept at a kick and referenced still after their context's close.
static COUNTS: [AtomicU64; 14] = [const { AtomicU64::new(0) }; 14];
const PAGES: usize = 0;
const WHOLE_WAY: usize = 1;
const IN_USE: usize = 2;
const NOT_TOLD: usize = 3;
const NOT_FITTING: usize = 4;
const REFUSED: usize = 5;
const LEFT_OVER: usize = 6;
const HOOK_NS: usize = 7;
const TAIL_NS: usize = 8;
const TAIL_MOST: usize = 9;
const EARLY_PAGES: usize = 10;
const EARLY_NS: usize = 11;
const WRITTEN_AFTER: usize = 12;
const HELD_ON: usize = 13;

fn count(what: usize, n: u64) {
    COUNTS[what].fetch_add(n, Ordering::Relaxed);
}

/// The granule an end is rounded down to: a line of the CPU's cache.
const LINE: usize = 64;

/// Where the part of a page worth sending begins: `[memory, top)` is what
/// the whole way sends, `end` the cursor told (0: none). And why it is the
/// whole of it, if it is for want of an end.
fn first_used(memory: usize, top: usize, end: usize) -> (usize, Option<usize>) {
    match end {
        0 => (memory, Some(NOT_TOLD)),
        e if e < memory || e > top => (memory, Some(NOT_FITTING)),
        e => ((e & !(LINE - 1)).max(memory), None),
    }
}

/// `[memory, top)` of a page is final: sent, or the used part of it.
fn send(memory: usize, top: usize, end: usize, event: Event) {
    if top <= memory {
        return;
    }
    let mut from = memory;
    if ON.load(Ordering::Relaxed) {
        let (first, whole) = first_used(memory, top, end);
        if USED.load(Ordering::Relaxed) {
            from = first;
        }
        if let Some(why) = whole {
            count(why, 1);
        }
        count(PAGES, 1);
        count(WHOLE_WAY, (top - memory) as u64);
        count(IN_USE, (top - first) as u64);
    }
    if top > from {
        tell(from, top - from, event);
    }
}

fn end_of(pool: Option<&Pool>, memory: usize) -> Option<&AtomicUsize> {
    pool.and_then(|p| p.ends.get(p.index(memory)?))
}

/// The page at `memory` is released with its batch; the whole way sends it
/// up to `top`. Its end is forgotten.
pub(super) fn released(pool: Option<&Pool>, memory: usize, top: usize) {
    let end = end_of(pool, memory).map_or(0, |e| e.swap(0, Ordering::AcqRel));
    if early_of(pool, memory).is_some_and(|e| e.swap(false, Ordering::AcqRel)) {
        let from = if USED.load(Ordering::Relaxed) { first_used(memory, top, end).0 } else { memory };
        let bytes = unlike(from, top);
        if bytes != 0 {
            count(WRITTEN_AFTER, 1);
            tracing::warn!("constant pages: {bytes} bytes of the page at {memory:#x} were written after it was sent early (LARP_PAGES_EARLY)");
        }
        return;
    }
    send(memory, top, end, Event::TransientRelease);
}

fn early_of(pool: Option<&Pool>, memory: usize) -> Option<&AtomicBool> {
    pool.and_then(|p| p.early.get(p.index(memory)?))
}

/// With the feed's check: the bytes of `[from, to)` that are not as they
/// were sent.
fn unlike(from: usize, to: usize) -> usize {
    #[cfg(test)]
    return tests::unlike(from, to);
    #[cfg(not(test))]
    heapfeed::unlike(from, to)
}

/// The page at `memory` is on the freed chain of a batch not yet enqueued:
/// sent now as its release would send it, which then passes over it. Its
/// marks stay for the release. A page the pool does not know waits for it.
fn ahead(pool: Option<&Pool>, memory: usize, page: usize) {
    let (Some(mark), Some(end), Some(early)) = (pool.and_then(|p| p.mark(memory)), end_of(pool, memory), early_of(pool, memory)) else {
        return;
    };
    let top = match mark.load(Ordering::Acquire) {
        m if (memory..=memory + page).contains(&m) => m,
        _ => memory + page,
    };
    send(memory, top, end.load(Ordering::Acquire), Event::TransientRelease);
    early.store(true, Ordering::Release);
    count(EARLY_PAGES, 1);
}

/// The page at `memory`, which its context has left and still holds, is
/// read by the lists being enqueued; the whole way sends it up to `top`.
/// Its release comes later and sends it again.
pub(super) fn retired(pool: Option<&Pool>, memory: usize, top: usize) {
    let end = end_of(pool, memory).map_or(0, |e| e.load(Ordering::Acquire));
    send(memory, top, end, Event::TransientRetired);
}

/// The page at `memory` goes back unexecuted.
pub(super) fn forgotten(pool: Option<&Pool>, memory: usize) {
    if let Some(end) = end_of(pool, memory) {
        end.store(0, Ordering::Release);
    }
    if let Some(early) = early_of(pool, memory) {
        early.store(false, Ordering::Release);
    }
}

/// A context lets go of its page, whose state was `state`: its cursor is
/// the page's end. Kept only if the state is whole: a page of the pool, the
/// cursor in it, and as many bytes left as lie below the cursor.
fn ended(pool: &Pool, state: PageState) {
    if state.record == 0 {
        return;
    }
    let Some(end) = end_of(Some(pool), state.memory) else {
        count(REFUSED, 1);
        return;
    };
    let fits = (state.memory..=state.memory + pool.page).contains(&state.cursor) && state.cursor - state.memory == state.left;
    if !fits {
        count(REFUSED, 1);
    }
    end.store(if fits { state.cursor } else { 0 }, Ordering::Release);
}

/// The page at `memory` begins a new lifetime: nothing of an earlier one
/// may be known of it. Its release has seen to that; if one was missed (a
/// walk stopped early), it is made good here and counted.
fn taken(pool: &Pool, memory: usize) {
    let old = [pool.mark(memory), end_of(Some(pool), memory)].into_iter().flatten().filter(|m| m.swap(0, Ordering::AcqRel) != 0).count();
    let sent = early_of(Some(pool), memory).is_some_and(|e| e.swap(false, Ordering::AcqRel));
    if old != 0 || sent {
        count(LEFT_OVER, 1);
    }
}

/// In place of the two takes of a new page: the old page's end is told
/// before the function, the new page's marks are cleared after it.
fn taking(row: usize, which: usize, context: usize, b: usize, c: usize) -> usize {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize, usize) -> usize = unsafe { original(row) };
    if !ON.load(Ordering::Relaxed) || !heapfeed::on() {
        return original(context, b, c);
    }
    let Some((t, image)) = TABLE.get() else {
        return original(context, b, c);
    };
    if let Some(pool) = MARKS.pool(t, *image) {
        // SAFETY: the context the title passed, whose page state is still
        // the old page's.
        ended(pool, unsafe { page_state(t, context + t.page_ends.takes[which].1) });
    }
    let record = original(context, b, c);
    if record != 0
        && let Some(pool) = MARKS.pool(t, *image)
    {
        // SAFETY: the page record the title just took.
        taken(pool, unsafe { load(record + t.transient.page_memory_at) });
    }
    record
}

extern "system" fn taking_page(context: usize, b: usize, c: usize) -> usize {
    taking(PAGE_TAKE, 0, context, b, c)
}

extern "system" fn taking_page_compute(context: usize, b: usize, c: usize) -> usize {
    taking(PAGE_TAKE_COMPUTE, 1, context, b, c)
}

thread_local! {
    /// The page state of the graphics context whose list was closed last on
    /// this thread, since a context's close began.
    static CLOSED: Cell<Option<(usize, PageState)>> = const { Cell::new(None) };
}

/// In place of `sub_140007270(cmdbuf)`: the function, then the page state it
/// leaves is noted for the context's close.
extern "system" fn list_closed(cmdbuf: usize, b: usize, c: usize, d: usize) -> u64 {
    // SAFETY: the function as it was (it reads its first argument alone).
    let original: extern "system" fn(usize, usize, usize, usize) -> u64 = unsafe { original(LIST_CLOSE) };
    let result = original(cmdbuf, b, c, d);
    if ON.load(Ordering::Relaxed)
        && let Some((t, _)) = TABLE.get()
    {
        // SAFETY: the page state the title passed, alive after the call.
        CLOSED.set(Some((cmdbuf, unsafe { page_state(t, cmdbuf) })));
    }
    result
}

/// In place of `sub_144DA9E70(context, keep)`: the function; if the context
/// gave its page back, the state noted at the close of its list is the
/// page's end.
extern "system" fn context_closed(context: usize, keep: usize) -> usize {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize) -> usize = unsafe { original(CONTEXT_CLOSE) };
    if !ON.load(Ordering::Relaxed) || !heapfeed::on() {
        return original(context, keep);
    }
    CLOSED.set(None);
    let batch = original(context, keep);
    let noted = CLOSED.take();
    if keep as u8 == 0
        && let Some((t, image)) = TABLE.get()
        && let Some(pool) = MARKS.pool(t, *image)
    {
        let cmdbuf = context + t.transient.context_cmdbuf_at;
        // SAFETY: the context the title passed, alive after the call.
        let now = unsafe { page_state(t, cmdbuf) };
        match noted {
            Some((of, state)) if of == cmdbuf && now.record == 0 => ended(pool, state),
            _ => count(REFUSED, 1),
        }
        // SAFETY: the title's page records, made with the pool.
        count(HELD_ON, unsafe { held_on(&t.page_ends, *image, pool, cmdbuf, noted.map_or(0, |n| n.1.memory)) });
        if recording() {
            if EARLY.load(Ordering::Relaxed) {
                let began = Instant::now();
                // SAFETY: the batch the function returned, on this thread
                // and not yet handed on: its freed chains stand still.
                unsafe { walk_freed(t, *image, batch, ahead) };
                count(EARLY_NS, began.elapsed().as_nanos() as u64);
            }
            CLOSES.fetch_add(1, Ordering::Relaxed);
        }
    }
    batch
}

/// How many of the page a context gave back at its close (at `last`, 0:
/// none) and the page it kept at its last kick are kept pages (they have a
/// mark) somebody still holds: such a page is on no chain of the batch, so
/// its enqueue does not tell what was handed out of it since the kick, with
/// the switches or without. The title's code is not seen to do it.
///
/// # Safety
/// `e` is the table of the image at `image`, whose page records are made.
unsafe fn held_on(e: &PageEnds, image: usize, pool: &Pool, cmdbuf: usize, last: usize) -> u64 {
    let kept = LAST_KEPT.lock().unwrap_or_else(PoisonError::into_inner).get(&cmdbuf).copied();
    // (The kept page by its cursor there: with another mark it was released
    // since, and is another's.)
    let kept = kept.filter(|&(memory, cursor)| memory != last && pool.mark(memory).is_some_and(|m| m.load(Ordering::Acquire) == cursor));
    // SAFETY: by the contract.
    let records: usize = unsafe { global(image + e.records) };
    let held = |memory: usize| {
        records != 0
            && pool.mark(memory).is_some_and(|m| m.load(Ordering::Acquire) != 0)
            // SAFETY: the record of a page of the pool.
            && pool.index(memory).is_some_and(|i| unsafe { load::<u32>(records + e.record * i + e.refs_at) } != 0)
    };
    u64::from(held(last)) + u64::from(kept.is_some_and(|(memory, _)| held(memory)))
}

/// The thread that last enqueued a batch outside a keep-enqueue: the
/// title's render thread.
static RENDER: AtomicU32 = AtomicU32::new(0);
/// Contexts closed on other threads, and how many the render thread's
/// enqueue hook had seen; its nanoseconds since that number moved.
static CLOSES: AtomicU64 = AtomicU64::new(0);
static CLOSES_SEEN: AtomicU64 = AtomicU64::new(0);
static TAIL: AtomicU64 = AtomicU64::new(0);

fn thread() -> u32 {
    // SAFETY: a plain query.
    unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }
}

/// Whether this is a thread other than the render thread.
fn recording() -> bool {
    #[cfg(test)]
    return tests::recording();
    #[cfg(not(test))]
    return thread() != RENDER.load(Ordering::Relaxed);
}

/// The enqueue hook begins its work: the time, if it is counted (one pair
/// of clock reads an enqueue, none a page).
pub(super) fn enqueue_begins() -> Option<Instant> {
    ON.load(Ordering::Relaxed).then(Instant::now)
}

/// The enqueue hook has told its pages; `nested`: in a keep-enqueue.
pub(super) fn enqueue_told(began: Option<Instant>, nested: bool) {
    let Some(began) = began else { return };
    let me = thread();
    if !nested {
        RENDER.store(me, Ordering::Relaxed);
    } else if me != RENDER.load(Ordering::Relaxed) {
        return;
    }
    let ns = began.elapsed().as_nanos() as u64;
    count(HOOK_NS, ns);
    let closes = CLOSES.load(Ordering::Relaxed);
    if CLOSES_SEEN.swap(closes, Ordering::Relaxed) != closes {
        TAIL.store(0, Ordering::Relaxed);
    }
    TAIL.fetch_add(ns, Ordering::Relaxed);
}

/// The frames between two lines.
const FRAMES_PER_LINE: u64 = 300;
static FRAMES: AtomicU64 = AtomicU64::new(0);

/// A frame has ended (the render thread is idle).
pub(super) fn flipped() {
    if !ON.load(Ordering::Relaxed) {
        return;
    }
    let tail = TAIL.swap(0, Ordering::Relaxed);
    count(TAIL_NS, tail);
    COUNTS[TAIL_MOST].fetch_max(tail, Ordering::Relaxed);
    if (FRAMES.fetch_add(1, Ordering::Relaxed) + 1) % FRAMES_PER_LINE == 0 {
        let c: [u64; COUNTS.len()] = std::array::from_fn(|i| COUNTS[i].swap(0, Ordering::Relaxed));
        tracing::info!("{}", line(&c, FRAMES_PER_LINE as f64, USED.load(Ordering::Relaxed), EARLY.load(Ordering::Relaxed)));
    }
}

fn line(c: &[u64; COUNTS.len()], frames: f64, used: bool, early: bool) -> String {
    let n = |i: usize| c[i] as f64 / frames;
    format!(
        "constant pages per frame ({}{}): {:.1} sent, {:.2} MB of them in use, {:.2} MB as whole pages; no used part known because their end was not \
         told {:.1}, because it did not fit {:.2}; ends refused {}, marks of an earlier use cleared {} (both in {frames:.0} \
         frames); the enqueue hook on the render thread {:.0} us, of it after the last recording thread {:.0} us (most {:.0}); \
         sent by the recording threads {:.1} in {:.0} us, written after that {} (LARP_HEAP_CHECK=1); kept pages still held after their context's close {}",
        if used { "LARP_PAGES_USED=1, the part in use is sent" } else { "sent whole" },
        if early { ", LARP_PAGES_EARLY=1" } else { "" },
        n(PAGES),
        n(IN_USE) / 1e6,
        n(WHOLE_WAY) / 1e6,
        n(NOT_TOLD),
        n(NOT_FITTING),
        c[REFUSED],
        c[LEFT_OVER],
        n(HOOK_NS) / 1e3,
        n(TAIL_NS) / 1e3,
        c[TAIL_MOST] as f64 / 1e3,
        n(EARLY_PAGES),
        n(EARLY_NS) / 1e3,
        c[WRITTEN_AFTER],
        c[HELD_ON],
    )
}

/// Places the detours if a switch asks for them; without all of them pages
/// go whole. Called before the title runs.
pub(super) fn place(e: &PageEnds, base: usize) {
    static ASKED: OnceLock<Asked> = OnceLock::new();
    let asked = *ASKED.get_or_init(|| asked(std::env::var("LARP_PAGES_USED").ok().as_deref(), std::env::var("LARP_PAGES_EARLY").ok().as_deref()));
    let later = asked.early.is_none() && early_by_itself(true, pool_narrow());
    if !asked.used && !asked.count && asked.early != Some(true) && !later {
        return;
    }
    BY_THE_HEAP.store(asked.early.is_none(), Ordering::Relaxed);
    let detours: [(&str, &Function, usize, usize); 4] = [
        ("the take of a constant page", &e.takes[0].0, taking_page as *const () as usize, PAGE_TAKE),
        ("the take of a constant page (compute)", &e.takes[1].0, taking_page_compute as *const () as usize, PAGE_TAKE_COMPUTE),
        ("the close of a graphics list", &e.list_close, list_closed as *const () as usize, LIST_CLOSE),
        ("the close of a graphics context", &e.context_close, context_closed as *const () as usize, CONTEXT_CLOSE),
    ];
    for (name, f, hook, row) in detours {
        // SAFETY: the table is for this exact image, mapped at `base`, and
        // no title code runs yet; until `ON` each placed hook only calls
        // its function.
        if let Err(e) = unsafe { larp_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, &ORIGINALS[row]) } {
            tracing::warn!("hook: {name} at title+{:#x} not placed: {e}; constant pages are sent whole and at their release (LARP_PAGES_USED and LARP_PAGES_EARLY are off)", f.rva);
            return;
        }
    }
    USED.store(asked.used, Ordering::Relaxed);
    EARLY.store(asked.early == Some(true), Ordering::Relaxed);
    ON.store(true, Ordering::Release);
    if asked.used {
        tracing::info!("constant pages: only the used part of each is sent to the card (LARP_PAGES_USED=1)");
    } else {
        tracing::info!("constant pages: sent whole and counted");
    }
    if asked.early == Some(true) {
        tracing::info!("constant pages: sent by the recording threads that filled them (LARP_PAGES_EARLY=1)");
        if !pool_narrow() {
            tracing::warn!(
                "constant pages: LARP_PAGES_EARLY=1 is meant to go with LARP_FED_POOL_NARROW=1, which is off: recording threads may \
                 wait behind the copy of the whole pool region (slower, not wrong)"
            );
        }
    }
}

#[cfg(test)]
mod tests;
