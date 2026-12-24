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
//! Only the taking is reordered. The render thread submits the phases' lists in the order it
//! queued them, whichever was recorded first, so the card runs what it ran before.
//!
//! How long a phase takes is what it took in the frames before: the cycles its thread ran in
//! it, by the phase's number, smoothed. A wrong figure costs time, never a picture.
//! Off unless `LARP_PHASE_ORDER=1` asks for it.

use std::cell::Cell;
use std::sync::atomic::{AtomicI32, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use larp_game::subrender::PhaseQueue;

/// The ring of queued phases has this many places.
const RING: usize = 128;
/// Threads that always keep to the title's order.
const IN_ORDER: u32 = 2;
/// A phase shorter than this (cycles, about a millisecond) is left where it is.
const LONG: u32 = 3_500_000;

/// Where the image is; 0 while nothing is placed.
static BASE: AtomicUsize = AtomicUsize::new(0);
static QUEUE: std::sync::OnceLock<PhaseQueue> = std::sync::OnceLock::new();
static THREADS: AtomicU32 = AtomicU32::new(0);
/// Cycles a phase takes, by its number (0: not known yet).
static TOOK: [AtomicU32; 256] = [const { AtomicU32::new(0) }; 256];
/// Phases taken before their turn that still run.
static AHEAD: AtomicU32 = AtomicU32::new(0);
/// Phases taken; of them for their length, and past one that was not ready.
static TAKEN: AtomicU64 = AtomicU64::new(0);
static LONGEST: AtomicU64 = AtomicU64::new(0);
static PASSED: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// Whether the phase this thread took was taken before its turn.
    static MINE: Cell<bool> = const { Cell::new(false) };
}

/// A queued phase: whether its data is ready, and the cycles it takes.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct Queued {
    ready: bool,
    took: u32,
}

/// Why a phase is taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pick {
    /// The next one, as the title does.
    Next,
    /// Phase `.0` of the wave's rest: begun later, it would end after the others.
    Long(usize),
    /// Phase `.0`: the first that is ready, the next one is not.
    Ready(usize),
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
        if q.ready && holds_up && (q.took > wave[long].took || !wave[long].ready) {
            long = j;
        }
    }
    if long != 0 {
        return Pick::Long(long);
    }
    if next.ready {
        return Pick::Next;
    }
    match wave.iter().position(|q| q.ready) {
        Some(j) => Pick::Ready(j),
        None => Pick::Next,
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
    if !may_leave(AHEAD.load(Ordering::Acquire), threads) {
        return locked;
    }
    // SAFETY: the ring, its places and the phases in it are the lock's, which this thread
    // has. A phase in the ring is not begun, so its record and its data's counter live.
    unsafe {
        let count = ((base + q.count) as *const u32).read_volatile() as usize;
        let read = ((base + q.read) as *const u32).read_volatile() as usize;
        let ring = std::slice::from_raw_parts_mut((base + q.ring) as *mut usize, RING);
        let mut wave = [Queued::default(); RING];
        let n = rest(ring, read, count, &mut wave, |task| {
            let phase = (task as *const usize).read();
            if phase == 0 {
                return None;
            }
            let data = (phase as *const usize).read();
            let id = ((phase + q.phase_id) as *const u32).read();
            Some(Queued {
                // (The count of those who wait for it, below 0 once it is ready: the title's
                // thread adds one and sleeps if that is above 0.)
                ready: data == 0 || (*(data as *const AtomicI32)).load(Ordering::Acquire) < 0,
                took: TOOK[id as usize & 255].load(Ordering::Relaxed),
            })
        });
        if n < 2 {
            return locked;
        }
        let (j, counted) = match pick(&wave[..n], threads) {
            Pick::Next => return locked,
            Pick::Long(j) => (j, &LONGEST),
            Pick::Ready(j) => (j, &PASSED),
        };
        bring(ring, read, j);
        counted.fetch_add(1, Ordering::Relaxed);
        AHEAD.fetch_add(1, Ordering::AcqRel);
        MINE.set(true);
    }
    locked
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
    let before = cycles();
    let result = original(task, context, second);
    let took = cycles().saturating_sub(before);
    TOOK[id].store(
        blend(TOOK[id].load(Ordering::Relaxed), took),
        Ordering::Relaxed,
    );
    if MINE.replace(false) {
        AHEAD.fetch_sub(1, Ordering::AcqRel);
    }
    let taken = TAKEN.fetch_add(1, Ordering::Relaxed) + 1;
    if matches!(taken, 20_000 | 200_000) {
        let mut longest: Vec<(u32, usize)> = TOOK
            .iter()
            .enumerate()
            .map(|(id, t)| (t.load(Ordering::Relaxed), id))
            .collect();
        longest.sort_unstable_by(|a, b| b.cmp(a));
        longest.truncate(4);
        tracing::info!(
            "render phases' order: of {taken} taken, {} before their turn for their length, {} past one that was not ready; \
             the longest (million cycles, phase): {:?}",
            LONGEST.load(Ordering::Relaxed),
            PASSED.load(Ordering::Relaxed),
            longest
                .iter()
                .map(|&(t, id)| (t / 1_000_000, id))
                .collect::<Vec<_>>(),
        );
    }
    result
}

/// Has the title's `threads` recording threads in the image at `base` take their phases by
/// [`pick`]. Call before the title runs.
pub fn install(q: PhaseQueue, base: usize, threads: usize) {
    if std::env::var("LARP_PHASE_ORDER").map_or(true, |v| v.trim() != "1") {
        tracing::info!("render phases' order: the title's own (LARP_PHASE_ORDER=1 changes it)");
        return;
    }
    THREADS.store(threads as u32, Ordering::Relaxed);
    BASE.store(base, Ordering::Relaxed);
    let q = QUEUE.get_or_init(|| q);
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
    tracing::info!("render phases' order: the longest begun in time, {threads} threads");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wave(ms: &[(bool, f64)]) -> Vec<Queued> {
        ms.iter()
            .map(|&(ready, ms)| Queued {
                ready,
                took: (ms * 4e6) as u32,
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
                    took: 0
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
            took: 4_000_000,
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
                    (Queued { ready: true, took }, waits)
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
