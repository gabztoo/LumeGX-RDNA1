//! When a blocking wait for a frame event may end ([`Pace`]), and what the screen says of the
//! pictures ([`Screen`]). Pure: no clock is read and nothing sleeps here.
//!
//! Always: a wait ends one interval of the frame-rate cap after the last one, or at once if it is
//! late. With `LARP_FRAME_PACER=1` two rules more, each only where it can show:
//!
//! - **Slower than the cap**, an early frame waits until about the time a frame usually takes. The
//!   usual time follows the frames by small, bounded steps, so late and early ones weigh alike and
//!   no line of finished frames builds up. A present does not show a picture the card still draws:
//!   a hold shorter than what the card needs from here ([`Pace::due`], `lag`) is not made.
//! - **At the cap**, without tearing, on a screen whose refresh the cap divides, the interval is that
//!   many of the screen's own refreshes, as the swap chain counts them. Else the two clocks slide
//!   past each other, and for a while pictures stand one refresh too long and too short in turn.
//!   Where they do all the same, the next frame comes a quarter of a refresh later, once.
//!
//! The ideas of holding to a learnt interval (MiB119 and skuza's vodka, and Mandy) and of counting
//! the screen's refreshes (PengVIn) are theirs, all GPL-3.0-or-later; the rules are written here.

use std::time::{Duration, Instant};

/// A gap this long (a load, a pause) says nothing of the frames after it.
const GONE: Duration = Duration::from_millis(250);
/// Frames looked at before the first hold.
const LEARN: u32 = 32;
/// A wait that ended this little late is the sleep's doing.
const OVERSLEPT: Duration = Duration::from_millis(2);

/// The waits for one kind of event.
#[derive(Default)]
pub(super) struct Pace {
    /// When the last one ended, as meant.
    ended: Option<Instant>,
    /// The time a frame usually takes from there to its own wait, and the frames it is learnt from.
    usual: Duration,
    seen: u32,
    /// Waits in a row that were not late.
    on_time: u32,
    /// The next one ends this much later, once: the phase to the screen moves.
    later: Duration,
    /// The wait under way is held over the cap.
    held: bool,
}

impl Pace {
    /// When the wait that begins `now` may end. `lag`: how long after such a wait began the card
    /// was done with the last picture; `None` without the pacer.
    pub(super) fn due(&mut self, now: Instant, interval: Duration, lag: Option<Duration>) -> Instant {
        let Some(ended) = self.ended else { return now };
        self.held = false;
        let capped = (ended + interval + std::mem::take(&mut self.later)).max(now);
        let took = now.saturating_duration_since(ended);
        let Some(lag) = lag.filter(|_| took <= GONE) else {
            self.seen = 0;
            return capped;
        };
        if self.seen == 0 {
            self.usual = took;
        }
        self.seen = self.seen.saturating_add(1);
        // An eighth of the way, a quarter of it at most.
        let most = self.usual / 4;
        self.usual = if took > self.usual {
            self.usual + (took - self.usual).min(most) / 8
        } else {
            self.usual - (self.usual - took).min(most) / 8
        };
        if self.seen < LEARN || self.usual < interval * 106 / 100 {
            return capped;
        }
        let hold = (ended + self.usual * 97 / 100).saturating_duration_since(now).min(self.usual / 4);
        self.held = hold > lag && now + hold > capped;
        if self.held { now + hold } else { capped }
    }

    pub(super) fn held(&self) -> bool {
        self.held
    }

    pub(super) fn later(&mut self, by: Duration) {
        self.later += by;
    }

    /// The wait that was `due` ended `now`. A sleep that ran a little over does not add up.
    pub(super) fn ended(&mut self, due: Instant, now: Instant) {
        let on_time = now.saturating_duration_since(due) < OVERSLEPT;
        self.on_time = if on_time { self.on_time.saturating_add(1) } else { 0 };
        self.ended = Some(if on_time { due } else { now });
    }

    /// The frames now on their way to the screen were all on time.
    pub(super) fn steady(&self) -> bool {
        self.on_time >= 6
    }
}

/// What a swap chain says of the last picture it showed (`DXGI_FRAME_STATISTICS`).
#[derive(Clone, Copy, Debug)]
pub(super) struct Said {
    /// Its number, and the refresh it came with.
    pub(super) picture: u32,
    pub(super) shown: u32,
    /// The last refresh, and when that was, in microseconds.
    pub(super) refresh: u32,
    pub(super) at_us: f64,
}

/// Refreshes counted before their length is used.
const COUNTED: u32 = 120;
/// Pictures between two moves of the phase: at least, and at most as moves do not help.
const APART: u32 = 8;
const MOST_APART: u32 = 512;

/// The screen's refreshes, and how the pictures stand on them.
pub(super) struct Screen {
    first: Option<Said>,
    last: Option<Said>,
    since: u32,
    apart: u32,
    /// For the log: pictures that stood too long or too short, and moves of the phase.
    pub(super) uneven: u32,
    pub(super) moves: u32,
}

impl Screen {
    pub(super) const fn new() -> Screen {
        Screen { first: None, last: None, since: 0, apart: APART, uneven: 0, moves: 0 }
    }

    /// Nothing is known (tearing, another swap chain's pictures, a screen without a fixed refresh).
    pub(super) fn forget(&mut self) {
        (self.first, self.last) = (None, None);
    }

    /// A refresh in microseconds, by at least `least` of them.
    fn length(&self, least: u32) -> Option<f64> {
        let (first, last) = (self.first?, self.last?);
        let counted = last.refresh.wrapping_sub(first.refresh);
        (counted >= least).then(|| (last.at_us - first.at_us) / f64::from(counted))
    }

    /// The refreshes in `interval` and their length together, if it is a whole number of them
    /// within half a percent.
    pub(super) fn whole(&self, interval: Duration) -> Option<(u32, Duration)> {
        let length = self.length(COUNTED)?;
        let asked = interval.as_secs_f64() * 1e6;
        let count = (asked / length).round();
        let whole = count * length;
        (count >= 1.0 && (whole - asked).abs() <= asked / 200.0).then(|| (count as u32, Duration::from_nanos((whole * 1e3) as u64)))
    }

    /// The swap chain said `said`; `each`: the refreshes a picture is to stand, where the clock is
    /// tied to them and the frames were on time. How much later the next frame has to come.
    pub(super) fn said(&mut self, said: Said, each: Option<u32>) -> Duration {
        let Some(last) = self.last else {
            (self.first, self.last) = (Some(said), Some(said));
            return Duration::ZERO;
        };
        let refreshes = said.refresh.wrapping_sub(last.refresh);
        if refreshes == 0 {
            return Duration::ZERO;
        }
        // Off the grid: a variable refresh, another screen, or a count that began anew.
        let off = self.length(8).is_some_and(|length| (said.at_us - last.at_us - f64::from(refreshes) * length).abs() > length / 8.0);
        if off || refreshes > 1000 {
            (self.first, self.last) = (Some(said), Some(said));
            return Duration::ZERO;
        }
        self.last = Some(said);
        self.since = self.since.saturating_add(1);
        if self.since >= MOST_APART {
            self.apart = APART;
        }
        let pictures = said.picture.wrapping_sub(last.picture);
        let Some(each) = each.filter(|_| pictures != 0) else { return Duration::ZERO };
        if said.shown.wrapping_sub(last.shown) == pictures.wrapping_mul(each) {
            return Duration::ZERO;
        }
        self.uneven += 1;
        if self.since < self.apart {
            return Duration::ZERO;
        }
        (self.since, self.apart) = (0, (self.apart * 2).min(MOST_APART));
        self.moves += 1;
        self.length(COUNTED).map_or(Duration::ZERO, |length| Duration::from_nanos((length * 250.0) as u64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(ms: f64) -> Duration {
        Duration::from_nanos((ms * 1e6) as u64)
    }

    /// Even noise from -1 to 1, the same in every run.
    fn noise(seed: &mut u64) -> f64 {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (*seed >> 33) as f64 / f64::from(1u32 << 30) - 1.0
    }

    /// The title's threads take `work` ms a frame, whatever a wait holds: when each frame came to
    /// its wait and when it was let go, in ms.
    fn waits(work: &[f64], cap: f64, lag: Option<f64>) -> Vec<(f64, f64)> {
        let zero = Instant::now();
        let (mut pace, mut ready, mut gone) = (Pace::default(), 0.0f64, 0.0f64);
        let mut out = Vec::new();
        for work in work {
            ready += work;
            let came = ready.max(gone);
            let due = pace.due(zero + ms(came), ms(cap), lag.map(ms));
            // The sleep runs a little over.
            gone = (due - zero).as_secs_f64() * 1e3;
            gone += if gone > came + 0.001 { 0.4 } else { 0.0 };
            pace.ended(due, zero + ms(gone));
            out.push((came, gone));
        }
        out
    }

    fn change_p95(waits: &[(f64, f64)]) -> f64 {
        let steps: Vec<_> = waits.windows(2).map(|w| w[1].1 - w[0].1).collect();
        let mut changes: Vec<_> = steps.windows(2).map(|s| (s[1] - s[0]).abs()).collect();
        changes.sort_by(f64::total_cmp);
        changes[changes.len() * 95 / 100]
    }

    fn uneven_work() -> Vec<f64> {
        let mut seed = 7;
        (0..3000).map(|i| if i / 500 % 2 == 0 { 24.0 } else { 34.0 } + 5.0 * noise(&mut seed)).collect()
    }

    #[test]
    fn uneven_frames_come_evener_and_none_is_lost() {
        let work = uneven_work();
        let (off, on) = (waits(&work, 16.667, None), waits(&work, 16.667, Some(0.0)));
        assert!(change_p95(&on) < 0.75 * change_p95(&off), "{} {}", change_p95(&on), change_p95(&off));
        assert!(on.last().unwrap().1 - off.last().unwrap().1 < 20.0);
        let held = on.iter().map(|(came, gone)| gone - came).sum::<f64>() / on.len() as f64;
        assert!(held < 2.5, "{held}");
    }

    #[test]
    fn a_late_frame_goes_at_once() {
        let mut work = vec![25.0; 200];
        work[100] = 60.0;
        let on = waits(&work, 16.667, Some(0.0));
        assert!((on[100].1 - on[100].0) < 0.001);
        // Even frames are not held at all.
        assert!(on.iter().all(|(came, gone)| gone - came < 0.001));
    }

    #[test]
    fn no_hold_that_the_card_hides() {
        let work = uneven_work();
        assert_eq!(waits(&work, 16.667, Some(12.0)), waits(&work, 16.667, None));
    }

    #[test]
    fn a_load_is_forgotten() {
        let (zero, mut pace) = (Instant::now(), Pace::default());
        let mut at = zero;
        for i in 0..100 {
            at += ms(if i % 2 == 0 { 22.0 } else { 30.0 });
            let due = pace.due(at, ms(16.667), Some(Duration::ZERO));
            pace.ended(due, due);
            at = due;
        }
        at += ms(400.0);
        assert_eq!(pace.due(at, ms(16.667), Some(Duration::ZERO)), at);
        pace.ended(at, at);
        for _ in 0..LEARN {
            at += ms(18.0);
            assert_eq!(pace.due(at, ms(16.667), Some(Duration::ZERO)), at);
            pace.ended(at, at);
        }
    }

    /// A screen of `refresh` ms that shows the newest finished picture at each refresh, a clock of
    /// `cap` ms, and pictures finished about `after` ms behind their present, `jitter` more or less.
    /// The share of pictures that did not stand for `each` refreshes, after the first ten seconds.
    fn stood_wrong(refresh: f64, cap: f64, each: u32, after: f64, jitter: f64, tied: bool, varies: bool) -> (f64, Screen) {
        let zero = Instant::now();
        let (mut pace, mut screen, mut seed) = (Pace::default(), Screen::new(), 3);
        let (mut gone, mut shown) = (0.0f64, Vec::<(u32, f64)>::new());
        let (mut done, mut next) = (std::collections::VecDeque::new(), 0);
        for picture in 0..20_000u32 {
            let whole = screen.whole(ms(cap)).filter(|_| tied);
            let due = pace.due(zero + ms(gone + 0.4 * cap), whole.map_or(ms(cap), |w| w.1), None);
            gone = (due - zero).as_secs_f64() * 1e3;
            pace.ended(due, zero + ms(gone));
            done.push_back((picture, gone + after + jitter * noise(&mut seed)));
            // The refreshes that have passed by now.
            while f64::from(next) * refresh <= gone {
                let mut newest = None;
                while done.front().is_some_and(|d| d.1 <= f64::from(next) * refresh) {
                    newest = done.pop_front();
                }
                if let Some((picture, _)) = newest {
                    shown.push((next, 0.0));
                    let at_us = f64::from(next) * refresh * 1e3 + if varies { 3000.0 * noise(&mut seed) } else { 0.0 };
                    let each = whole.filter(|_| pace.steady()).map(|w| w.0);
                    let later = screen.said(Said { picture, shown: next, refresh: next, at_us }, each);
                    pace.later(later);
                }
                next += 1;
            }
        }
        let late = &shown[600..];
        let wrong = late.windows(2).filter(|s| s[1].0 - s[0].0 != each).count();
        (wrong as f64 / late.len() as f64, screen)
    }

    #[test]
    fn a_cap_the_screen_divides_stays_on_its_refreshes() {
        let refresh = 1001.0 / 60.0;
        for (cap, each) in [(33.333, 2), (16.667, 1)] {
            for after in [1.0, 6.0, 11.0, 15.0] {
                let (off, _) = stood_wrong(refresh, cap, each, after, 1.0, false, false);
                let (on, screen) = stood_wrong(refresh, cap, each, after, 1.0, true, false);
                assert!(off > 0.01 && on < 0.002, "{cap} {after}: {off} {on} {}", screen.moves);
            }
        }
    }

    #[test]
    fn other_screens_are_left_alone() {
        let screen = |refresh: f64| {
            let mut screen = Screen::new();
            for i in 0..200u32 {
                screen.said(Said { picture: i, shown: i, refresh: i, at_us: f64::from(i) * refresh }, None);
            }
            screen
        };
        assert_eq!(screen(1e6 / 144.0).whole(ms(33.333)), None);
        assert_eq!(screen(1e6 / 59.0).whole(ms(16.667)), None);
        assert_eq!(screen(1e6 / 120.0).whole(ms(33.333)).unwrap().0, 4);
        // A refresh that follows the pictures has no length to count by.
        let (_, varies) = stood_wrong(1001.0 / 60.0, 33.333, 2, 6.0, 1.0, true, true);
        assert_eq!((varies.whole(ms(33.333)), varies.moves), (None, 0));
    }
}
