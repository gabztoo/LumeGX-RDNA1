//! Long unpacks give way to the title while their read is young (`LARP_DSTORAGE_YOUNG_BELOW`, on; `0`: off).
//!
//! A few reads in a hundred unpack 256 KB or more, for milliseconds each, and make up most of what the
//! workers take of the processors. With every processor busy they stand beside the title's jobs and the
//! recorders at the same priority, though most of what they unpack is of use only a while later. So such
//! an unpack runs below normal, and only it: the reading before it, all shorter reads and what is told
//! the title afterwards stay at normal.
//!
//! Below normal for good the title had its data after 106 ms in place of 15, and in 1.0.11 and 1.0.12
//! textures came late. Hence three bounds:
//! - three workers of four at most are lowered at once: the others take what comes, the sound's too;
//! - a read is young until [`limit`] after the title sent it, its wait for a worker counted. An older one
//!   is not lowered: where reads stand in line all go on as without this;
//! - a lowered one is raised as its read gets that old, by a thread that does nothing else. (Not by the
//!   other workers: each may be waiting for a slow drive.)
//!
//! So a read is late by the limit at most, and what stands behind it runs at normal once it is as old.
//! The limit is about what a read waits for a worker without this, 9 to 20 ms on average in the city.
//!
//! Not on 8 processors or fewer: behind the jobs, the recorders and the sound none is left there. No
//! priority is raised above what it was, so nothing new comes before a recording thread at normal.
//!
//! With turns ([`larp_core::turns`]) the frame's time is told for both sides, the lateness only in part:
//! a line of reads grown on one side is still there on the other. For that a whole run each is needed.
//!
//! Which read a worker takes, and when, is not touched: the order of the queues is as without this.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, GetThreadPriority, OpenThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
    THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_NORMAL, THREAD_SET_INFORMATION,
};

use super::Stamp;

/// What is long: a destination of so many bytes.
const LONG: u32 = 256 << 10;
/// How old a read is young, in ms, if the switch names no number.
const YOUNG_MS: u64 = 20;

/// `LARP_DSTORAGE_YOUNG_BELOW`: `0`, `1`, a number of ms from 5 to 50, `turns`, `turns:<ms>`.
static SWITCH: larp_core::turns::Switch = larp_core::turns::Switch::new("LARP_DSTORAGE_YOUNG_BELOW", true);

fn limit_by(value: &str) -> Duration {
    Duration::from_millis(match value.rsplit(':').next().and_then(|n| n.trim().parse().ok()) {
        None | Some(0 | 1) => YOUNG_MS,
        Some(n) => n.clamp(5, 50),
    })
}

/// How long a read is young.
fn limit() -> Duration {
    static LIMIT: OnceLock<Duration> = OnceLock::new();
    *LIMIT.get_or_init(|| limit_by(&std::env::var("LARP_DSTORAGE_YOUNG_BELOW").unwrap_or_default()))
}

/// A worker below normal now: its handle, the priority it had, and until when.
struct Low {
    thread: usize,
    base: i32,
    until: Instant,
    /// Said before it is raised, and looked at by the worker after it went low ([`Below::now`]).
    raised: Arc<AtomicBool>,
}

/// The workers below normal.
struct Lowered {
    /// How many may be at once.
    most: usize,
    low: Vec<Low>,
}

impl Lowered {
    /// `thread` may be lowered now for a read of this `age`, which is young for `limit`.
    fn take(&mut self, thread: usize, base: i32, age: Duration, limit: Duration, now: Instant) -> bool {
        let room = self.low.iter().filter(|l| !l.raised.load(SeqCst)).count() < self.most;
        let may = room && age < limit;
        if may {
            self.low.push(Low { thread, base, until: now + (limit - age), raised: Arc::default() });
        }
        may
    }

    /// `thread`'s unpack is over. Whether it was raised in it.
    fn done(&mut self, thread: usize) -> bool {
        let at = self.low.iter().position(|l| l.thread == thread);
        at.is_some_and(|at| self.low.swap_remove(at).raised.load(SeqCst))
    }

    /// Those whose read is young no more by `now`, each once, with the priority to give back.
    fn due(&self, now: Instant) -> Vec<(usize, i32)> {
        let due = self.low.iter().filter(|l| !l.raised.load(SeqCst) && now >= l.until);
        due.map(|l| {
            l.raised.store(true, SeqCst);
            (l.thread, l.base)
        })
        .collect()
    }

    /// When the next one is not.
    fn next(&self) -> Option<Instant> {
        self.low.iter().filter(|l| !l.raised.load(SeqCst)).map(|l| l.until).min()
    }
}

static LOWERED: OnceLock<Mutex<Lowered>> = OnceLock::new();
/// One was lowered while nobody kept the time.
static KEEP: Condvar = Condvar::new();
/// Unpacks lowered and those of them raised again, for the minute's line.
static COUNTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// Off and on, for the same line: reads begun, their microseconds of waiting for a worker, those of
/// 50 ms or more and those of 100.
static WAITS: [[AtomicU64; 4]; 2] = [const { [const { AtomicU64::new(0) }; 4] }; 2];

thread_local! {
    /// This worker's handle, and when the read it runs was submitted.
    static WORKER: Cell<usize> = const { Cell::new(0) };
    static QUEUED: Cell<Option<Stamp>> = const { Cell::new(None) };
}

fn lock(l: &Mutex<Lowered>) -> MutexGuard<'_, Lowered> {
    l.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether it is on at any time of this run, on `processors` processors.
pub(super) fn asked(processors: usize) -> bool {
    if !SWITCH.ever() {
        return false;
    }
    if !enough(processors) {
        tracing::info!(processors, "dstorage: unpacking stays at normal priority, as 8 processors leave none behind the title (LARP_DSTORAGE_YOUNG_BELOW)");
        return false;
    }
    true
}

fn enough(processors: usize) -> bool {
    processors > 8
}

/// How many of `workers` may be below normal at once: at least one never is.
fn most_of(workers: usize) -> usize {
    workers * 3 / 4
}

/// Turns it on for `workers` workers. `false`: the thread that raises them could not start, and
/// none is lowered.
pub(super) fn begin(workers: usize) -> bool {
    let most = most_of(workers);
    let started = most > 0 && std::thread::Builder::new().name("dstorage raise".into()).spawn(keep).is_ok();
    if started {
        let _ = LOWERED.set(Mutex::new(Lowered { most, low: Vec::new() }));
    }
    started
}

/// Raises those whose read is young no more.
fn keep() {
    // SAFETY: this thread's own priority. (With every processor busy it is the one that must run.)
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) };
    let lowered = loop {
        match LOWERED.get() {
            Some(lowered) => break lowered,
            None => std::thread::sleep(Duration::from_millis(1)),
        }
    };
    let mut l = lock(lowered);
    loop {
        for (thread, base) in l.due(Instant::now()) {
            // SAFETY: a worker's handle, never closed.
            unsafe { SetThreadPriority(thread as _, base) };
        }
        l = match l.next() {
            Some(next) => KEEP.wait_timeout(l, next.saturating_duration_since(Instant::now())).map_or_else(|e| e.into_inner().0, |r| r.0),
            None => KEEP.wait(l).unwrap_or_else(|e| e.into_inner()),
        };
    }
}

/// The calling thread is a worker.
pub(super) fn worker() {
    if LOWERED.get().is_some() {
        // SAFETY: a handle of the calling thread's own, kept for the process's life.
        WORKER.set(unsafe { OpenThread(THREAD_SET_INFORMATION, 0, GetCurrentThreadId()) } as usize);
    }
}

/// The calling worker runs a read submitted at `queued`, which `waited` so long for its first worker.
pub(super) fn runs(queued: Stamp, waited: Duration) {
    if LOWERED.get().is_none() {
        return;
    }
    QUEUED.set(Some(queued));
    let side = &WAITS[usize::from(SWITCH.on())];
    let ms = waited.as_millis();
    for (sum, n) in side.iter().zip([1, waited.as_micros() as u64, u64::from(ms >= 50), u64::from(ms >= 100)]) {
        sum.fetch_add(n, Relaxed);
    }
}

/// Runs `f`, which unpacks `size` bytes: below normal if that is long and it may be.
pub(super) fn unpacking<T>(size: u32, f: impl FnOnce() -> T) -> T {
    let _low = (size >= LONG).then(Below::now).flatten();
    f()
}

/// The calling worker is below normal until this goes, or until [`keep`] raises it.
struct Below {
    thread: usize,
    base: i32,
    lowered: &'static Mutex<Lowered>,
}

impl Below {
    fn now() -> Option<Below> {
        let (lowered, thread, queued) = (LOWERED.get()?, WORKER.get(), QUEUED.get()?);
        if thread == 0 || !SWITCH.on() {
            return None;
        }
        // SAFETY: this thread's own priority.
        let base = unsafe { GetThreadPriority(GetCurrentThread()) };
        // (One the thread policy has below normal already is left alone.)
        if !(THREAD_PRIORITY_NORMAL..=THREAD_PRIORITY_ABOVE_NORMAL).contains(&base) {
            return None;
        }
        let raised = {
            let mut l = lock(lowered);
            let kept = l.next();
            if !l.take(thread, base, queued.elapsed(), limit(), Instant::now()) {
                return None;
            }
            // (Nobody keeps the time, or for a later one: an older read's end comes first.)
            if kept.is_none_or(|kept| l.next().is_some_and(|next| next < kept)) {
                KEEP.notify_one();
            }
            l.low.last()?.raised.clone()
        };
        COUNTS[0].fetch_add(1, Relaxed);
        let below = Below { thread, base, lowered };
        // After the lock, which is not to be held below normal.
        #[cfg(test)]
        tests::before_low();
        // SAFETY: as above.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
        // [`keep`] may have raised it before that: it says so first, so either this sees it, or the
        // raise is still to come. (With no lock, for the reason above.)
        if raised.load(SeqCst) {
            // SAFETY: as above.
            unsafe { SetThreadPriority(GetCurrentThread(), base) };
        }
        Some(below)
    }
}

impl Drop for Below {
    fn drop(&mut self) {
        // SAFETY: this thread's own priority. (Before the lock, for the same reason.)
        unsafe { SetThreadPriority(GetCurrentThread(), self.base) };
        if lock(self.lowered).done(self.thread) {
            COUNTS[1].fetch_add(1, Relaxed);
        }
    }
}

/// For the minute's line: nothing where it is off.
pub(super) fn said() -> String {
    if LOWERED.get().is_none() {
        return String::new();
    }
    let [lowered, raised] = COUNTS.each_ref().map(|c| c.swap(0, Relaxed));
    let mut line = format!("; long unpacks below normal priority: {lowered}, raised as their read was {} ms old: {raised}", limit().as_millis());
    for (name, side) in ["at normal", "with it"].iter().zip(&WAITS) {
        let [reads, us, over_50, over_100] = side.each_ref().map(|c| c.swap(0, Relaxed));
        if reads != 0 {
            line += &format!("; {name} {reads} reads waited {:.1} ms each for a worker, {over_50} of them 50 ms or more, {over_100} 100", us as f64 / 1e3 / reads as f64);
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// How long this worker is without a processor between its place in the list and its low priority.
        static OFF: Cell<Duration> = const { Cell::new(Duration::ZERO) };
    }
    pub(super) fn before_low() {
        std::thread::sleep(OFF.take());
    }

    const MS: Duration = Duration::from_millis(1);
    const OLD: Duration = Duration::from_millis(20);

    #[test]
    fn the_age_and_the_processors_are_bounded() {
        for (value, ms) in [("", 20), ("1", 20), ("turns", 20), ("turns:35", 35), ("12", 12), ("2", 5), ("900", 50)] {
            assert_eq!(limit_by(value), ms * MS, "{value}");
        }
        assert!(enough(12) && enough(32) && !enough(8) && !enough(4));
    }

    #[test]
    fn one_worker_at_least_is_never_lowered() {
        assert_eq!([1, 2, 3, 4, 8, 12].map(most_of), [0, 1, 2, 3, 6, 9]);
        let now = Instant::now();
        let mut l = Lowered { most: 3, low: Vec::new() };
        assert_eq!([1, 2, 3, 4].map(|t| l.take(t, 0, MS, OLD, now)), [true, true, true, false]);
        assert!(!l.done(2));
        assert!(l.take(4, 0, MS, OLD, now), "one is done, the next may");
        assert!(!l.done(9), "one that never was low");
        assert_eq!(l.low.len(), 3);
    }

    #[test]
    fn what_has_waited_is_not_lowered_and_what_is_low_too_long_is_raised_once() {
        let now = Instant::now();
        let mut l = Lowered { most: 2, low: Vec::new() };
        assert!(!l.take(1, 0, OLD, OLD, now) && l.next().is_none());
        // One that waited 4 ms is low for 16; one that comes later and waited 15, for 5: it is due first.
        assert!(l.take(1, 0, 4 * MS, OLD, now) && l.next() == Some(now + 16 * MS));
        assert!(l.take(2, 1, 15 * MS, OLD, now + 2 * MS) && l.next() == Some(now + 7 * MS));
        assert!(l.due(now + 6 * MS).is_empty());
        assert_eq!(l.due(now + 7 * MS), [(2, 1)]);
        assert_eq!(l.next(), Some(now + 16 * MS));
        assert!(l.take(3, 0, MS, OLD, now + 10 * MS), "the raised one leaves its place");
        assert_eq!(l.due(now + 500 * MS), [(1, 0), (3, 0)]);
        assert!(l.due(now + 500 * MS).is_empty() && l.next().is_none());
        assert!(l.done(1) && l.low.len() == 2);
    }

    /// With the threads themselves: lowered in a long unpack alone, raised in one that goes on, and as
    /// before after it, also when it panics.
    #[test]
    fn a_worker_is_lowered_for_a_long_unpack_alone() {
        SWITCH.set(true);
        assert!(begin(4));
        // SAFETY: the calling thread's own priority.
        let priority = || unsafe { GetThreadPriority(GetCurrentThread()) };
        std::thread::spawn(move || {
            assert_eq!(unpacking(LONG, priority), 0, "no worker");
            worker();
            assert_eq!(unpacking(LONG, priority), 0, "no read of the queues");
            runs(Stamp::now(), MS);
            assert_eq!(unpacking(LONG - 1, priority), 0);
            // (On a busy PC the read may be too old by now: it is submitted again.)
            assert!((0..100).any(|_| { runs(Stamp::now(), MS); unpacking(LONG, priority) == -1 }));
            assert_eq!(priority(), 0);
            runs(Stamp::now(), MS);
            let raised = unpacking(LONG, || {
                let began = Instant::now();
                while priority() == -1 && began.elapsed() < Duration::from_secs(20) {
                    std::thread::sleep(MS);
                }
                priority()
            });
            assert_eq!(raised, 0);
            // Raised before it was low: it is not low for the rest.
            assert!((0..100).any(|_| {
                let before = COUNTS[0].load(Relaxed);
                runs(Stamp::now(), MS);
                OFF.set(200 * MS);
                let raised = unpacking(LONG, priority);
                let lowered = COUNTS[0].load(Relaxed) > before;
                assert_eq!(raised, 0, "low for the whole unpack");
                lowered
            }));
            OFF.set(Duration::ZERO);
            runs(Stamp::now(), MS);
            let panicked = std::panic::catch_unwind(|| unpacking(LONG, || panic!("on purpose")));
            assert!(panicked.is_err() && priority() == 0);
            SWITCH.set(false);
            runs(Stamp::now(), 60 * MS);
            assert_eq!(unpacking(LONG, priority), 0, "off by its turn");
            SWITCH.set(true);
            // SAFETY: as above.
            unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
            runs(Stamp::now(), MS);
            assert_eq!(unpacking(LONG, priority), -1);
            assert_eq!(priority(), -1, "one that was low stays so");
        })
        .join()
        .unwrap();
        assert!(lock(LOWERED.get().unwrap()).low.is_empty());
        let line = said();
        assert!(line.starts_with("; long unpacks below normal priority: "), "{line}");
        assert!(line.contains("at normal 1 reads waited 60.0 ms each for a worker, 1 of them 50 ms or more, 0 100; with it "), "{line}");
    }
}
