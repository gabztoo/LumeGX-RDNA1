//! The mouse's way over time, for a camera that turns as evenly as the hand.
//!
//! The title turns its view once a frame, somewhere in its tick: on one PC with 8 cores 11 ms after
//! the tick's start in half of the frames and up to 18 ms in others. A stick is a speed, which the
//! title multiplies by the time of its frame, so that this does not matter. A mouse is a way: what
//! was given to the camera was all that came since it last asked, so a turn was as much too long or
//! too short as the title had asked late or early, while everything else in the picture moved by
//! the frame's own time. That shows as small jerks, more of them the busier the processor.
//!
//! So each report of the mouse is kept with its time ([`Path`]), and a frame gets the way up to a
//! moment that stands still in its tick ([`Pace`]): from one frame to the next that is just the
//! frame's time. Nothing is smoothed and nothing is lost: what came after that moment is the next
//! frame's. The moment is as late as nearly every frame can have it, so the view lags by little.

use std::collections::VecDeque;

/// Reports further apart than this are not of one motion: the first of a new one took no longer.
const REPORT_US: u64 = 10_000;
/// Reports kept, at most: a quarter of a second at 8000 a second, and more.
const KEPT: usize = 4096;
/// How many frames' looks [`Pace`] goes by.
const LOOKS: usize = 64;
/// How far the moment in the tick moves in one frame, at most: under a hundredth of a frame.
const STEP_US: u64 = 100;

/// When it was read, the whole way up to it, and when it came to Windows (`larp_gpu::inputage::mouse_came`).
type Report = (u64, [i64; 2], Option<u64>);

/// The times reports came to Windows, for how old a turn's motion was.
#[derive(Clone, Copy, Default)]
pub(crate) struct Ages {
    reports: u64,
    came: u64,
}

impl Ages {
    /// The mean age at `now`; none without a report.
    pub(crate) fn mean(self, now: u64) -> Option<u64> {
        self.came.checked_div(self.reports).map(|came| now.saturating_sub(came))
    }
}

/// The mouse's reports, each as the whole way up to it.
#[derive(Default)]
pub(crate) struct Path {
    reports: VecDeque<Report>,
    way: [i64; 2],
    /// The way handed out, and up to when.
    given: [f64; 2],
    until: u64,
    /// The time between two reports of one motion, smoothed.
    apart: u64,
    /// Of the reports handed out since [`Self::ages`].
    ages: Ages,
}

impl Path {
    /// A report read at `now`, which came to Windows at `came`.
    pub(crate) fn add(&mut self, now: u64, dx: i32, dy: i32, came: Option<u64>) {
        if (dx, dy) == (0, 0) {
            return;
        }
        let last = self.reports.back().map_or(self.until, |r| r.0);
        let now = now.max(last);
        // (Reports that waited and came at once say nothing of the mouse's own time.)
        let apart = now - last;
        if (100..REPORT_US).contains(&apart) {
            self.apart = if self.apart == 0 { apart } else { (self.apart * 15 + apart) / 16 };
        }
        self.way = [self.way[0] + i64::from(dx), self.way[1] + i64::from(dy)];
        self.reports.push_back((now, self.way, came));
        if self.reports.len() > KEPT {
            // (Its way is in the next one's.)
            self.reports.pop_front();
        }
    }

    /// The way up to `at`: within a report's own time, that part of it.
    fn way_at(&self, at: u64) -> [f64; 2] {
        let (mut from_at, mut from) = (self.until, self.given);
        for &(to_at, to, _) in &self.reports {
            let to = to.map(|v| v as f64);
            if to_at > at {
                let from_at = from_at.max(to_at.saturating_sub(REPORT_US));
                let part = at.saturating_sub(from_at) as f64 / (to_at - from_at).max(1) as f64;
                return [0, 1].map(|n| from[n] + (to[n] - from[n]) * part);
            }
            (from_at, from) = (to_at, to);
        }
        from
    }

    /// The motion up to `at` that was not handed out yet.
    pub(crate) fn take(&mut self, at: u64) -> [f64; 2] {
        let at = at.max(self.until);
        let way = self.way_at(at);
        let by = [0, 1].map(|n| way[n] - self.given[n]);
        while let Some((.., came)) = self.reports.pop_front_if(|r| r.0 <= at) {
            if let Some(came) = came {
                self.ages.reports += 1;
                self.ages.came += came;
            }
        }
        (self.given, self.until) = (way, at);
        by
    }

    /// What was not handed out yet.
    pub(crate) fn waiting(&self) -> [f64; 2] {
        [0, 1].map(|n| self.way[n] as f64 - self.given[n])
    }

    /// Forgets what was not handed out, and says how much it was.
    pub(crate) fn clear(&mut self) -> [i32; 2] {
        let left = self.waiting().map(|v| v.round() as i32);
        self.reports.clear();
        self.ages = Ages::default();
        (self.way, self.given) = ([0; 2], [0.0; 2]);
        left
    }

    /// When the reports handed out since the last call came to Windows.
    pub(crate) fn ages(&mut self) -> Ages {
        std::mem::take(&mut self.ages)
    }

    /// The time between two reports; 0 before it is known.
    pub(crate) fn apart(&self) -> u64 {
        self.apart
    }
}

/// The moment in the title's tick up to which a frame gets the mouse's way.
#[derive(Default)]
pub(crate) struct Pace {
    /// How far into its tick the title asked for the view, of the last frames.
    looks: VecDeque<u64>,
    into: Option<u64>,
}

impl Pace {
    /// A look at `now`, in the tick that began at `tick`: up to when its motion counts. `apart`: the
    /// time between two reports ([`Path::apart`]); the one behind the moment must have come.
    pub(crate) fn moment(&mut self, tick: u64, now: u64, apart: u64) -> u64 {
        let look = now.saturating_sub(tick);
        self.looks.push_back(look);
        if self.looks.len() > LOOKS {
            self.looks.pop_front();
        }
        // Before nine looks in ten.
        let mut sorted: Vec<u64> = self.looks.iter().copied().collect();
        sorted.sort_unstable();
        let goal = sorted[sorted.len() / 10].saturating_sub(apart);
        let into = self.into.map_or(goal, |into| goal.clamp(into.saturating_sub(STEP_US), into + STEP_US));
        self.into = Some(into);
        (tick + into).min(now)
    }
}

/// How even the turns were, for the log.
#[derive(Default)]
pub(crate) struct Evenness {
    /// The last look: its tick, when it was, up to when it had the mouse's way, and the title's clock (ms).
    last: Option<Look>,
    /// The way per second of the last two frames.
    speeds: [Option<f64>; 2],
    /// By how much of a frame's time the time between two looks, and between two moments, was off.
    looks: Vec<f32>,
    moments: Vec<f32>,
    /// By how many ms the title's own clock and its ticks differ.
    clock: Vec<f32>,
    /// By how much of its speed a frame's turn stood out from those before and after it.
    jerks: Vec<f32>,
    /// Frames in the middle of a motion that got none of it.
    empty: u32,
    /// How old the newest motion of a turn was, ms.
    behind: Vec<f32>,
}

#[derive(Clone, Copy)]
pub(crate) struct Look {
    pub(crate) tick: u64,
    pub(crate) now: u64,
    pub(crate) moment: u64,
    pub(crate) clock_ms: u32,
}

/// Slower than this, in counts a second, single counts make the turns uneven.
const SLOWEST: f64 = 400.0;
/// A frame longer than this is a hitch, and no measure of evenness.
const LONGEST_US: u64 = 250_000;
/// Frames for a line, at least and at most.
const FRAMES: std::ops::Range<usize> = 60..4096;

impl Evenness {
    /// A frame's look, and the motion it got.
    pub(crate) fn frame(&mut self, look: Look, by: [f64; 2]) {
        // (A second look of the same frame, for another of the title's cameras.)
        if self.last.is_some_and(|last| last.tick == look.tick) {
            return;
        }
        let Some(last) = self.last.replace(look) else { return };
        let frame = look.tick.saturating_sub(last.tick);
        if frame == 0 || frame > LONGEST_US {
            self.speeds = [None; 2];
            return;
        }
        // Along its own way: a turn there and back is not even.
        let speed = by[0].hypot(by[1]) * 1e6 / frame as f64;
        let [before, middle] = self.speeds;
        self.speeds = [middle, Some(speed)];
        if let (Some(before), Some(middle)) = (before, middle)
            && before.min(speed) >= SLOWEST
            && self.jerks.len() < FRAMES.end
        {
            let even = (before + speed) / 2.0;
            self.jerks.push(((middle - even).abs() / even) as f32);
            self.empty += u32::from(middle == 0.0);
        }
        if speed >= SLOWEST && self.looks.len() < FRAMES.end {
            let off = |now: u64, last: u64| (now.saturating_sub(last).abs_diff(frame) as f64 / frame as f64) as f32;
            self.looks.push(off(look.now, last.now));
            self.moments.push(off(look.moment, last.moment));
            self.clock.push((f64::from(look.clock_ms.wrapping_sub(last.clock_ms)) - frame as f64 / 1e3).abs() as f32);
            self.behind.push(look.now.saturating_sub(look.moment) as f32 / 1e3);
        }
    }

    /// What there is, for a line, and a new start; none with too few frames in motion.
    pub(crate) fn taken(&mut self) -> Option<Self> {
        (self.looks.len() >= FRAMES.start && !self.jerks.is_empty()).then(|| std::mem::take(self))
    }

    /// The line's text, of what was [`Self::taken`].
    pub(crate) fn text(mut self) -> String {
        let at = |v: &mut [f32], share: f64| {
            v.sort_unstable_by(f32::total_cmp);
            v[((v.len() - 1) as f64 * share).round() as usize]
        };
        let said = |v: &mut Vec<f32>, times: f32, unit: &str| {
            let (half, most) = (at(v, 0.5) * times, at(v, 0.95) * times);
            format!("{half:.1}{unit} (95th percentile {most:.1})")
        };
        let frames = self.looks.len();
        format!(
            "mouse camera over {frames} frames in motion: a turn stood out from its neighbours by {}, {} in the middle of a motion \
             got none; the time between two looks was off a frame's by {}, that of the motion given by {}; the newest motion was {} \
             old; the game's clock and its ticks differ by {}",
            said(&mut self.jerks, 100.0, "%"),
            self.empty,
            said(&mut self.looks, 100.0, "%"),
            said(&mut self.moments, 100.0, "%"),
            said(&mut self.behind, 1.0, " ms"),
            said(&mut self.clock, 1.0, " ms"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers that repeat (xorshift).
    struct Dice(u64);

    impl Dice {
        fn below(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % n
        }
    }

    /// How the mouse's reports come to us.
    #[derive(Clone, Copy, PartialEq)]
    enum Read {
        /// At once, by a thread of our own.
        AtOnce,
        /// Where the title's thread takes its window's messages, about once a frame.
        ByTheTitle,
    }

    /// A hand that moves evenly, 3000 counts a second, over `frames` frames of the times seen on an
    /// RX 5700 XT with 8 cores: ticks of 24 to 34 ms, looks 9 to 12 ms into them, one in ten later.
    /// The 95th percentile of [`Evenness::jerks`], the frames without motion, and the counts lost.
    fn play(rate: u64, read: Read, even: bool, frames: usize) -> (f32, u32, f64) {
        let mut dice = Dice(0x9E37_79B9_7F4A_7C15);
        let (mut path, mut pace, mut evenness) = (Path::default(), Pace::default(), Evenness::default());
        let (mut tick, mut report, mut sent, mut got) = (1_000_000u64, 1_000_000u64, 0i64, 0.0);
        // Where the title takes the messages: once in a turn of its own loop.
        let mut taken = tick;
        for _ in 0..frames {
            let late = if dice.below(10) == 0 { dice.below(7_000) } else { 0 };
            let now = tick + 9_000 + dice.below(3_000) + late;
            loop {
                let seen = if read == Read::AtOnce {
                    report
                } else {
                    while taken < report {
                        taken += 20_000 + dice.below(16_000);
                    }
                    taken
                };
                if seen > now {
                    break;
                }
                let whole = (report - 1_000_000) * 3 / 1000;
                path.add(seen, (whole as i64 - sent) as i32, 0, None);
                sent = whole as i64;
                report += 1_000_000 / rate;
            }
            let moment = if even { pace.moment(tick, now, path.apart()) } else { now };
            let by = path.take(moment);
            got += by[0];
            evenness.frame(Look { tick, now, moment, clock_ms: (tick / 1000) as u32 }, by);
            tick += 24_000 + dice.below(10_000);
        }
        let left = path.clear()[0];
        evenness.jerks.sort_unstable_by(f32::total_cmp);
        let at = evenness.jerks.len() * 95 / 100;
        (evenness.jerks[at], evenness.empty, sent as f64 - got - f64::from(left))
    }

    #[test]
    fn an_even_hand_turns_the_view_evenly_whatever_the_mouses_rate() {
        for rate in [125, 500, 1000, 8000] {
            let (before, ..) = play(rate, Read::AtOnce, false, 2000);
            let (after, empty, lost) = play(rate, Read::AtOnce, true, 2000);
            println!("{rate} Hz: {:.1}% before, {:.1}% after", before * 100.0, after * 100.0);
            assert!(before > 0.12 && after < 0.05, "{rate} Hz: {before} before, {after} after");
            assert_eq!(empty, 0);
            assert!(lost.abs() <= 1.0, "{rate} Hz: {lost} counts lost");
        }
    }

    /// Read by the title's thread, whole frames get no motion and the next ones twice as much. No
    /// moment in the tick mends that: the reports' times are lost.
    #[test]
    fn reports_the_title_takes_once_a_frame_leave_frames_without_motion() {
        let (jerk, empty, _) = play(1000, Read::ByTheTitle, false, 2000);
        println!("by the title: {:.1}%, {empty} frames without motion", jerk * 100.0);
        assert!(jerk > 0.5 && empty > 50, "{jerk}, {empty}");
    }

    #[test]
    fn a_report_is_shared_out_over_its_own_time_and_nothing_is_lost() {
        let mut path = Path::default();
        path.add(100_000, 8, -4, None);
        path.add(108_000, 8, -4, None);
        // The first of a motion took 10 ms at most.
        assert_eq!(path.take(90_000), [0.0, 0.0]);
        assert_eq!(path.take(95_000), [4.0, -2.0]);
        assert_eq!(path.take(102_000), [4.0 + 2.0, -3.0]);
        // Never back, and to the last report whatever the time.
        assert_eq!(path.take(50_000), [0.0, 0.0]);
        assert_eq!(path.take(900_000), [6.0, -3.0]);
        assert_eq!(path.take(900_001), [0.0, 0.0]);
        // A new motion after a rest, half handed out: the rest is dropped and counted.
        path.add(1_000_000, 10, 0, None);
        assert_eq!(path.take(995_000), [5.0, 0.0]);
        assert_eq!(path.clear(), [5, 0]);
        assert_eq!(path.take(2_000_000), [0.0, 0.0]);
        path.add(2_000_000, 0, 3, None);
        assert_eq!(path.take(2_000_000), [0.0, 3.0]);
    }

    #[test]
    fn a_long_time_without_a_look_keeps_the_whole_way_in_little_room() {
        let mut path = Path::default();
        (0..KEPT as u64 * 2).for_each(|n| path.add(1_000 + n * 125, 1, 0, None));
        assert_eq!(path.reports.len(), KEPT);
        assert_eq!(path.take(u64::MAX), [KEPT as f64 * 2.0, 0.0]);
    }

    #[test]
    fn the_moment_stands_still_in_the_tick_and_never_lies_ahead() {
        let mut pace = Pace::default();
        // Looks 10 ms into the tick, some late: the late ones do not move it.
        let into = |pace: &mut Pace, n: u64, look: u64| pace.moment(n * 30_000, n * 30_000 + look, 1_000) - n * 30_000;
        assert_eq!((1..200).map(|n| into(&mut pace, n, if n % 9 == 0 { 17_000 } else { 10_000 })).max(), Some(9_000));
        // One early look gets what there is, and does not move it.
        assert_eq!([into(&mut pace, 200, 4_000), into(&mut pace, 201, 10_000)], [4_000, 9_000]);
        // Looks that come earlier from now on: it follows by small steps.
        let steps: Vec<u64> = (202..400).map(|n| into(&mut pace, n, 6_000)).collect();
        assert_eq!(steps.last(), Some(&5_000));
        // (Cut to the look itself until it is there.)
        assert!(steps.windows(2).all(|w| w[0] >= w[1] && w[0] - w[1] <= STEP_US), "{steps:?}");
    }

    #[test]
    fn the_line_tells_the_uneven_turns_and_the_frames_without_motion() {
        let mut evenness = Evenness::default();
        let mut now = 0;
        let mut frame = |evenness: &mut Evenness, by: f64| {
            now += 30_000;
            let look = Look { tick: now, now: now + 10_000, moment: now + 8_000, clock_ms: (now / 1000) as u32 };
            evenness.frame(look, [by, 0.0]);
        };
        (0..30).for_each(|_| frame(&mut evenness, 100.0));
        assert!(evenness.taken().is_none(), "too few");
        for _ in 0..30 {
            [100.0, 0.0, 100.0, 100.0].into_iter().for_each(|by| frame(&mut evenness, by));
        }
        let said = evenness.taken().unwrap().text();
        assert!(said.contains("stood out from its neighbours by 0.0% (95th percentile 100.0), 30 in the middle"), "{said}");
        assert!(said.contains("the newest motion was 2.0 ms (95th percentile 2.0) old"), "{said}");
        // A rest between two motions is no jerk, and a hitch no frame.
        [0.0, 0.0, 0.0, 100.0].into_iter().for_each(|by| frame(&mut evenness, by));
        assert_eq!(evenness.empty, 0);
    }
}
