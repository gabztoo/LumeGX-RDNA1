//! LumeGX's own cap on the title's frames (`LARP_REAL_FRAME_CAP`), any whole rate below or
//! beside the title's `video.frameRateLimit`. That one also sets the least step of the title's
//! game clock and is only known to hold for 30, 40 and 60, so it is left as it is: to the title
//! a lower cap here looks like a PC that is no faster.
//!
//! The cap is held in two places:
//!
//! - **Before each present** ([`super::wait`], the flip event): the frames go out one interval
//!   apart and never sooner to catch up. This alone keeps the cap. Only while the game ticks
//!   ([`holds`]): loading screens and the films before the game go by the title's own cap, as what
//!   is loaded there may be taken on frame by frame.
//! - **At the start of the game's tick** ([`Start`]), before the pads are read: else the title
//!   works ahead, its finished frames stand in line for their presents, and their input ages
//!   there. The tick starts one interval after the last, and a little later where every frame of
//!   late came early to its present, until only [`spare`] is left of that. It is never needed
//!   for the cap, so it can only be late by a bounded sleep.
//!
//! [`Start`] is pure: no clock is read and nothing sleeps in it.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};

use super::pace::Pace;

/// Frames a second; 0: off.
static CAP: AtomicU32 = AtomicU32::new(0);
static START: Mutex<Option<Start>> = Mutex::new(None);
/// The title's game tick calls [`tick_begins`].
static HOOKED: AtomicBool = AtomicBool::new(false);

/// Frames looked at before the tick's start moves.
const LOOK: u32 = 32;
/// Frames without a move after one that came late to its present: what waits in line is what
/// evens such frames out.
const REST: u32 = 256;

/// Without a game tick for this long the title is not in the game. (Longer than a hitch.)
const AWAY: Duration = Duration::from_secs(1);

/// Asks for a cap of `rate` frames a second (0: none), from any thread at any time.
pub fn set(rate: u32) {
    if CAP.swap(rate, Relaxed) != rate {
        tracing::info!(rate, "real frame cap (0: off)");
    }
}

/// The cap in frames a second; 0: none.
pub(crate) fn set_to() -> u32 {
    CAP.load(Relaxed)
}

/// The interval of the cap, if there is one.
fn interval() -> Option<Duration> {
    interval_of(CAP.load(Relaxed))
}

/// The title's game tick is hooked: [`tick_begins`] comes with each one.
pub fn tick_hooked() {
    HOOKED.store(true, Relaxed);
}

/// Whether the next present is held to the cap: there is one, and the game runs. A build of the title
/// whose tick is not hooked never says so: there each present is held.
pub(super) fn holds() -> bool {
    CAP.load(Relaxed) != 0 && {
        let ticked = START.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|s| s.ticked);
        in_game(HOOKED.load(Relaxed), ticked, Instant::now())
    }
}

/// `ticked`: when the last tick under a cap began.
fn in_game(hooked: bool, ticked: Option<Instant>, now: Instant) -> bool {
    !hooked || ticked.is_some_and(|t| now.saturating_duration_since(t) < AWAY)
}

/// The cap's interval where it is longer than the title's `clock`, else that.
pub(super) fn over(clock: Duration) -> Duration {
    interval().map_or(clock, |own| own.max(clock))
}

fn interval_of(rate: u32) -> Option<Duration> {
    (rate != 0).then(|| Duration::from_micros(u64::from((1_000_000 + rate / 2) / rate)))
}

/// The lower of the title's cap and this one, in frames a second (0: the title's is not known).
pub(super) fn lower(title: u32) -> u32 {
    match (title, CAP.load(Relaxed)) {
        (title, 0) => title,
        (0, own) => own,
        (title, own) => title.min(own),
    }
}

/// A frame came to its present's wait `early` before that may end, frames being `interval` apart.
pub(super) fn waited(early: Duration, interval: Duration) {
    START.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().waited(early, interval);
}

/// The title's update thread is about to run a game tick: holds it until the cap's time.
pub fn tick_begins() {
    if CAP.load(Relaxed) == 0 {
        return;
    }
    // As it is now: the player may have moved the slider since the last present.
    let interval = super::flip_interval();
    let due = START.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().due(Instant::now(), interval);
    // (Not under the lock: the submit thread takes it.)
    std::thread::sleep(due.saturating_duration_since(Instant::now()));
    let mut start = START.lock().unwrap_or_else(|e| e.into_inner());
    let start = start.get_or_insert_default();
    let now = Instant::now();
    start.pace.ended(due, now);
    start.ticked = Some(now);
}

/// How long before its present's time a frame should be ready: for frames that take longer.
fn spare(interval: Duration) -> Duration {
    interval / 5
}

/// When the game's ticks start.
#[derive(Default)]
struct Start {
    pace: Pace,
    /// The frames' interval at the present; zero before the first.
    interval: Duration,
    /// The least that a frame came early, of the `seen` last ones.
    least: Duration,
    seen: u32,
    rest: u32,
    /// Still to be added to the ticks' intervals.
    later: Duration,
    /// When the last tick began.
    ticked: Option<Instant>,
}

impl Start {
    /// Another interval: what was learnt at the one before goes.
    fn go_by(&mut self, interval: Duration) {
        if interval != self.interval {
            (self.interval, self.seen, self.rest, self.later) = (interval, 0, 0, Duration::ZERO);
        }
    }

    fn waited(&mut self, early: Duration, interval: Duration) {
        self.go_by(interval);
        if early.is_zero() {
            (self.rest, self.seen, self.later) = (REST, 0, Duration::ZERO);
        } else if self.rest > 0 {
            self.rest -= 1;
        } else {
            self.least = if self.seen == 0 { early } else { self.least.min(early) };
            self.seen += 1;
            if self.seen == LOOK {
                self.seen = 0;
                self.later = self.least.saturating_sub(spare(interval)) / 2;
            }
        }
    }

    /// When the tick that would start `now` may, by the frames' `interval` as it is now. None is held before
    /// the first present.
    fn due(&mut self, now: Instant, interval: Duration) -> Instant {
        if !self.interval.is_zero() {
            self.go_by(interval);
        }
        // A twentieth of a frame at most each time: the game's own steps stay even.
        let step = self.later.min(self.interval / 20);
        self.later -= step;
        self.pace.later(step);
        self.pace.due(now, self.interval, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`CAP`] is one for all tests.
    static ONE: Mutex<()> = Mutex::new(());

    /// The title's own wait for the flip, with a time-out shorter than the cap's interval, by the real clock.
    #[test]
    fn the_flip_wait_holds_the_cap_whatever_its_time_out() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        CAP.store(20, Relaxed);
        let mut ends = Vec::new();
        for _ in 0..12 {
            let hr = super::super::wait(std::ptr::null_mut(), super::super::FLIP, 40, std::ptr::null(), 0, std::ptr::null_mut());
            assert_eq!(hr, crate::object::S_OK);
            ends.push(Instant::now());
        }
        CAP.store(0, Relaxed);
        assert!(ends.windows(2).all(|w| w[1] - w[0] > Duration::from_millis(47)), "never sooner");
        // (The middle one: on a busy machine a single one can be most of a second.)
        let mut each: Vec<_> = ends.windows(2).map(|w| w[1] - w[0]).collect();
        each.sort();
        assert!(each[5] > Duration::from_micros(49_500) && each[5] < Duration::from_millis(60), "{each:?}");
    }

    #[test]
    fn the_lower_cap_wins_and_off_leaves_the_titles() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        for (title, own, both) in [(60, 0, 60), (0, 0, 0), (30, 25, 25), (30, 50, 30), (40, 40, 40), (0, 25, 25), (1000, 0, 1000), (1000, 25, 25)] {
            CAP.store(own, Relaxed);
            assert_eq!(lower(title), both, "{title} and {own}");
        }
        CAP.store(0, Relaxed);
        assert_eq!(interval_of(0), None);
        assert_eq!([15, 20, 25, 30, 60].map(|r| interval_of(r).unwrap().as_micros()), [66_667, 50_000, 40_000, 33_333, 16_667]);
    }

    /// The title's three threads, a frame's work on each in ms, under a cap: the time of each
    /// present, and from its tick's start to it. One present is in flight, as in the title: a
    /// thread takes a frame when the next thread has begun the one before.
    fn played(work: &[[f64; 3]], cap: f64, at_the_tick: bool) -> (Vec<f64>, Vec<f64>) {
        let zero = Instant::now();
        let at = |ms: f64| zero + Duration::from_nanos((ms * 1e6) as u64);
        let ms = |t: Instant| (t - zero).as_secs_f64() * 1e3;
        let interval = Duration::from_nanos((cap * 1e6) as u64);
        let (mut start, mut flip) = (Start::default(), Pace::default());
        // When each thread is free for its next frame, and when it began its last.
        let (mut free, mut began) = ([1.0f64; 3], [0.0f64; 3]);
        let (mut presents, mut ages) = (Vec::new(), Vec::new());
        for work in work {
            let mut tick = free[0];
            if at_the_tick {
                let due = start.due(at(tick), interval);
                tick = ms(due);
                start.pace.ended(due, due);
            }
            let built = tick + work[0];
            let render = built.max(free[1]);
            free[0] = built.max(began[1]);
            began[1] = render;
            let posted = render + work[1];
            let submit = posted.max(free[2]);
            free[1] = posted.max(began[2]);
            began[2] = submit;
            // The next tick is built only once the render thread has begun this frame.
            free[0] = free[0].max(render);
            let ready = at(submit + work[2]);
            let due = flip.due(ready, interval, None);
            flip.ended(due, due);
            start.waited(due - ready, interval);
            free[2] = ms(due);
            presents.push(ms(due));
            ages.push(ms(due) - tick);
        }
        (presents, ages)
    }

    fn gaps(presents: &[f64]) -> Vec<f64> {
        presents.windows(2).map(|w| w[1] - w[0]).collect()
    }

    fn mean(of: &[f64]) -> f64 {
        of.iter().sum::<f64>() / of.len() as f64
    }

    #[test]
    fn the_tick_starts_later_and_the_presents_stay_even() {
        for (fps, work) in [(25.0, [12.0, 10.0, 9.0]), (30.0, [15.0, 14.0, 12.0]), (20.0, [30.0, 25.0, 20.0]), (15.0, [8.0, 8.0, 8.0])] {
            let cap = 1e3 / fps;
            // Frames that differ by up to 2 ms on each thread.
            let frames: Vec<_> = (0..3000).map(|n| work.map(|w| w + 2.0 * (n as f64 * 0.7 + w).sin())).collect();
            let (_, before) = played(&frames, cap, false);
            let (presents, after) = played(&frames, cap, true);
            assert!(gaps(&presents)[10..].iter().all(|g| (g - cap).abs() < 0.05), "{fps}: {:?}", gaps(&presents));
            let (before, after) = (mean(&before[2000..]), mean(&after[2000..]));
            println!("{fps} fps: tick to present {before:.1} ms held at the present alone, {after:.1} ms at the tick too");
            assert!(after < before - 10.0, "{fps}: {before} to {after}");
        }
    }

    #[test]
    fn every_cap_is_paced_evenly() {
        for fps in 15..=60 {
            let interval = interval_of(fps).unwrap();
            let cap = interval.as_secs_f64() * 1e3;
            // Two thirds of a frame on each thread, and up to a twentieth more or less.
            let frames: Vec<_> = (0..1500).map(|n| [0.0, 1.0, 2.0].map(|w| cap * (0.66 + 0.05 * (f64::from(n) * 0.7 + w).sin()))).collect();
            let (presents, _) = played(&frames, cap, true);
            // (The first ones fill the threads.)
            assert!(gaps(&presents)[10..].iter().all(|g| (g - cap).abs() < 0.05), "{fps}");
            let rate = 1e3 * 1000.0 / (presents[1400] - presents[400]);
            assert!((rate - f64::from(fps)).abs() < 0.01, "{fps}: {rate}");
        }
    }

    #[test]
    fn a_late_frame_is_not_caught_up_and_the_next_are_even() {
        let mut frames = vec![[12.0, 10.0, 9.0]; 2000];
        frames[1500][2] = 90.0;
        let (presents, _) = played(&frames, 40.0, true);
        let gaps = gaps(&presents);
        let long: Vec<_> = gaps[4..].iter().filter(|&&g| (g - 40.0).abs() > 0.01).collect();
        assert!(long.len() == 1 && *long[0] > 60.0, "{long:?}");
    }

    #[test]
    fn a_pc_slower_than_the_cap_is_not_held() {
        let frames = vec![[45.0, 30.0, 20.0]; 500];
        let (with, without) = (played(&frames, 40.0, true), played(&frames, 40.0, false));
        let near = |a: &[f64], b: &[f64]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01);
        assert!(near(&with.0, &without.0) && near(&with.1, &without.1));
    }

    /// A loading screen or a film: no tick, so the title's own cap alone. The slowest cap's ticks and a hitch
    /// are still the game.
    #[test]
    fn the_present_is_held_only_while_the_game_ticks() {
        let now = Instant::now();
        assert!(!in_game(true, None, now), "loading before the first tick");
        assert!(in_game(false, None, now), "no hook: the present is the only place to hold");
        for (ms, held) in [(0, true), (67, true), (730, true), (1000, false), (60_000, false)] {
            assert_eq!(in_game(true, Some(now), now + Duration::from_millis(ms)), held, "{ms}");
        }
    }

    /// The slider moved in play: the very next tick goes by the new rate, one whole interval of it after the last,
    /// and nothing learnt at the old one is left. (Off in between leaves the last held tick, long past or not.)
    #[test]
    fn another_cap_counts_from_the_next_tick() {
        let zero = Instant::now();
        let [slow, fast] = [15, 60].map(|rate| interval_of(rate).unwrap());
        for (was, now) in [(slow, fast), (fast, slow)] {
            let mut start = Start::default();
            start.waited(Duration::ZERO, was);
            start.pace.ended(zero, zero);
            start.later = Duration::from_millis(9);
            assert_eq!(start.due(zero + Duration::from_millis(5), now), zero + now);
            assert_eq!((start.interval, start.rest, start.seen, start.later), (now, 0, 0, Duration::ZERO));
            // One that is late already starts at once, and not sooner.
            let late = zero + Duration::from_millis(80);
            assert_eq!(start.due(late, now), late);
        }
    }

    #[test]
    fn no_present_yet_holds_no_tick() {
        let now = Instant::now();
        let mut start = Start::default();
        for n in 0..3 {
            let now = now + Duration::from_millis(n);
            assert_eq!(start.due(now, Duration::from_millis(50)), now);
            start.pace.ended(now, now);
        }
    }
}
