//! The order the title's recording threads take its parallel render phases in.
//!
//! The title queues a wave of phases in the order the card runs them, and each recording
//! thread takes the next one. The longest phase of a street by day (a far shadow cascade)
//! stands late in that order: it is begun when most of the wave is done, and the other
//! threads then stand idle until it ends. The frame is as long as that one list.
//!
//! What is done about it: a thread that takes a phase takes the longest one that is ready,
//! as soon as what is left in the wave is no more than all threads do in that phase's time
//! ([`pick`]). Before that point, and for every phase that cannot hold the wave up, the
//! title's own order stands, so the lists the card runs first are still recorded first. A
//! phase whose data is not ready is passed over for the first one that is, where the title's
//! thread would sleep on it. Two threads at least always keep to the title's order.
//!
//! Which phases may leave their turn ([`Moves`]): those read in the title and found to depend on
//! nothing another phase of the wave writes on the processor. The title has no event that says
//! "phase X is done"; for the rest only its order speaks, so they keep it.
//!
//! The lighting has no counter to wait for, but reads what the jobs of other phases' scans of the
//! scene fill: the records of instanced meshes, for the main view and the sun's. In the title only
//! its late turn says that they are done. So a phase without a counter leaves its turn only when
//! the counters of all the frame's scans are set; the title keeps a list of them ([`Scans`]).
//!
//! Only the taking is reordered. The render thread submits the phases' lists in the order it
//! queued them, whichever was recorded first, so the card runs what it ran before.
//!
//! How long a phase takes is what it took in the frames before: the cycles its thread ran in
//! it, by the phase's number, smoothed. Where the title's threads only write lists down
//! (`LARP_LIST_THIN`), that is the smaller part: the lists are recorded behind the call, by the
//! layer's threads, and a phase holds the wave up until that is done. So the cycles those
//! threads recorded the phase's lists count with it. A wrong figure costs time, never a picture.
//! `LARP_PHASE_ORDER`: `auto` where nothing is set ([`DEFAULT`]), which goes by how many processors the
//! process may use ([`AUTO_FROM`], [`AUTO_TO`]); `1`: on, `0`: off. With few the frame is shorter too, but finished
//! pictures come less evenly. Off in any case on a host that builds ray-tracing
//! structures: phase 78 builds them, and a list of the lighting recorded before it would be bound
//! to those of the frame before (`LARP_PHASE_ORDER_RT=1`: there too).

use std::cell::{Cell, OnceCell};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use larp_game::subrender::{PhaseQueue, Scans};

/// The ring of queued phases has this many places.
const RING: usize = 128;
/// Threads that always keep to the title's order.
const IN_ORDER: u32 = 2;
/// A phase shorter than this (cycles, about a millisecond) is left where it is.
const LONG: u32 = 3_500_000;

/// What holds where `LARP_PHASE_ORDER` is not set.
const DEFAULT: &str = "auto";
/// `LARP_PHASE_ORDER=auto` is on for a process that may use this many processors, both included.
/// With 8 the mean frame was 1.6 ms shorter, but finished pictures came less evenly; with 12 both
/// were good.
const AUTO_FROM: usize = 12;
/// (No upper limit is known.)
const AUTO_TO: usize = usize::MAX;

/// Which phases may be taken before their turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Moves {
    /// The lighting (1), the sun's cascades (23 to 26) and G-buffer phase 69.
    ///
    /// What they read on the processor is the frame's own copy, made by the update before the
    /// render thread takes the frame (the lamps' shadow slots and matrices, by an index turned
    /// over there), scans of the scene, and the table of the frame's lamps, which the title builds
    /// under a lock for whoever comes first. The cascades and 69 have the counter of the one scan
    /// they read. The lighting reads two and has no counter: it keeps its turn until all are done
    /// ([`may_now`]).
    /// Not among them, though long: 65 (queued with no counter: only its turn says that its draw
    /// lists are there), 78 (builds structures), 11 (reads what 17, 27 and 40 write), 15.
    Read,
    /// `LARP_PHASE_ORDER=all`: any phase, for comparison.
    All,
}

impl Moves {
    /// What `LARP_PHASE_ORDER` (`value`) asks for in a process that may use `processors`, and why,
    /// for the log. `None`: the title's order; `Err`: a value not known.
    fn asked(value: Option<&str>, processors: usize) -> Result<(Option<Moves>, String), String> {
        let set = value.map(str::trim).filter(|v| !v.is_empty());
        let word = set.unwrap_or(DEFAULT);
        let by = if set.is_some() { "as set" } else { "nothing set" };
        Ok(match word {
            "0" => (None, format!("LARP_PHASE_ORDER=0, {by}; 1 or auto changes it")),
            "1" => (Some(Moves::Read), format!("LARP_PHASE_ORDER=1, {by}")),
            "all" => (Some(Moves::All), format!("LARP_PHASE_ORDER=all, {by}")),
            "auto" => {
                let on = (AUTO_FROM..=AUTO_TO).contains(&processors);
                let to = if AUTO_TO == usize::MAX { String::new() } else { format!(" to {AUTO_TO}") };
                let why = format!(
                    "LARP_PHASE_ORDER=auto, {by}: {processors} processors to use, on from {AUTO_FROM}{to}"
                );
                (on.then_some(Moves::Read), why)
            }
            _ => return Err(word.to_owned()),
        })
    }

    fn may(self, phase: usize) -> bool {
        self == Moves::All || matches!(phase, 1 | 23..=26 | 69)
    }
}

static MOVES: std::sync::OnceLock<Moves> = std::sync::OnceLock::new();

/// Whether phases leave their turn on this host: not to be told yet (the title's order), yes, no.
/// Decided once, at the first phase taken with the graphics device known.
static HOST: AtomicU32 = AtomicU32::new(UNKNOWN);
const UNKNOWN: u32 = 0;
const YES: u32 = 1;
const NO: u32 = 2;

/// The decision where the host `traces` (builds ray-tracing structures; `None`: not known yet)
/// and `forced` asks for the order there too.
fn decide(traces: Option<bool>, forced: bool) -> u32 {
    match traces {
        None => UNKNOWN,
        Some(true) if !forced => NO,
        Some(_) => YES,
    }
}

/// Whether phases may leave their turn on this host.
fn host_may() -> bool {
    match HOST.load(Ordering::Relaxed) {
        UNKNOWN => {}
        known => return known == YES,
    }
    let forced = std::env::var("LARP_PHASE_ORDER_RT").is_ok_and(|v| v.trim() == "1");
    let traces = larp_gpu::rtbooks::host_traces();
    let decided = decide(traces, forced);
    // (Said by the one that decides; another thread cannot decide otherwise.)
    if decided != UNKNOWN && HOST.swap(decided, Ordering::Relaxed) == UNKNOWN {
        match (decided, traces) {
            (NO, _) => tracing::info!(
                "render phases' order: the title's own: this host builds ray-tracing structures, which the lighting must \
                 not be recorded ahead of (LARP_PHASE_ORDER_RT=1: all the same)"
            ),
            (_, Some(true)) => tracing::warn!(
                "render phases' order: changed though this host builds ray-tracing structures (LARP_PHASE_ORDER_RT=1)"
            ),
            _ => tracing::info!("render phases' order: changed; no ray-tracing structures are built on this host"),
        }
    }
    decided == YES
}

/// Where the image is; 0 while nothing is placed.
static BASE: AtomicUsize = AtomicUsize::new(0);
static QUEUE: std::sync::OnceLock<PhaseQueue> = std::sync::OnceLock::new();
static THREADS: AtomicU32 = AtomicU32::new(0);
/// Cycles a phase takes, by its number (0: not known yet).
static TOOK: [AtomicU32; 256] = [const { AtomicU32::new(0) }; 256];
/// Of them, the part on the layer's threads that record what the phase wrote down.
static BEHIND: [AtomicU32; 256] = [const { AtomicU32::new(0) }; 256];
/// Phases taken before their turn that still run.
static AHEAD: AtomicU32 = AtomicU32::new(0);
/// Phases taken; of them for their length, and past one that was not ready.
static TAKEN: AtomicU64 = AtomicU64::new(0);
static LONGEST: AtomicU64 = AtomicU64::new(0);
static PASSED: AtomicU64 = AtomicU64::new(0);

/// Whether the title's code is what [`Scans`] was read from: only then is its list looked at.
static SCANS_KNOWN: AtomicBool = AtomicBool::new(false);
/// The phase kept in its turn now because a scan was not done (0: none), and how often one was,
/// counted once until it runs.
static HOLDING: AtomicUsize = AtomicUsize::new(0);
static HELD: AtomicU64 = AtomicU64::new(0);
/// How often the lighting ran, and how often it was taken before its turn.
const LIGHTING: usize = 1;
static LIT: AtomicU64 = AtomicU64::new(0);
static LIT_EARLY: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// Whether the phase this thread took was taken before its turn.
    static MINE: Cell<bool> = const { Cell::new(false) };
}

/// A queued phase: whether its data is ready, whether it may be taken before its turn
/// ([`Moves`]), and the cycles it takes.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct Queued {
    ready: bool,
    may: bool,
    took: u32,
    id: u8,
    /// It might move, but keeps its turn: it has no counter, and a scan is not done.
    held: bool,
}

/// Why a phase is taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pick {
    /// The next one, as the title does.
    Next,
    /// Phase `.0` of the wave's rest: begun later, it would end after the others.
    Long(usize),
    /// Phase `.0`: the first that is ready and may, the next one is not ready.
    Ready(usize),
}

/// Whether all `count` scans of the frame are done. `counter` reads that of one (`None`: it has no
/// record); a count over `most` is none of the title's.
fn scans_done(count: usize, most: usize, counter: impl Fn(usize) -> Option<i32>) -> bool {
    count <= most && (0..count).all(|k| counter(k).is_some_and(|c| c < 0))
}

/// Whether a phase may leave its turn now, and whether only the scans keep it there. One with a
/// counter (`waits`) is told ready by that; one without only by the scans.
fn may_now(may: bool, waits: bool, scans: impl FnOnce() -> bool) -> (bool, bool) {
    let now = may && (waits || scans());
    (now, may && !now)
}

/// Which phase of `wave`, all that is left of it in the title's order, one of `threads`
/// threads takes.
///
/// The others do `threads` times a phase's length in its time: from when the rest of the
/// wave is no more than that (and a quarter, for the gaps between lists and the threads
/// still busy), a phase not begun is what the wave ends with.
fn pick(wave: &[Queued], threads: u32) -> Pick {
    let Some(next) = wave.first() else {
        return Pick::Next;
    };
    let left: u64 = wave.iter().map(|q| u64::from(q.took)).sum();
    let mut long = 0;
    for (j, q) in wave.iter().enumerate() {
        let holds_up = q.took >= LONG && u64::from(q.took) * u64::from(threads) * 5 / 4 >= left;
        if q.ready && q.may && holds_up && (q.took > wave[long].took || !wave[long].ready) {
            long = j;
        }
    }
    if long != 0 {
        return Pick::Long(long);
    }
    if next.ready {
        return Pick::Next;
    }
    match wave.iter().position(|q| q.ready && q.may) {
        Some(j) => Pick::Ready(j),
        None => Pick::Next,
    }
}

/// The phase that would have been taken before its turn if none were [`Queued::held`], where that
/// is one of those. Leaves `wave` as if none were.
fn held_back(wave: &mut [Queued], threads: u32) -> Option<usize> {
    if !wave.iter().any(|q| q.held) {
        return None;
    }
    for q in wave.iter_mut() {
        q.may |= q.held;
    }
    match pick(wave, threads) {
        Pick::Next => None,
        Pick::Long(j) | Pick::Ready(j) => wave[j].held.then_some(usize::from(wave[j].id)),
    }
}

/// Brings place `j` of the ring's rest (which begins behind `read`) to the front, the ones
/// before it each one place back, in their order.
fn bring(ring: &mut [usize], read: usize, j: usize) {
    let n = ring.len();
    let place = |k: usize| (read + 1 + k) % n;
    let one = ring[place(j)];
    for k in (0..j).rev() {
        ring[place(k + 1)] = ring[place(k)];
    }
    ring[place(0)] = one;
}

/// Whether one more of `threads` threads may leave the title's order, `ahead` of them
/// already running a phase taken before its turn.
///
/// A phase may wait inside itself for one queued before it. The title can promise that one
/// is begun: it takes them in order. A thread that keeps to the order can promise the same
/// here, so while two do, the first phase not begun is always taken and nothing waits for ever.
fn may_leave(ahead: u32, threads: u32) -> bool {
    ahead + IN_ORDER < threads
}

/// What is left of the wave at the front of the ring (`count` entries behind `read`) into
/// `wave`, and how many phases that is; 0 where the order is to be left alone.
///
/// An empty entry ends a wave: one for each thread, put in when all of the wave is queued.
/// Without one the wave is still being queued, and what is left of it not known. What lies
/// behind it (the other threads' empty entries, the next wave) is never looked at.
fn rest(
    ring: &[usize],
    read: usize,
    count: usize,
    wave: &mut [Queued],
    look: impl Fn(usize) -> Option<Queued>,
) -> usize {
    let len = ring.len();
    if !(2..=len).contains(&count) || read >= len {
        return 0;
    }
    for n in 0..count {
        let task = ring[(read + 1 + n) % len];
        if task == 0 {
            return n;
        }
        let Some(queued) = look(task) else { return 0 };
        wave[n] = queued;
    }
    0
}

/// The smoothed length, with one more measured.
fn blend(old: u32, new: u64) -> u32 {
    let new = u32::try_from(new).unwrap_or(u32::MAX).max(1);
    if old == 0 {
        new
    } else {
        ((u64::from(old) * 3 + u64::from(new)) / 4) as u32
    }
}

/// In place of the lock a recording thread takes the queue with, before it takes the next
/// phase: the lock, then the phase to take put next.
extern "system" fn lock_and_order(mutex: usize) -> usize {
    let base = BASE.load(Ordering::Relaxed);
    let Some(q) = QUEUE.get() else { return 0 };
    // SAFETY: the function the title's call names.
    let lock: extern "system" fn(usize) -> usize = unsafe { std::mem::transmute(base + q.lock) };
    let locked = lock(mutex);
    MINE.set(false);
    let threads = THREADS.load(Ordering::Relaxed);
    let Some(&moves) = MOVES.get() else { return locked };
    if !may_leave(AHEAD.load(Ordering::Acquire), threads) || !host_may() {
        return locked;
    }
    // SAFETY: the ring, its places and the phases in it are the lock's, which this thread
    // has. A phase in the ring is not begun, so its record and its data's counter live.
    unsafe {
        let count = ((base + q.count) as *const u32).read_volatile() as usize;
        let read = ((base + q.read) as *const u32).read_volatile() as usize;
        let ring = std::slice::from_raw_parts_mut((base + q.ring) as *mut usize, RING);
        let mut wave = [Queued::default(); RING];
        // (Looked at once a call, and only where a phase without a counter may move.)
        let done = OnceCell::new();
        let scans = || *done.get_or_init(|| title_scans_done(base, &q.scans));
        let n = rest(ring, read, count, &mut wave, |task| {
            let phase = (task as *const usize).read();
            if phase == 0 {
                return None;
            }
            let data = (phase as *const usize).read();
            let id = ((phase + q.phase_id) as *const u32).read() as usize & 255;
            let (may, held) = may_now(moves.may(id), data != 0, scans);
            Some(Queued {
                id: id as u8,
                may,
                held,
                // (The count of those who wait for it, below 0 once it is ready: the title's
                // thread adds one and sleeps if that is above 0.)
                ready: data == 0 || (*(data as *const AtomicI32)).load(Ordering::Acquire) < 0,
                took: TOOK[id].load(Ordering::Relaxed),
            })
        });
        if n < 2 {
            return locked;
        }
        // (The title's threads alone, also where the layer's record the lists: counted with them,
        // lighting is begun first of the whole wave, and the card's first lists come later.)
        let picked = pick(&wave[..n], threads);
        if let Some(id) = held_back(&mut wave[..n], threads)
            && HOLDING.swap(id, Ordering::Relaxed) != id
        {
            HELD.fetch_add(1, Ordering::Relaxed);
        }
        let (j, counted) = match picked {
            Pick::Next => return locked,
            Pick::Long(j) => (j, &LONGEST),
            Pick::Ready(j) => (j, &PASSED),
        };
        if usize::from(wave[j].id) == LIGHTING {
            LIT_EARLY.fetch_add(1, Ordering::Relaxed);
        }
        bring(ring, read, j);
        counted.fetch_add(1, Ordering::Relaxed);
        AHEAD.fetch_add(1, Ordering::AcqRel);
        MINE.set(true);
    }
    locked
}

/// Whether the title's list says that all the frame's scans are done; never where its code is
/// not what we know.
///
/// # Safety
/// `base` is the title's image, and the calling thread has the lock of the wave's queue with a
/// phase of the wave still in it: the list is made before the wave, and anew only after it.
unsafe fn title_scans_done(base: usize, s: &Scans) -> bool {
    if !SCANS_KNOWN.load(Ordering::Relaxed) {
        return false;
    }
    // SAFETY: the caller's word; a record in the list lives as long as its phase, the whole run.
    unsafe {
        let count = ((base + s.count) as *const u32).read_volatile() as usize;
        scans_done(count, s.most, |k| {
            let record = ((base + s.records) as *const usize).add(k).read_volatile();
            (record != 0).then(|| (*((record + s.counter) as *const AtomicI32)).load(Ordering::Acquire))
        })
    }
}

/// Whether the image at `base` holds the instructions [`Scans`] was read from.
///
/// # Safety
/// The image is mapped there and is the build the table is for.
unsafe fn scans_fit(base: usize, s: &Scans) -> bool {
    s.read.iter().chain([&s.bound]).all(|site| {
        // SAFETY: the caller's word.
        let there = unsafe { std::slice::from_raw_parts((base + site.rva) as *const u8, site.old.len()) };
        there == site.old
    })
}

/// The cycles this thread has run.
fn cycles() -> u64 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThread() -> *mut std::ffi::c_void;
        fn QueryThreadCycleTime(thread: *mut std::ffi::c_void, cycles: *mut u64) -> i32;
    }
    let mut cycles = 0;
    // SAFETY: the calling thread's pseudo-handle and a local to write.
    unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) };
    cycles
}

/// In place of a recording thread's call that runs the phase it took: the call, and what
/// the phase took.
extern "system" fn run(task: usize, context: usize, second: usize) -> u64 {
    let base = BASE.load(Ordering::Relaxed);
    let Some(q) = QUEUE.get() else { return 0 };
    // SAFETY: the title's record of the phase it is about to run.
    let id = unsafe { (((task as *const usize).read() + q.phase_id) as *const u32).read() }
        as usize
        & 255;
    // SAFETY: the function the title's call names.
    let original: extern "system" fn(usize, usize, usize) -> u64 =
        unsafe { std::mem::transmute(base + q.run) };
    let _ = HOLDING.compare_exchange(id, 0, Ordering::Relaxed, Ordering::Relaxed);
    if id == LIGHTING {
        LIT.fetch_add(1, Ordering::Relaxed);
    }
    let phase = larp_gpu::phases::begin(id as u32);
    // (The driver's part of the lighting is another thread's: `LARP_NATIVE_CARRY`.)
    let carried = larp_gpu::carry::phase(id as u32);
    let before = cycles();
    let result = original(task, context, second);
    drop(carried);
    let took = cycles().saturating_sub(before);
    drop(phase);
    // What was recorded of the phase since it last ended: the lists of the frame before, as those
    // written just now are hardly begun.
    let behind = larp_gpu::phases::recorded(id);
    let took = took + behind;
    BEHIND[id].store(blend(BEHIND[id].load(Ordering::Relaxed), behind), Ordering::Relaxed);
    TOOK[id].store(
        blend(TOOK[id].load(Ordering::Relaxed), took),
        Ordering::Relaxed,
    );
    if MINE.replace(false) {
        AHEAD.fetch_sub(1, Ordering::AcqRel);
    }
    let taken = TAKEN.fetch_add(1, Ordering::Relaxed) + 1;
    if matches!(taken, 20_000 | 100_000 | 200_000) || taken % 1_000_000 == 0 {
        tracing::info!(
            "render phases' order: of {} lightings {} were begun before their turn; {} times one was held in its turn \
             because a scan of the scene was not done",
            LIT.load(Ordering::Relaxed),
            LIT_EARLY.load(Ordering::Relaxed),
            HELD.load(Ordering::Relaxed),
        );
    }
    if matches!(taken, 20_000 | 200_000) {
        let mut longest: Vec<(u32, usize, u32)> = TOOK
            .iter()
            .zip(&BEHIND)
            .enumerate()
            .map(|(id, (t, b))| (t.load(Ordering::Relaxed), id, b.load(Ordering::Relaxed)))
            .collect();
        longest.sort_unstable_by(|a, b| b.cmp(a));
        longest.truncate(4);
        tracing::info!(
            "render phases' order: of {taken} taken, {} before their turn for their length, {} past one that was not ready; \
             the longest (million cycles, phase, of them on the layer's {} recording threads): {:?}",
            LONGEST.load(Ordering::Relaxed),
            PASSED.load(Ordering::Relaxed),
            larp_gpu::phases::recorders(),
            longest
                .iter()
                .map(|&(t, id, b)| (t / 1_000_000, id, b / 1_000_000))
                .collect::<Vec<_>>(),
        );
    }
    result
}

/// Whether phases may leave their turn as far as the setting and the title's code go, or why not.
static STATE: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();

/// That, and on this host (`larp_gpu::speedset`).
pub fn state() -> larp_gpu::speedset::State {
    const NAME: &str = "LARP_PHASE_ORDER";
    let placed = STATE.get().cloned().unwrap_or_else(|| Err("not placed".to_owned()));
    let forced = std::env::var("LARP_PHASE_ORDER_RT").is_ok_and(|v| v.trim() == "1");
    if forced { (NAME, placed) } else { larp_gpu::speedset::without_rays(NAME, placed) }
}

/// Has the title's `threads` recording threads in the image at `base` take their phases by
/// [`pick`]. Call before the title runs.
pub fn install(q: PhaseQueue, base: usize, threads: usize) {
    let value = std::env::var("LARP_PHASE_ORDER").ok();
    let (moves, why) = match Moves::asked(value.as_deref(), larp_gpu::threadpol::usable_processors()) {
        Ok(asked) => asked,
        Err(v) => {
            tracing::warn!("render phases' order: the title's own; LARP_PHASE_ORDER={v:?} is not known (0, 1, auto or all)");
            return;
        }
    };
    let Some(moves) = moves else {
        tracing::info!("render phases' order: the title's own ({why})");
        let _ = STATE.set(Err(why));
        return;
    };
    MOVES.get_or_init(|| moves);
    THREADS.store(threads as u32, Ordering::Relaxed);
    BASE.store(base, Ordering::Relaxed);
    larp_gpu::phases::count_recording();
    let q = QUEUE.get_or_init(|| q);
    // SAFETY: the table is for this exact image (its hash), mapped at `base`.
    let known = unsafe { scans_fit(base, &q.scans) };
    SCANS_KNOWN.store(known, Ordering::Relaxed);
    if !known {
        tracing::warn!(
            "render phases' order: the title's list of scans is not where the table says; the lighting is never begun \
             before its turn"
        );
    }
    // The measuring call first: alone it changes nothing.
    for (what, site, hook) in [
        (
            "the call that runs a phase",
            &q.runs,
            run as *const () as usize,
        ),
        (
            "the queue's lock",
            &q.takes,
            lock_and_order as *const () as usize,
        ),
    ] {
        // SAFETY: the table is for this exact image (its hash), mapped at `base`; the bytes
        // are compared before they are replaced, and no title code runs yet.
        if let Err(e) = unsafe { larp_loader::call_site(base + site.rva, &site.bytes, hook) } {
            tracing::warn!(
                "render phases' order: {what} at title+{:#x} not replaced: {e}; the title's own order stands",
                site.rva
            );
            return;
        }
    }
    let which = match moves {
        Moves::Read => "of lighting, sun cascades and phase 69",
        Moves::All => "of all phases",
    };
    tracing::info!("render phases' order: the longest {which} begun in time, {threads} threads ({why})");
    let _ = STATE.set(Ok(()));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wave(ms: &[(bool, f64)]) -> Vec<Queued> {
        ms.iter()
            .map(|&(ready, ms)| Queued {
                ready,
                may: true,
                took: (ms * 4e6) as u32,
                ..Default::default()
            })
            .collect()
    }

    #[test]
    fn a_phase_that_cannot_hold_the_wave_up_waits_for_its_turn() {
        // 80 ms of others before a phase of 5: six threads have them done in 13.
        let mut w = vec![(true, 2.0); 40];
        w.push((true, 5.0));
        assert_eq!(pick(&wave(&w), 6), Pick::Next);
        // A phase of 14 ms among them is begun once 105 ms are left, not before.
        w[40] = (true, 14.0);
        assert_eq!(pick(&wave(&w), 6), Pick::Long(40));
        let mut more = vec![(true, 2.0); 20];
        more.extend(w);
        assert_eq!(pick(&wave(&more), 6), Pick::Next);
    }

    #[test]
    fn the_longest_ready_one_goes_first_and_short_ones_never_move() {
        let w = wave(&[
            (true, 2.0),
            (true, 4.0),
            (false, 9.0),
            (true, 6.0),
            (true, 6.0),
        ]);
        assert_eq!(pick(&w, 6), Pick::Long(3));
        // The next one is itself the longest.
        assert_eq!(pick(&wave(&[(true, 6.0), (true, 4.0)]), 6), Pick::Next);
        // Next and long, but not ready.
        assert_eq!(pick(&wave(&[(false, 6.0), (true, 4.0)]), 6), Pick::Long(1));
        assert_eq!(pick(&wave(&[(true, 0.1), (true, 0.5)]), 6), Pick::Next);
        // Nothing known yet: the title's order.
        assert_eq!(
            pick(
                &[Queued {
                    ready: true,
                    may: true,
                    took: 0,
                    ..Default::default()
                }; 9],
                6
            ),
            Pick::Next
        );
        assert_eq!(pick(&[], 6), Pick::Next);
    }

    #[test]
    fn one_that_is_not_ready_is_passed_over_only_for_one_that_is() {
        assert_eq!(
            pick(
                &wave(&[(false, 0.5), (false, 0.5), (true, 0.2), (true, 0.3)]),
                6
            ),
            Pick::Ready(2)
        );
        assert_eq!(pick(&wave(&[(false, 0.5), (false, 9.0)]), 6), Pick::Next);
    }

    #[test]
    fn a_phase_that_may_not_leave_its_turn_never_does() {
        let mut w = wave(&[(true, 1.0), (true, 9.0), (true, 6.0), (false, 1.0)]);
        assert_eq!(pick(&w, 6), Pick::Long(1));
        w[1].may = false;
        assert_eq!(pick(&w, 6), Pick::Long(2));
        w[2].may = false;
        assert_eq!(pick(&w, 6), Pick::Next);
        // Nor past one that is not ready: the title's thread waits for that one, as it does.
        w[0].ready = false;
        assert_eq!(pick(&w, 6), Pick::Next);
        w[2].may = true;
        w[2].took = 1;
        assert_eq!(pick(&w, 6), Pick::Ready(2));
        // In its own turn it is taken like any other.
        assert_eq!(pick(&w[1..], 6), Pick::Next);
    }

    const DONE: i32 = i32::MIN;

    /// The wave as the queue's hook sees it: each phase's number, counter (`None`: it has none)
    /// and length, and the counters of the frame's scans.
    fn told(phases: &[(usize, Option<i32>, f64)], scans: &[i32]) -> Vec<Queued> {
        phases
            .iter()
            .map(|&(id, counter, ms)| {
                let done = || scans_done(scans.len(), 56, |k| Some(scans[k]));
                let (may, held) = may_now(Moves::Read.may(id), counter.is_some(), done);
                Queued {
                    ready: counter.is_none_or(|c| c < 0),
                    may,
                    took: (ms * 4e6) as u32,
                    id: id as u8,
                    held,
                }
            })
            .collect()
    }

    #[test]
    fn the_lighting_keeps_its_turn_until_every_scan_is_done() {
        // The main view's scan runs: its phases wait, and so does lighting, short or long.
        for ms in [0.2, 14.0] {
            let mut w = told(&[(66, Some(0), 2.0), (70, Some(0), 2.0), (1, None, ms)], &[0, DONE]);
            assert_eq!(pick(&w, 6), Pick::Next);
            assert_eq!(held_back(&mut w, 6), Some(LIGHTING));
        }
        // Only the sun's runs (above 0: threads sleep on it), and nothing ahead in the wave waits.
        let phases = [(66, Some(DONE), 2.0), (70, Some(DONE), 2.0), (1, None, 14.0)];
        for sun in [0, 3] {
            let mut w = told(&phases, &[DONE, sun]);
            assert_eq!(pick(&w, 6), Pick::Next);
            assert_eq!(held_back(&mut w, 6), Some(LIGHTING));
        }
        // All done, also with sleepers that have not gone on yet; and a frame without scans.
        for scans in [&[DONE, DONE + 2][..], &[]] {
            let mut w = told(&phases, scans);
            assert_eq!(pick(&w, 6), Pick::Long(2));
            assert_eq!(held_back(&mut w, 6), None);
        }
        // In its own turn it is taken, scan or no scan, as the title does.
        let mut w = told(&[(1, None, 14.0), (11, Some(DONE), 2.0)], &[0]);
        assert_eq!((pick(&w, 6), held_back(&mut w, 6)), (Pick::Next, None));
        // A cascade has the counter of its own scan and does not ask for the others.
        let mut w = told(&[(66, Some(0), 2.0), (1, None, 9.0), (25, Some(DONE), 8.0)], &[0, DONE]);
        assert_eq!(pick(&w, 6), Pick::Long(2));
        assert_eq!(held_back(&mut w, 6), Some(LIGHTING));
        // Kept there, but too short to be moved anyway: not counted.
        let mut w = told(&[(66, Some(DONE), 2.0), (1, None, 0.5)], &[0]);
        assert_eq!((pick(&w, 6), held_back(&mut w, 6)), (Pick::Next, None));
    }

    #[test]
    fn a_list_of_scans_that_makes_no_sense_counts_as_not_done() {
        assert!(scans_done(56, 56, |_| Some(-1)));
        assert!(!scans_done(57, 56, |_| Some(-1)));
        assert!(!scans_done(usize::MAX, 56, |_| unreachable!()));
        assert!(!scans_done(3, 56, |k| (k != 1).then_some(-1)));
        assert_eq!(may_now(false, false, || unreachable!()), (false, false));
        assert_eq!(may_now(true, true, || unreachable!()), (true, false));
    }

    #[test]
    fn the_title_s_list_is_read_only_where_its_code_is_the_one_known() {
        use larp_game::subrender::Site;
        // The list of two, their records (the counter at +0x20) and some code at +0x40.
        let mut record = [0i32; 10];
        record[8] = DONE;
        let (one, mut two) = (record, record);
        two[7] = 5;
        let image: [usize; 9] = [2, one.as_ptr() as usize, two.as_ptr() as usize, 0, 0, 0, 0, 0, 0x0403_0201];
        let base = image.as_ptr() as usize;
        let site = |old| Site { rva: 0x40, old };
        let mut s = Scans {
            count: 0,
            records: 8,
            most: 56,
            counter: 0x20,
            read: [site(&[1, 2]), site(&[1, 2, 3]), site(&[1])],
            bound: site(&[1, 2, 3, 4]),
        };
        // SAFETY: all of it lies in the arrays above.
        unsafe {
            assert!(!title_scans_done(base, &s), "not looked at before the code was compared");
            assert!(scans_fit(base, &s));
            SCANS_KNOWN.store(true, Ordering::Relaxed);
            assert!(title_scans_done(base, &s));
            s.counter = 0x1C;
            assert!(!title_scans_done(base, &s));
            SCANS_KNOWN.store(false, Ordering::Relaxed);
            s.bound = site(&[1, 2, 3, 5]);
            assert!(!scans_fit(base, &s));
            s.bound = site(&[1]);
            s.read[1] = site(&[2]);
            assert!(!scans_fit(base, &s));
        }
    }

    #[test]
    fn what_is_asked_says_which_phases_move() {
        let asked = |value, processors| Moves::asked(value, processors).map(|a| a.0);
        for processors in [1, 4, 8, 12, 32] {
            assert_eq!(asked(Some(" 1 "), processors), Ok(Some(Moves::Read)));
            assert_eq!(asked(Some("all"), processors), Ok(Some(Moves::All)));
            assert_eq!(asked(Some("0"), processors), Ok(None));
            for unset in [None, Some(""), Some(" ")] {
                assert_eq!(asked(unset, processors), asked(Some(DEFAULT), processors), "{unset:?}");
            }
            for unknown in ["2", "on"] {
                assert_eq!(asked(Some(unknown), processors), Err(unknown.to_owned()));
            }
        }
        let read: Vec<usize> = (0..256).filter(|&id| Moves::Read.may(id)).collect();
        assert_eq!(read, [1, 23, 24, 25, 26, 69]);
        assert!((0..256).all(|id| Moves::All.may(id)));
    }

    #[test]
    fn auto_goes_by_the_processors_and_says_why() {
        for (processors, on) in [(1, false), (4, false), (8, false), (11, false), (12, true), (16, true), (32, true)] {
            let (moves, why) = Moves::asked(Some("auto"), processors).unwrap();
            assert_eq!(moves, on.then_some(Moves::Read), "{processors}");
            assert!(why.contains(&format!("{processors} processors")) && why.contains("on from 12"), "{why}");
        }
        let why = |value| Moves::asked(value, 12).unwrap().1;
        assert!(why(Some("0")).contains("as set") && why(None).contains("nothing set"));
    }

    #[test]
    fn a_host_that_builds_structures_keeps_the_title_s_order() {
        assert_eq!([None, Some(false), Some(true)].map(|t| decide(t, false)), [UNKNOWN, YES, NO]);
        assert_eq!([None, Some(false), Some(true)].map(|t| decide(t, true)), [UNKNOWN, YES, YES]);
    }

    #[test]
    fn the_rest_keeps_its_order_across_the_rings_end() {
        for read in 0..8 {
            let mut ring = vec![0usize; 8];
            for k in 0..6 {
                ring[(read + 1 + k) % 8] = 10 + k;
            }
            bring(&mut ring, read, 4);
            let now: Vec<usize> = (0..8).map(|k| ring[(read + 1 + k) % 8]).collect();
            assert_eq!(now, [14, 10, 11, 12, 13, 15, 0, 0], "{read}");
        }
    }

    #[test]
    fn lengths_are_smoothed_from_the_first_on() {
        assert_eq!(blend(0, 800), 800);
        assert_eq!(blend(800, 400), 700);
        assert_eq!(blend(0, 0), 1);
        assert_eq!(blend(0, u64::MAX), u32::MAX);
    }

    /// The threads take phases as the queue gives them: when the wave ends.
    fn ends(mut left: Vec<Queued>, threads: usize, ordered: bool) -> u64 {
        let mut free = vec![0u64; threads];
        while !left.is_empty() {
            let at = (0..threads).min_by_key(|&t| free[t]).unwrap();
            let j = match pick(&left, threads as u32) {
                Pick::Long(j) | Pick::Ready(j) if ordered => j,
                _ => 0,
            };
            free[at] += u64::from(left.remove(j).took);
        }
        free.into_iter().max().unwrap()
    }

    #[test]
    fn a_wave_with_its_longest_phase_late_ends_near_the_even_split() {
        // The parallel phases of a street by day, in ms, as they are queued.
        let ms = [
            3.2, 6.0, 1.0, 2.3, 7.3, 7.4, 4.9, 2.5, 3.6, 4.1, 3.7, 1.3, 2.5, 2.5, 2.5, 2.5, 3.2,
            4.6, 3.8, 4.6, 3.6, 3.0, 14.8, 1.7, 12.4, 1.9, 6.8, 1.4, 1.4, 2.9,
        ];
        let w = wave(&ms.map(|ms| (true, ms)));
        let even = w.iter().map(|q| u64::from(q.took)).sum::<u64>() / 6;
        let (title, ours) = (ends(w.clone(), 6, false), ends(w, 6, true));
        assert!(ours * 100 <= even * 106, "{ours} against {even}");
        assert!(title * 100 >= even * 115, "{title} against {even}");
    }

    /// Every phase known, ready and a millisecond long.
    fn known(task: usize) -> Option<Queued> {
        (task != 99).then_some(Queued {
            ready: true,
            may: true,
            took: 4_000_000,
            ..Default::default()
        })
    }

    #[test]
    fn a_wave_still_being_queued_and_a_ring_that_makes_no_sense_are_left_alone() {
        let mut wave = [Queued::default(); 8];
        let ring = [0, 11, 12, 13, 0, 0, 0, 0];
        // Three phases queued, no empty entry yet.
        assert_eq!(rest(&ring, 0, 3, &mut wave, known), 0);
        assert_eq!(rest(&ring, 0, 4, &mut wave, known), 3);
        assert_eq!(rest(&ring, 0, 1, &mut wave, known), 0);
        assert_eq!(rest(&ring, 0, 9, &mut wave, known), 0);
        assert_eq!(rest(&ring, 8, 4, &mut wave, known), 0);
        // A task whose phase is gone.
        assert_eq!(
            rest(&[0, 11, 99, 13, 0, 0, 0, 0], 0, 4, &mut wave, known),
            0
        );
    }

    #[test]
    fn what_ends_a_wave_or_a_thread_is_never_passed() {
        let mut wave = [Queued::default(); 8];
        // Two phases, the threads' empty entries, the first phase of the next wave.
        let ring = [21, 0, 0, 0, 11, 12, 0, 0];
        assert_eq!(rest(&ring, 3, 7, &mut wave, known), 2);
        // An empty entry at the front (a wave's end, or the threads told to go).
        assert_eq!(rest(&ring, 5, 4, &mut wave, known), 0);
        assert_eq!(rest(&[0; 8], 0, 6, &mut wave, known), 0);
    }

    #[test]
    fn a_phase_that_is_never_ready_holds_up_only_who_takes_it() {
        // All others are taken past it, and what is left is the title's own wait.
        let mut left = wave(&[(false, 9.0), (true, 2.0), (true, 0.2), (true, 3.0)]);
        while left.len() > 1 {
            let j = match pick(&left, 6) {
                Pick::Long(j) | Pick::Ready(j) => j,
                Pick::Next => 0,
            };
            assert!(left.remove(j).ready);
        }
        assert_eq!(pick(&left, 6), Pick::Next);
    }

    #[test]
    fn two_threads_keep_to_the_order_whatever_the_count() {
        for threads in 0..=8 {
            let leave = (0..9).filter(|&ahead| may_leave(ahead, threads)).count() as u32;
            assert_eq!(leave, threads.saturating_sub(IN_ORDER), "{threads}");
        }
    }

    /// The next of a row of numbers with no pattern to speak of.
    fn some(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    #[test]
    fn a_phase_may_wait_inside_itself_for_any_queued_before_it() {
        let mut seed = 0x9E37_79B9_7F4A_7C15;
        let mut moved = 0;
        for round in 0..3000 {
            let threads = 3 + round % 6;
            let n = 2 + (some(&mut seed) % 30) as usize;
            let all: Vec<(Queued, Option<usize>)> = (0..n)
                .map(|k| {
                    let took = (some(&mut seed) % 40_000_000) as u32;
                    let waits =
                        (k > 0 && some(&mut seed) % 2 == 0).then(|| some(&mut seed) as usize % k);
                    (Queued { ready: true, may: some(&mut seed) % 4 != 0, took, ..Default::default() }, waits)
                })
                .collect();
            let mut left: Vec<usize> = (0..n).collect();
            let mut done = vec![false; n];
            // What each thread runs, and whether it took it before its turn.
            let mut runs: Vec<Option<(usize, bool)>> = vec![None; threads];
            while done.iter().any(|d| !d) {
                for t in 0..threads {
                    if runs[t].is_some() || left.is_empty() {
                        continue;
                    }
                    let ahead = runs.iter().flatten().filter(|r| r.1).count() as u32;
                    let w: Vec<Queued> = left.iter().map(|&k| all[k].0).collect();
                    let j = match pick(&w, threads as u32) {
                        Pick::Long(j) | Pick::Ready(j) if may_leave(ahead, threads as u32) => j,
                        _ => 0,
                    };
                    moved += usize::from(j > 0);
                    runs[t] = Some((left.remove(j), j > 0));
                }
                // One phase that waits for nothing any more ends, whichever.
                let able: Vec<usize> = (0..threads)
                    .filter(|&t| runs[t].is_some_and(|(k, _)| all[k].1.is_none_or(|on| done[on])))
                    .collect();
                assert!(!able.is_empty(), "round {round}: every thread waits");
                let t = able[some(&mut seed) as usize % able.len()];
                done[runs[t].take().unwrap().0] = true;
            }
        }
        assert!(moved > 1000, "{moved}");
    }

    #[test]
    fn no_count_of_threads_makes_a_street_wave_longer() {
        let ms = [
            3.2, 6.0, 1.0, 2.3, 7.3, 7.4, 4.9, 2.5, 3.6, 4.1, 3.7, 1.3, 2.5, 2.5, 2.5, 2.5, 3.2,
            4.6, 3.8, 4.6, 3.6, 3.0, 14.8, 1.7, 12.4, 1.9, 6.8, 1.4, 1.4, 2.9,
        ];
        let w = wave(&ms.map(|ms| (true, ms)));
        for threads in 3..=8 {
            let (title, ours) = (
                ends(w.clone(), threads, false),
                ends(w.clone(), threads, true),
            );
            assert!(ours <= title, "{threads} threads: {ours} against {title}");
        }
        // Lists only written down on these threads: phases too short to be moved.
        let short = wave(&ms.map(|ms| (true, ms / 20.0)));
        assert_eq!(ends(short.clone(), 8, false), ends(short, 8, true));
    }
}
