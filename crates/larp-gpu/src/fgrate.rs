//! Frame generation at a rate that is no whole number of pictures to each of the
//! title's frames: a multiplier from 1.1x up, or as many pictures a second as asked for
//! ([`Rate`]). Plain arithmetic, no card.
//!
//! Adding a picture to some frames only would show the motion in uneven steps. So the
//! pictures lie at even steps of their own over the title's frames: each is made for its
//! own moment between two of them ([`Phases`]), and shown at that moment. The title's own
//! picture is shown where one falls on it. Only MVFG makes a picture for any moment
//! ([`crate::mvfg`]); the others make theirs at even parts of a frame.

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

    /// The most pictures it shows to one frame. A target is held down to about 15 of the
    /// title's frames a second; below, there is too little to make pictures from.
    pub(crate) fn most(self) -> u32 {
        match self {
            Rate::Tenths(n) => n.div_ceil(10),
            Rate::Target(n) => n.div_ceil(15),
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
}

impl Phases {
    pub(crate) fn len(&self) -> u32 {
        self.n as u32
    }

    /// Those to generate.
    pub(crate) fn generated(&self) -> &[f32] {
        &self.at[..self.n - usize::from(self.own)]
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

/// Where the next picture falls.
#[derive(Debug)]
pub(crate) struct Steps {
    /// The steps between pictures from the title's last picture to the next one shown.
    owed: f64,
    /// The time between the title's frames, ms: a mean that keeps the sum of them, so
    /// that a target is met over time.
    frame: Option<f64>,
}

impl Steps {
    pub(crate) fn new() -> Steps {
        Steps { owed: 1.0, frame: None }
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
        let mut phases = Phases::default();
        // (Also one due just after the title's own is that one: made in the next frame it would be the same picture again.)
        let early = times * (1.0 - OWN);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(ms: f64) -> Duration {
        Duration::from_secs_f64(ms / 1e3)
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
        assert_eq!([0.1, 1.5, 2.9, 30.0, 40.0, 60.0].map(|v| Rate::of(v).unwrap().most()), [2, 3, 4, 2, 3, 4]);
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
}
