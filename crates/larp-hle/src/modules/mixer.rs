//! How the title's mixer keeps up, seen from our own exports: whether the sound ran dry, and
//! whether it was us the mixer waited for.
//!
//! The title mixes 256 samples (5.33 ms) at a time into a ring of four blocks,
//! of which it fills three before it begins, and asks [`super::apu`] for its count of results exactly once in each
//! pass. So the times of those calls say how much is in hand ([`Clock`]). Counting the blocks a
//! mixer is short of against the time is Mandy's idea (1eda20a4f); it hooks the title's mix for it.
//!
//! What is counted short was short: the drain is taken as even, while the playback device takes
//! some 10 ms at once, so a little less than all in hand may already be too late. With nothing
//! short and a crackle all the same, `least in hand` near 0 still points here; else look at the
//! playback device's side, which this does not see: [`super::soundring`] does, by what left the
//! ring: a wait that takes less than what is in hand is not short here, and yet the device may have
//! gone without in it.

use super::soundring::{self, Turns};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

/// A block at 48 kHz, and a thousandth more: the playback device's clock is not this one, and a
/// slower one would add up to blocks that were never missed.
const BLOCK_US: f64 = 256e6 / 48_000.0 * 1.001;
/// Blocks in hand as a pass begins, when the mixer is in time: all the ring has but one. The
/// game's own ring has four.
static IN_HAND: AtomicU32 = AtomicU32::new(3);
/// A longer time between two passes is a mixer that stood (the title muted, loading or suspended),
/// not one that was late.
const STOOD: Duration = Duration::from_secs(1);

/// What a connection's mixer has in hand.
#[derive(Default)]
pub(super) struct Clock {
    /// What left the ring.
    turns: Turns,
    /// The last pass, and the blocks in hand as it began.
    last: Option<(Instant, f64)>,
}

/// A pass: the blocks the output went without before its block was there, those in hand at the
/// least since the pass before, and the time since then.
#[derive(Debug, PartialEq)]
struct Pass {
    short: u64,
    least: f64,
    waited: Duration,
}

impl Clock {
    /// A pass begins, with `full` in hand for a mixer in time; `None` for the first, and the first
    /// after the mixer stood.
    fn begins(&mut self, now: Instant, full: f64) -> Option<Pass> {
        let mut in_hand = full;
        let pass = self.last.and_then(|(last, had)| {
            let waited = now.saturating_duration_since(last);
            if waited >= STOOD {
                return None;
            }
            let left = had - waited.as_micros() as f64 / BLOCK_US;
            let short = (-left).max(0.0).ceil();
            // The silence played for a missing block is time won for the next one. And the pass before has
            // made its block meanwhile; more than the ring takes it waits for.
            in_hand = (left + short + 1.0).min(full);
            Some(Pass { short: short as u64, least: left.max(0.0), waited })
        });
        self.last = Some((now, in_hand));
        pass
    }

    /// The title's mixer has begun a pass now.
    pub(super) fn pass(&mut self) {
        let ring = soundring::ring();
        if let Some(ring) = ring {
            IN_HAND.store(ring.blocks - 1, Relaxed);
            self.turns.pass(ring);
        }
        let full = f64::from(IN_HAND.load(Relaxed));
        let pass = self.begins(Instant::now(), full);
        BLOCKS.fetch_add(1, Relaxed);
        if let Some(Pass { short, least, waited }) = pass {
            SHORT.fetch_add(short, Relaxed);
            LONGEST.fetch_max(waited.as_micros() as u64, Relaxed);
            USED.fetch_max(((full - least) * 1e3) as u64, Relaxed);
        }
    }
}

// Since the last [`take`]: blocks begun, blocks short, the longest time from one to the next in
// microseconds, and the most that was used of what is in hand, in thousandths of a block.
static BLOCKS: AtomicU64 = AtomicU64::new(0);
static SHORT: AtomicU64 = AtomicU64::new(0);
static LONGEST: AtomicU64 = AtomicU64::new(0);
static USED: AtomicU64 = AtomicU64::new(0);
/// The title's waits for our locks since then, in microseconds: their sum and the longest.
static WAITS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Locks `m` in a call of the title's, and counts the time if another thread has it. Free, it
/// costs what a lock does.
pub(super) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    let (held, waited) = lock_timed(m);
    if let Some(waited) = waited {
        let waited = waited.as_micros() as u64;
        WAITS[0].fetch_add(waited, Relaxed);
        WAITS[1].fetch_max(waited, Relaxed);
    }
    held
}

fn lock_timed<T>(m: &Mutex<T>) -> (MutexGuard<'_, T>, Option<Duration>) {
    match m.try_lock() {
        Ok(held) => (held, None),
        Err(TryLockError::Poisoned(e)) => (e.into_inner(), None),
        Err(TryLockError::WouldBlock) => {
            let since = Instant::now();
            let held = m.lock().unwrap_or_else(|e| e.into_inner());
            (held, Some(since.elapsed()))
        }
    }
}

/// What the log says of the mixer since the last call.
pub(super) fn take() -> String {
    let [blocks, short, longest, used, waited, most] =
        [&BLOCKS, &SHORT, &LONGEST, &USED, &WAITS[0], &WAITS[1]].map(|n| n.swap(0, Relaxed));
    let full = f64::from(IN_HAND.load(Relaxed));
    format!(
        "mixer: {blocks} of {} blocks, {short} short at the output, least in hand {:.1} of {full:.0}, longest time between two {:.1} ms, waited for our locks {:.1} ms (longest {:.1}){}",
        blocks + short,
        full - used as f64 / 1e3,
        longest as f64 / 1e3,
        waited as f64 / 1e3,
        most as f64 / 1e3,
        soundring::take(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The blocks short over passes these many microseconds apart, and the least in hand.
    fn run(gaps: impl IntoIterator<Item = u64>) -> (u64, f64) {
        run_of(4, gaps)
    }

    /// The same with a ring of `blocks`.
    fn run_of(blocks: u32, gaps: impl IntoIterator<Item = u64>) -> (u64, f64) {
        let full = f64::from(blocks - 1);
        let mut clock = Clock::default();
        let mut now = Instant::now();
        assert_eq!(clock.begins(now, full), None);
        gaps.into_iter().fold((0, full), |(short, least), gap| {
            now += Duration::from_micros(gap);
            let pass = clock.begins(now, full);
            pass.map_or((short, least), |p| (short + p.short, least.min(p.least)))
        })
    }

    #[test]
    fn a_mixer_in_time_is_never_short() {
        // Evenly, by the 10 ms of a playback device (two at once, a third now and then), and with
        // that device's clock half a thousandth slow, over an hour.
        assert_eq!(run([5_333; 1_000]).0, 0);
        assert_eq!(run((0..5_000).flat_map(|_| [2_000, 8_667])).0, 0);
        assert_eq!(run((0..675_000).map(|_| 5_336)).0, 0);
        // One pass that takes most of the three blocks, made up for after.
        let (short, least) = run([5_333, 15_500, 1_000, 1_000, 5_333]);
        assert!(short == 0 && (0.0..0.2).contains(&least), "{short} {least}");
    }

    #[test]
    fn a_late_mixer_is_short_by_what_it_is_late() {
        assert_eq!(run([5_333, 17_000]), (1, 0.0));
        assert_eq!(run([5_333, 23_100]), (2, 0.0));
        // Two late ones with no time to make up between them: the second has less in hand.
        assert_eq!(run([12_000, 12_000]).0, 1);
        assert_eq!(run([12_000, 2_000, 2_000, 12_000]).0, 0);
        // Too slow on the whole, each pass only a little: 6 ms for 5.33.
        let (short, _) = run([6_000; 1_000]);
        assert!((110..=130).contains(&short), "{short}");
    }

    #[test]
    fn a_longer_ring_has_more_in_hand() {
        let (short, least) = run_of(6, [5_333; 1_000]);
        assert!(short == 0 && (3.9..=4.01).contains(&least), "{least}");
        assert_eq!(run_of(6, [5_333, 23_100]).0, 0);
        assert_eq!(run_of(6, [5_333, 28_000]).0, 1);
        assert_eq!(run_of(8, [5_333, 35_000]).0, 0);
    }

    #[test]
    fn a_mixer_that_stood_is_not_late() {
        assert_eq!(run([5_333, 1_000_000, 5_333]).0, 0);
        assert!(run([5_333, 900_000]).0 > 160);
        // It begins again with all in hand.
        assert_eq!(run([5_333, 14_000, 3_000_000, 14_000]).0, 0);
    }

    #[test]
    fn a_wait_for_a_lock_is_counted_and_a_free_one_is_not() {
        let m = Mutex::new(());
        assert_eq!(lock_timed(&m).1, None);
        let held = m.lock().unwrap();
        std::thread::scope(|scope| {
            let waits = scope.spawn(|| lock_timed(&m).1);
            std::thread::sleep(Duration::from_millis(50));
            drop(held);
            // (A thread that began only after that found it free.)
            assert!(waits.join().unwrap().is_none_or(|waited| waited > Duration::ZERO));
        });
    }
}
