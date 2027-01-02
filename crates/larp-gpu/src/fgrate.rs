//! Frame generation at a rate that is no whole number of pictures to each of the
//! title's frames: a multiplier from 1.1x up, or as many pictures a second as asked for
//! ([`Rate`]). Plain arithmetic, no card.
//!
//! Adding a picture to some frames only would show the motion in uneven steps. So the
//! pictures lie at even steps of their own over the title's frames: each is made for its
//! own moment between two of them ([`Phases`]), and shown at that moment. The title's own
//! picture is shown where one falls on it. MVFG makes a picture for any moment
//! ([`crate::mvfg`]), and so does FSR 3.1.6 ([`crate::fsrfg`]); the others make theirs at even parts of a frame.

use std::time::Duration;

use crate::fgpace::Shown;

/// The most pictures shown to one of the title's frames.
pub(crate) const MOST: usize = 4;

/// The parts of a frame whose cost is kept apart. Of 3, 4, 5, 6, 8 and 12, played: 6 is a fifth
/// to a quarter nearer to even steps than 3 at a target; 12 more so, but slower to follow a scene
/// that grows heavier at once.
pub(crate) const PARTS: usize = 6;

/// Nearer than this to the title's own picture, that one is shown.
const OWN: f64 = 0.98;

/// A target this little over the title's rate adds no pictures.
const NEARLY: f64 = 1.03;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rate {
    /// So many tenths of a picture to each of the title's frames.
    Tenths(u32),
    /// So many pictures a second. A title that is faster is shown as it is.
    Target(u32),
}

impl Rate {
    /// The setting's value: the pictures generated to each frame, or from 10 up the
    /// pictures a second. `None` for a whole number, which every generator makes.
    pub(crate) fn of(value: f64) -> Option<Rate> {
        if value >= 10.0 {
            return Some(Rate::Target(value.min(1000.0) as u32));
        }
        let tenths = ((value + 1.0) * 10.0).round() as u32;
        (value > 0.0 && !tenths.is_multiple_of(10)).then_some(Rate::Tenths(tenths.min(10 * MOST as u32)))
    }

    /// As one number, for an atomic (0: none), and back.
    pub(crate) fn packed(rate: Option<Rate>) -> u32 {
        match rate {
            None => 0,
            Some(Rate::Tenths(n)) => n,
            Some(Rate::Target(n)) => n + 1000,
        }
    }

    pub(crate) fn unpacked(n: u32) -> Option<Rate> {
        match n {
            0 => None,
            1..1000 => Some(Rate::Tenths(n)),
            _ => Some(Rate::Target(n - 1000)),
        }
    }

    /// The most pictures it shows to one frame. A target of 30 is held down to 10 of the title's
    /// frames a second. With two to a frame it was held to 15 alone, and in heavy places, at 14 to
    /// 17 uneven ones, 30 became 27 or 28.
    pub(crate) fn most(self) -> u32 {
        match self {
            Rate::Tenths(n) => n.div_ceil(10),
            Rate::Target(n) => n.div_ceil(10),
        }
        .clamp(2, MOST as u32)
    }
}

impl std::fmt::Display for Rate {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Rate::Tenths(n) => write!(f, "{}.{}x", n / 10, n % 10),
            Rate::Target(n) => write!(f, "auto {n}"),
        }
    }
}

/// The moments of one frame's pictures, in parts of the way from the title's picture
/// before (0) to this one (1), rising.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Phases {
    at: [f32; MOST],
    n: usize,
    /// The last is the title's own picture.
    own: bool,
    /// The time the frame stands for, ms: its pictures and the next one's come at even steps if it is shown for so long.
    long: f32,
}

impl Phases {
    pub(crate) fn len(&self) -> u32 {
        self.n as u32
    }

    /// Those to generate.
    pub(crate) fn generated(&self) -> &[f32] {
        &self.at[..self.n - usize::from(self.own)]
    }

    pub(crate) fn long(&self) -> Duration {
        Duration::from_secs_f64(f64::from(self.long) / 1e3)
    }

    /// The same, the title's own picture made too where it is among them: turned on with the mouse ([`crate::latecam`]) it
    /// is another than the title drew.
    pub(crate) fn all_made(self) -> Phases {
        Phases { own: false, ..self }
    }

    pub(crate) fn at(&self, k: u32) -> f64 {
        self.at[..self.n].get(k as usize).map_or(1.0, |&t| f64::from(t))
    }

    pub(crate) fn last(&self) -> f64 {
        self.at(self.len().saturating_sub(1))
    }

    pub(crate) fn shown(&self, k: u32) -> Shown {
        if self.own && k + 1 == self.len() { Shown::Kept } else { Shown::Generated(k as usize) }
    }

    /// Which cost of the title's lists a picture at `t` goes by ([`crate::fgplace`]),
    /// which has one for each of [`PARTS`] of a frame.
    pub(crate) fn part(t: f64) -> u32 {
        (t * PARTS as f64).ceil().clamp(1.0, PARTS as f64) as u32
    }

    /// [`Phases::part`] of a picture of these.
    pub(crate) fn part_of(&self, shown: Shown) -> u32 {
        Phases::part(match shown {
            Shown::Generated(k) => self.at(k as u32),
            Shown::Kept => 1.0,
        })
    }
}

/// How far the next picture is moved, in steps between pictures. Where two pictures (or three to two frames) go with each
/// of the title's, as at 20 frames and a target of 40, all of the title's own can be among them; a late frame puts them out
/// of step for good. They go back a little with each frame, too little to be seen.
fn back_in_step(owed: f64, times: f64) -> f64 {
    let Some(parts) = [1.0, 2.0].into_iter().find(|parts| times > NEARLY && (times * parts - (times * parts).round()).abs() < 0.005 * times * parts) else { return 0.0 };
    ((owed * parts).round() / parts - owed).clamp(-0.03, 0.03)
}

/// Where the next picture falls.
#[derive(Debug)]
pub(crate) struct Steps {
    /// The steps between pictures from the title's last picture to the next one shown.
    owed: f64,
    /// The time between the title's frames, ms: a mean that keeps the sum of them, so
    /// that a target is met over time.
    frame: Option<f64>,
    /// The same, a slow one, where the pictures are shown at even steps; and of how many frames it is.
    even: Option<(f64, f64)>,
}

impl Steps {
    pub(crate) fn new() -> Steps {
        Steps { owed: 1.0, frame: None, even: None }
    }

    /// The title's own picture is shown alone; the next follow it.
    pub(crate) fn anew(&mut self) {
        self.owed = 1.0;
    }

    /// The pictures of a frame that came `step` after the one before.
    pub(crate) fn next(&mut self, rate: Rate, step: Duration) -> Phases {
        let step = step.as_secs_f64() * 1e3;
        let frame = self.frame.map_or(step, |was| was + (step - was) / 4.0);
        self.frame = Some(frame);
        self.even = None;
        self.pictures(rate, frame)
    }

    /// The same for pictures shown at even steps ([`crate::latecam`]). A title is seen to present its frames now 10 and now
    /// 120 ms after one another, though the card makes them every 60: by [`Steps::next`]'s mean a turn went faster and slower
    /// by a fifth. A new pace is taken once the quick mean is well off.
    pub(crate) fn next_even(&mut self, rate: Rate, step: Duration) -> Phases {
        let step = step.as_secs_f64() * 1e3;
        let quick = self.frame.map_or(step, |was| was + (step - was) / 4.0);
        self.frame = Some(quick);
        const OF: f64 = 24.0;
        let (frame, of) = match self.even {
            Some((was, of)) if (quick - was).abs() < 0.3 * was => (was + (step - was) / of, (of + 0.5).min(OF)),
            _ => (quick, 4.0),
        };
        self.even = Some((frame, of));
        self.pictures(rate, frame)
    }

    /// Those of a frame that stands for `frame` ms.
    fn pictures(&mut self, rate: Rate, frame: f64) -> Phases {
        let mut times = match rate {
            Rate::Tenths(n) => f64::from(n) / 10.0,
            Rate::Target(n) => f64::from(n) * frame / 1e3,
        }
        .min(f64::from(rate.most()));
        if times < NEARLY {
            // One to each, and in a few frames the title's own: no picture is made for nothing.
            times = 1.0;
            self.owed = (self.owed + 0.05).min(1.0);
        }
        let mut phases = Phases { long: frame as f32, ..Phases::default() };
        // (Also one due just after the title's own is that one: made in the next frame it would be the same picture again.)
        let early = times * (1.0 - OWN);
        // (Not so far back that the next is the picture before it over again.)
        self.owed = (self.owed + back_in_step(self.owed, times)).max(self.owed.min(early));
        while self.owed <= times + early + 1e-6 && phases.n < rate.most() as usize {
            let t = (self.owed / times).clamp(0.0, 1.0);
            phases.own = t >= OWN;
            phases.at[phases.n] = if phases.own { 1.0 } else { t as f32 };
            phases.n += 1;
            self.owed += 1.0;
        }
        self.owed = (self.owed - times).clamp(0.0, 1.0 + early);
        phases
    }
}

/// A target met with a whole number of pictures to each of the title's frames, as many as it takes: the title's own are among
/// them, and only `1 - 1 / count` of a frame late. At moments that go over the frames ([`Steps`]) each was held for a whole
/// frame, and nearly every picture shown was a generated one.
#[derive(Debug, Default)]
pub(crate) struct Whole {
    count: u32,
}

impl Whole {
    /// The pictures to a frame that stands for `long`, one of them the title's own, for `target` a second.
    pub(crate) fn next(&mut self, target: u32, long: Duration) -> u32 {
        let times = f64::from(target) * long.as_secs_f64();
        // (One more only when it is well short of the target, one less only when that is enough: not to and fro.)
        if times > f64::from(self.count) + 0.12 || times < f64::from(self.count) - 1.0 {
            self.count = (times - 0.06).ceil().clamp(1.0, MOST as f64) as u32;
        }
        // (None yet: a first frame too short to ask for one.)
        self.count.max(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_target_takes_whole_numbers_that_do_not_go_to_and_fro() {
        let mut whole = Whole::default();
        let of = |whole: &mut Whole, fps: f64| whole.next(60, ms(1e3 / fps));
        assert_eq!([31.0, 30.0, 29.0, 28.0, 29.0, 31.0].map(|fps| of(&mut whole, fps)), [2, 2, 2, 3, 3, 2]);
        assert_eq!([45.0, 59.0, 61.0, 57.0, 52.0, 19.0, 9.0].map(|fps| of(&mut whole, fps)), [2, 2, 1, 1, 2, 4, 4]);
        assert_eq!([0.0, 1.0, 2.0, 16.7].map(|gap| Whole::default().next(60, ms(gap))), [1; 4]);
    }

    fn ms(ms: f64) -> Duration {
        Duration::from_secs_f64(ms / 1e3)
    }

    /// Shown at even steps a frame stands for as long as the others, though they are presented far from evenly; and a new
    /// pace is taken within some frames.
    #[test]
    fn uneven_presents_stand_for_even_times() {
        let mut steps = Steps::new();
        (0..5).for_each(|_| drop(steps.next_even(Rate::Target(60), ms(240.0))));
        let long: Vec<f64> = (0..60).map(|n| steps.next_even(Rate::Target(60), ms(if n % 2 == 0 { 25.0 } else { 100.0 })).long().as_secs_f64() * 1e3).collect();
        assert!(long[20..].iter().all(|l| (55.0..70.0).contains(l)), "{long:.0?}");
    }

    #[test]
    fn a_whole_number_is_no_rate_and_each_rate_is_kept() {
        for whole in [0.0, 1.0, 2.0, 3.0] {
            assert_eq!(Rate::of(whole), None);
        }
        assert_eq!(Rate::of(0.1), Some(Rate::Tenths(11)));
        assert_eq!(Rate::of(2.9), Some(Rate::Tenths(39)));
        assert_eq!(Rate::of(30.0), Some(Rate::Target(30)));
        for rate in [None, Rate::of(0.2), Rate::of(30.0), Rate::of(60.0)] {
            assert_eq!(Rate::unpacked(Rate::packed(rate)), rate);
        }
        assert_eq!([0.2, 1.5, 30.0].map(|v| Rate::of(v).unwrap().to_string()), ["1.2x", "2.5x", "auto 30"]);
        assert_eq!([0.1, 1.5, 2.9, 30.0, 40.0, 60.0].map(|v| Rate::of(v).unwrap().most()), [2, 3, 4, 3, 4, 4]);
    }

    /// Every multiplier shows that many pictures, each the same step on from the one before.
    #[test]
    fn a_multiplier_moves_in_even_steps() {
        for tenths in (11..40).filter(|n| n % 10 != 0) {
            let rate = Rate::Tenths(tenths);
            let mut steps = Steps::new();
            let mut all = Vec::new();
            for n in 0..1000 {
                let p = steps.next(rate, ms(40.0));
                assert!((1..=rate.most()).contains(&p.len()), "{rate}: {p:?}");
                all.extend((0..p.len()).map(|k| f64::from(n) + p.at(k)));
            }
            assert!((all.len() as f64 / 1000.0 - f64::from(tenths) / 10.0).abs() < 0.005, "{rate}: {}", all.len());
            let even = 10.0 / f64::from(tenths);
            // (Next to the title's own picture that one is shown.)
            assert!(all.windows(2).all(|w| (w[1] - w[0] - even).abs() < 1.0 - OWN + 1e-3), "{rate}");
        }
    }

    /// A cap that goes evenly into the target: late frames do not keep the title's own pictures out for long, and the
    /// pictures stay even.
    #[test]
    fn the_titles_own_pictures_come_back_after_a_late_frame() {
        // (Of the title's frames at the cap, how many are shown.)
        for (cap, target, part) in [(20, 40, 1.0), (15, 30, 1.0), (30, 60, 1.0), (20, 60, 1.0), (20, 30, 0.5)] {
            let mut steps = Steps::new();
            let even = 1000.0 / f64::from(cap);
            let (mut time, mut own, mut all) = (0.0, 0, Vec::new());
            for n in 0..4000 {
                let step = if n % 100 == 50 { even + 7.0 } else { even };
                let phases = steps.next(Rate::Target(target), Duration::from_secs_f64(step / 1e3));
                own += u32::from(phases.own);
                all.extend(phases.at[..phases.n].iter().map(|t| time + f64::from(*t) * step));
                time += step;
            }
            let share = f64::from(own) / 4000.0;
            assert!(share > 0.6 * part, "{cap} to {target}: {share}");
            let want = 1000.0 / f64::from(target);
            let off = all.windows(2).filter(|w| (w[1] - w[0] - want).abs() > 0.06 * want).count();
            assert!((off as f64) < 0.06 * all.len() as f64, "{cap} to {target}: {off} of {} uneven", all.len());
        }
    }

    /// The player's case: 22 to 28 of the title's frames a second, 30 shown.
    #[test]
    fn a_target_is_met_however_the_titles_rate_moves() {
        for (low, high) in [(22.0, 28.0), (18.0, 29.0), (25.0, 25.0)] {
            let mut steps = Steps::new();
            let (mut time, mut shown) = (0.0, 0);
            for n in 0..2000 {
                let rate = low + (high - low) * (0.5 + 0.5 * (f64::from(n) / 23.0).sin());
                // Uneven frames too.
                let frame = 1e3 / rate * if n % 3 == 0 { 1.15 } else { 0.925 };
                let p = steps.next(Rate::Target(30), ms(frame));
                assert!(p.len() <= Rate::Target(30).most());
                // None is made that is the title's picture before it over again.
                assert!(p.generated().iter().all(|&t| t > 0.015), "{low} to {high}: {p:?}");
                shown += p.len();
                time += frame / 1e3;
            }
            assert!((f64::from(shown) / time - 30.0).abs() < 0.2, "{low} to {high}: {}", f64::from(shown) / time);
        }
    }

    /// Heavy places: 13 to 17 uneven frames a second, and 30 shown in every stretch of three seconds.
    #[test]
    fn a_target_of_30_is_held_in_heavy_places() {
        for rate in [13.0, 14.0, 15.0, 17.0] {
            let mut steps = Steps::new();
            let (mut time, mut shown) = (0.0, 0);
            for n in 0..3000u32 {
                let frame = 1e3 / rate * (1.0 + 0.3 * (f64::from(n * n % 101) / 50.0 - 1.0));
                shown += steps.next(Rate::Target(30), ms(frame)).len();
                time += frame;
                if time > 3000.0 {
                    let fps = f64::from(shown) / time * 1e3;
                    assert!((29.0..31.0).contains(&fps), "{rate}: {fps:.1}");
                    (time, shown) = (0.0, 0);
                }
            }
        }
    }

    /// A title at the target or over it gets no generated pictures.
    #[test]
    fn a_title_fast_enough_is_shown_as_it_is() {
        for rate in [30.0, 30.4, 45.0] {
            let mut steps = Steps::new();
            steps.owed = 0.3;
            let last = (0..40).map(|_| steps.next(Rate::Target(30), ms(1e3 / rate))).last().unwrap();
            assert!(last.len() == 1 && last.generated().is_empty(), "{rate}: {last:?}");
        }
    }

    /// A steady cap under a target (`LARP_REAL_FRAME_CAP`): the pictures a second that are the title's own, and
    /// the longest and shortest step between two pictures, ms. `late`: one frame in 100 comes 7 ms late.
    fn capped(cap: u32, target: u32, late: bool) -> (f64, f64, f64, f64) {
        let mut steps = Steps::new();
        let (mut time, mut own, mut all) = (0.0, 0, Vec::new());
        let frames = cap * 200;
        for n in 0..frames {
            let frame = f64::from((1_000_000 + cap / 2) / cap) / 1e3 + if late && n % 100 == 50 { 7.0 } else { 0.0 };
            let p = steps.next(Rate::Target(target), ms(frame));
            all.extend((0..p.len()).map(|k| time + p.at(k) * frame));
            own += u32::from(p.own);
            time += frame;
        }
        let gaps: Vec<f64> = all.windows(2).skip(20).map(|w| w[1] - w[0]).collect();
        let (short, long) = gaps.iter().fold((f64::MAX, 0.0f64), |(a, b), &g| (a.min(g), b.max(g)));
        (all.len() as f64 / time * 1e3, f64::from(own) / time * 1e3, short, long)
    }

    /// The target is met in even steps; how many are the title's own goes by the two rates. What a late frame
    /// does to that is for the steps to say; from 15 to 30 most stay the title's own.
    #[test]
    fn what_a_steady_cap_gives_with_a_target() {
        for target in [30, 40, 60] {
            for cap in 15..=60 {
                let ((shown, own, short, long), late) = (capped(cap, target, false), capped(cap, target, true));
                // (A cap just under the target is shown as it is.)
                let want = if f64::from(target) < f64::from(cap) * NEARLY { cap } else { target };
                assert!((shown - f64::from(want)).abs() < 0.1, "{cap} to {target}: {shown}");
                assert!(long - short < 3.0 * (1.0 - OWN) * 1e3 / f64::from(cap), "{cap} to {target}: {short} to {long}");
                match (cap, target) {
                    (25, 30) => assert!((own - 5.0).abs() < 0.1, "{own}"),
                    (20, 30) => assert!((own - 10.0).abs() < 0.1, "{own}"),
                    (15, 30) => assert!((own - 15.0).abs() < 0.1 && late.1 > 12.0, "{own}, {}", late.1),
                    (20, 40) => assert!((own - 20.0).abs() < 0.1, "{own}"),
                    _ => {}
                }
                println!("cap {cap} to {target}: {shown:.1} shown, {own:.1} own, steps {short:.1} to {long:.1} ms; with late frames {:.1} own of {:.1}", late.1, late.0);
            }
        }
    }
}
