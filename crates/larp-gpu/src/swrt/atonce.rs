//! The tree whole at once (`LARP_SWRT_AT_ONCE`, on; 0: as before): after a cut, a load or a jump all that is near the camera is read and
//! built on several threads, and the probes' pass waits for it, [`FIRST`] in the first frame and [`FRAME`] in others at most. Light without our rays in the meantime was
//! another light, which a player saw go over into theirs.
//!
//! The pass waits only for a round over what the title had told before the wait began, so never for a later frame; it gives up as soon as
//! our thread lacks upload memory, which comes back only when a list has run; and it holds none of our locks while it waits.

use super::lock;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on_or("LARP_SWRT_AT_ONCE", true))
}

/// The longest the first frame after a cut waits, any other, and all together in any [`AGAIN`], however many cuts there are.
const FIRST: Duration = Duration::from_millis(300);
const FRAME: Duration = Duration::from_millis(100);
const ALL: Duration = Duration::from_millis(1500);
/// The longest a frame waits for where vehicles and people are in it.
const BODIES: Duration = Duration::from_millis(3);
/// How long after a cut what is near is wanted at once: the title lists a new place over several frames.
const LASTS: Duration = Duration::from_secs(2);
/// A tree that is missing without a cut (the first picture after a load) counts as one, but not again sooner than this.
const AGAIN: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Bell {
    /// Scenes told by the title's thread, and the last one our thread has gone through and found nothing near missing.
    told: u64,
    done: u64,
    /// The last scene it has gone through, whatever is missing; whether something that moves by itself is near.
    gone: u64,
    bodies: bool,
    /// Frames since the last line that waited for the places of bodies, those that waited in vain, and the oldest places used, in frames.
    short: [u32; 3],
    /// Since when all is wanted at once.
    since: Option<Instant>,
    /// Our thread waits for upload memory.
    starved: bool,
    /// What the frames waited since then: in all, the longest, how many.
    waited: Duration,
    longest: Duration,
    frames: u32,
    /// The waits of the last [`AGAIN`]: when, and how long.
    spent: Vec<(Instant, Duration)>,
    /// Since then nothing has been said of it in the log.
    unsaid: bool,
}
impl Bell {
    fn hurried(&self, now: Instant) -> bool {
        self.since.is_some_and(|s| now.saturating_duration_since(s) < LASTS)
    }
    fn begin(&mut self, now: Instant) {
        (self.since, self.waited, self.longest, self.frames, self.unsaid) = (Some(now), Duration::ZERO, Duration::ZERO, 0, true);
    }
}
static BELL: Mutex<Bell> =
    Mutex::new(Bell { told: 0, done: 0, gone: 0, bodies: false, short: [0; 3], since: None, starved: false, waited: Duration::ZERO, longest: Duration::ZERO, frames: 0, spent: Vec::new(), unsaid: false });
static RUNG: Condvar = Condvar::new();

/// The title told a scene (`cut`: its camera is elsewhere): its number.
pub(super) fn told(cut: bool) -> u64 {
    let mut b = lock(&BELL);
    b.told += 1;
    if cut && on() {
        b.begin(Instant::now());
        RUNG.notify_all();
    }
    b.told
}
/// Whether all that is near is wanted at once now.
pub(super) fn hurried() -> bool {
    lock(&BELL).hurried(Instant::now())
}
pub(crate) fn hurries() -> bool {
    on() && hurried()
}
/// What is left of the time that the first frame after a cut waits, less what it takes to send and to copy; none once that frame is through.
pub(super) fn spare() -> Option<Duration> {
    let b = lock(&BELL);
    if b.frames != 0 || !on() {
        return None;
    }
    b.since.and_then(|s| (FIRST * 4 / 5).checked_sub(s.elapsed())).filter(|t| *t > Duration::from_millis(5))
}
/// Our thread lacks upload memory, or has it again.
pub(super) fn starves(starved: bool) {
    let mut b = lock(&BELL);
    if b.starved != starved {
        b.starved = starved;
        RUNG.notify_all();
    }
}
/// A round over the scenes up to `upto` is over; `whole`: nothing near is missing that can be had.
pub(super) fn round(upto: u64, whole: bool, bodies: bool) {
    let mut b = lock(&BELL);
    (b.gone, b.bodies) = (b.gone.max(upto), bodies);
    if whole {
        b.done = b.done.max(upto);
    }
    RUNG.notify_all();
}
/// Our thread rests for `rest`, or until all is wanted at once.
pub(super) fn rest(rest: Duration) {
    let until = Instant::now() + rest;
    let mut b = lock(&BELL);
    loop {
        let now = Instant::now();
        if now >= until || b.hurried(now) {
            return;
        }
        b = RUNG.wait_timeout(b, until - now).unwrap_or_else(|e| e.into_inner()).0;
    }
}
/// How the frames had the places of vehicles and people, for the log.
pub(super) fn places() -> String {
    let [waited, late, old] = std::mem::take(&mut lock(&BELL).short);
    format!("{waited} frames waited for the places of what moves, {late} had older ones, {old} frames old at most")
}
/// What the frames waited, once everything stands or the time is over: in all and the longest, in milliseconds, and how many.
pub(super) fn to_say() -> Option<(f32, f32, u32, f32)> {
    let mut b = lock(&BELL);
    let since = b.since?;
    (b.unsaid && !b.hurried(Instant::now())).then(|| {
        b.unsaid = false;
        (b.waited.as_secs_f32() * 1e3, b.longest.as_secs_f32() * 1e3, b.frames, since.elapsed().as_secs_f32())
    })
}

/// In the probes' pass, before it asks whether a tree stands (`ready`): waits while all is wanted at once and the scenes told so far
/// are not gone through. `copy` records what has come.
pub(crate) fn wait(ready: bool, copy: impl FnMut()) {
    if on() && !super::ended() && super::buffer().is_some() {
        waits(ready, copy);
    }
}
fn waits(ready: bool, mut copy: impl FnMut()) {
    let from = Instant::now();
    let mut b = lock(&BELL);
    if !ready && b.told > 0 && b.since.is_none_or(|s| from.saturating_duration_since(s) > AGAIN) {
        b.begin(from);
        RUNG.notify_all();
    }
    if !b.hurried(from) {
        // (With somebody near a moment for the round of this very frame, or they stand where they were in the one before.)
        // (Not where our thread is a scene behind already: it would not be through in time.)
        let told = b.told;
        if b.bodies && b.gone < told {
            if b.gone + 1 == told {
                b.short[0] += 1;
                while b.gone < told && from.elapsed() < BODIES {
                    b = RUNG.wait_timeout(b, BODIES.saturating_sub(from.elapsed())).unwrap_or_else(|e| e.into_inner()).0;
                }
            }
            let old = told.saturating_sub(b.gone) as u32;
            b.short[1] += u32::from(old > 0);
            b.short[2] = b.short[2].max(old);
        }
        return;
    }
    b.spent.retain(|(at, _)| from.saturating_duration_since(*at) < AGAIN);
    let told = b.told;
    let most = if b.frames == 0 { FIRST } else { FRAME }.min(ALL.saturating_sub(b.spent.iter().map(|w| w.1).sum()));
    let goes_on = |b: &Bell| b.done < told && !b.starved && from.elapsed() < most;
    if !goes_on(&b) {
        return;
    }
    while goes_on(&b) {
        let left = most.saturating_sub(from.elapsed()).min(Duration::from_millis(2));
        b = RUNG.wait_timeout(b, left).unwrap_or_else(|e| e.into_inner()).0;
        drop(b);
        copy();
        b = lock(&BELL);
    }
    // (The copies of what came last are in the time told.)
    drop(b);
    copy();
    b = lock(&BELL);
    let took = from.elapsed();
    b.waited += took;
    b.spent.push((from, took));
    b.longest = b.longest.max(took);
    b.frames += 1;
}

/// How many threads build: half the processor's while all is wanted at once, else a few.
pub(super) fn hands(hurry: bool) -> usize {
    static ALL: OnceLock<usize> = OnceLock::new();
    let all = *ALL.get_or_init(|| std::thread::available_parallelism().map_or(2, |n| n.get() / 2).clamp(1, 8));
    if !on() {
        1
    } else if hurry {
        all
    } else {
        all.div_ceil(3)
    }
}
/// `of` each of `jobs`, on `hands` threads with this one; the answers in the jobs' order.
pub(super) fn beside<J: Sync, R: Send>(jobs: &[J], hands: usize, of: impl Fn(&J) -> R + Sync) -> Vec<R> {
    let hands = hands.min(jobs.len());
    if hands < 2 {
        return jobs.iter().map(of).collect();
    }
    let next = AtomicUsize::new(0);
    let work = || {
        let mut out = Vec::new();
        while let Some((i, j)) = Some(next.fetch_add(1, Relaxed)).and_then(|i| Some((i, jobs.get(i)?))) {
            out.push((i, of(j)));
        }
        out
    };
    let mut all = std::thread::scope(|s| {
        // (A thread that cannot be had leaves its work to the others.)
        let others: Vec<_> = (1..hands).filter_map(|_| std::thread::Builder::new().name("software rays, a hand".into()).spawn_scoped(s, work).ok()).collect();
        let mut all = work();
        for o in others {
            match o.join() {
                Ok(more) => all.extend(more),
                Err(e) => std::panic::resume_unwind(e),
            }
        }
        all
    });
    all.sort_unstable_by_key(|a| a.0);
    all.into_iter().map(|a| a.1).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame waits for the round over what was told, not for more; it goes on without where there is no memory to be had, and all waits
    /// of ten seconds together end, however many cuts there are.
    #[test]
    fn a_frame_waits_for_the_tree_and_no_longer() {
        let _alone = lock(&super::super::ALONE);
        if !on() {
            return;
        }
        *lock(&BELL) = Bell::default();
        let took = |f: &dyn Fn()| {
            let from = Instant::now();
            f();
            from.elapsed()
        };
        let wait = || waits(true, || {});
        told(false);
        assert!(took(&wait) < Duration::from_millis(20), "no cut, no wait");
        let n = told(true);
        let other = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(40));
            round(n, true, false);
        });
        let t = took(&wait);
        other.join().expect("told");
        assert!(t >= Duration::from_millis(35) && t < FIRST, "{t:?}");
        assert!(took(&wait) < Duration::from_millis(20), "it stands");
        told(true);
        starves(true);
        assert!(took(&wait) < Duration::from_millis(50), "no memory to be had");
        starves(false);
        let all: Duration = (0..12).map(|_| (told(true), took(&wait)).1).sum();
        assert!(all >= ALL - 2 * FIRST && all < ALL + Duration::from_millis(400), "{all:?}");
        *lock(&BELL) = Bell::default();
    }

    #[test]
    fn the_answers_come_in_the_jobs_order() {
        let jobs: Vec<u64> = (0..1000).collect();
        for hands in [1, 2, 7] {
            assert_eq!(beside(&jobs, hands, |j| j * j), jobs.iter().map(|j| j * j).collect::<Vec<_>>());
        }
        assert!(beside(&[] as &[u64], 4, |j| *j).is_empty());
    }
}
