//! Where in the title's work on the graphics queue a picture that waits
//! ([`crate::fgpace`]) is put, with no queue of its own for it: plain
//! arithmetic, no card.
//!
//! On one queue a list runs when all sent before it has. With the card behind
//! the processor the title sends most of its next frame before the card has
//! begun it, and a picture sent at its time stands behind all of that: it comes
//! right before the next generated one, short and long steps in turn. So its time
//! is met by its place among the title's lists instead: it goes in front of the
//! list the card comes to at that time, in the middle of a submission too. What a
//! list costs is taken from where the pictures before came to the screen, by the
//! card's stamps ([`Places::landed`]).
//!
//! Where the card waits for the processor the place is not reached by the
//! picture's time, and the clock sends it ([`crate::fgpace::Line::next`]).
//!
//! That the title's own picture goes into the middle of the next frame's lists,
//! by a share of them corrected from the card's times, is from larpcity/larp
//! (GPL-3.0-or-later; its midframe pacing, 2x). The cost a list, 3x and 4x and the
//! cut within a submission are ours.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Pictures that can wait a frame: two generated ones and the title's own.
const MOST: usize = 3;

/// A step between two frames over this is no pace, in ms ([`crate::fgpace::PAUSE`]).
const PAUSE_MS: f64 = 250.0;

/// What is left of the cost seen where the card stood idle: it ran the lists in
/// less than the time that passed. The clock is to send the picture there, not
/// a few lists more than the last time.
const IDLE: f64 = 0.8;

/// A picture that was sent with the title's lists before it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Sent {
    /// Its place among its frame's, 1 the first that waits.
    pub(crate) nth: u32,
    /// The title's lists between the frame's first picture and it.
    pub(crate) lists: u32,
    /// The card had run all it was given.
    pub(crate) idle: bool,
}

/// What the card's stamps say of the pace and of the title's lists.
#[derive(Debug, Default)]
pub(crate) struct Places {
    /// Between the first pictures of two frames, ms.
    interval: Option<f64>,
    /// The last such time was over twice the interval, and was left out.
    outlier: bool,
    /// What one of the title's lists before the nth picture takes the card, ms.
    cost: [Option<f64>; crate::fgrate::PARTS],
}

impl Places {
    /// The title's lists the `nth` picture that waits goes behind, of a frame with
    /// `each` generated; `None` while not enough is known.
    #[cfg(test)]
    fn lists_before(&self, nth: u32, each: u32) -> Option<u32> {
        self.lists_for(nth, f64::from(nth) / f64::from(each + 1))
    }

    /// The same for a picture due `share` of the time between two frames after the first
    /// ([`crate::fgpace::Line::waits`]).
    pub(crate) fn lists_for(&self, nth: u32, share: f64) -> Option<u32> {
        let own = self.cost.get(nth.checked_sub(1)? as usize)?;
        let cost = own.or_else(|| {
            // By the nearest one's until it is known.
            let known = self.cost.iter().enumerate().filter_map(|(i, c)| Some((i.abs_diff(nth as usize - 1), (*c)?)));
            known.min_by_key(|k| k.0).map(|k| k.1)
        })?;
        let after = self.interval? * share;
        Some((after / cost).round().clamp(1.0, f64::from(u32::MAX - 1)) as u32)
    }

    /// The first pictures of two frames in a row came `ms` apart.
    pub(crate) fn interval(&mut self, ms: f64) {
        if !(ms > 0.0 && ms < PAUSE_MS) {
            self.outlier = false;
            return;
        }
        let Some(interval) = self.interval else {
            self.interval = Some(ms);
            return;
        };
        let outlier = ms > interval * 2.0;
        if !outlier {
            self.interval = Some(interval + (ms - interval) / 4.0);
        } else if self.outlier {
            self.interval = Some(ms);
        }
        self.outlier = outlier && !self.outlier;
    }

    /// A picture came to the screen `ms` after its frame's first.
    pub(crate) fn landed(&mut self, sent: Sent, ms: f64) {
        let Some(cost) = sent.nth.checked_sub(1).and_then(|n| self.cost.get_mut(n as usize)) else { return };
        if sent.lists == 0 || !(ms > 0.0 && ms < PAUSE_MS) {
            return;
        }
        let seen = ms / f64::from(sent.lists);
        let was = cost.unwrap_or(seen);
        *cost = Some(if sent.idle {
            was.min(seen * IDLE)
        } else {
            // (One frame with a stall in it, or with next to no work, moves it little.)
            was + (seen.clamp(was / 2.0, was * 2.0) - was) * 0.3
        });
    }
}

/// Whether pictures are put among the title's lists (`LARP_FG_PLACE`, on unless
/// an off word turns it off). Not with another program's `dxgi.dll` or `d3d12.dll`
/// beside ours, whose code would run in the middle of a submission, under its lock,
/// unless `LARP_FG_PLACE_GUESTS=1` asks for it. The log says which it is, once, as the
/// swap chain is made at the latest.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let guests = crate::fgcar::opt_in("LARP_FG_PLACE_GUESTS", std::env::var_os("LARP_FG_PLACE_GUESTS").as_deref());
        let (on, why) = chosen(crate::fgcar::on_unless_off("LARP_FG_PLACE"), crate::uploadheaps::proxy(), guests);
        tracing::info!("frame generation, how its pictures are timed: {why}");
        on
    })
}

/// [`on`], and why, for the log: `asked` by `LARP_FG_PLACE`, the `proxy` beside us, and whether
/// `LARP_FG_PLACE_GUESTS` lets them beside one.
fn chosen(asked: bool, proxy: Option<&str>, guests: bool) -> (bool, String) {
    const PLACES: &str = "by places among the game's lists";
    const CLOCK: &str = "by the clock alone, as in 1.0.13";
    match (asked, proxy) {
        (false, _) => (false, format!("{CLOCK} (LARP_FG_PLACE turns the places off)")),
        (true, None) => (true, format!("{PLACES}; no dxgi.dll or d3d12.dll of another program beside LumeGX")),
        (true, Some(proxy)) if guests => (true, format!("{PLACES}, with the {proxy} of another program beside LumeGX (LARP_FG_PLACE_GUESTS=1)")),
        (true, Some(proxy)) => {
            (false, format!("{CLOCK}, as a {proxy} of another program beside LumeGX is loaded (OptiScaler or ReShade, say); LARP_FG_PLACE_GUESTS=1 tries the places all the same"))
        }
    }
}

/// A `Present` at a place that took this long was held by more than Windows. That one
/// holds a call while three pictures wait for the screen, for two refreshes of a 60 Hz
/// screen at the longest: 33 ms. Measured there (RX 5700 XT): at 2x 31 ms at the
/// longest, at 3x 8 to 13 on average.
///
/// Those pictures are the card's to finish: where it makes them further apart than a
/// refresh, two of their steps are no longer than Windows' own hold (35 to 41 ms measured
/// at 20 frames a second and 2x, 25 ms a step), up to [`LONGEST`].
const LONG: Duration = Duration::from_millis(34);
const LONGEST: Duration = Duration::from_millis(100);
/// So many of them within [`LATELY`] (one of twice the length counts for two), or this
/// share of that time spent in such calls (3x at 1440p came to a third there): places
/// are left for [`REST`].
const MOST_LONG: u32 = 4;
const MOST_SHARE: f64 = 0.5;
/// A refresh of a 60 Hz screen. What the pictures' step is over it, a call waits for the
/// card alone, and that is not counted in the share: with the pictures 33 ms apart, calls of
/// 25 ms came to half the time with nothing holding them.
const REFRESH: Duration = Duration::from_micros(16_667);
const LATELY: Duration = Duration::from_secs(2);
/// The first rest: a hitch of the game's is over by then. Each one more is twice as long, up
/// to [`LONGEST_REST`], until places did well for [`WELL`]: what holds every call does so
/// again at once.
const REST: Duration = Duration::from_secs(2);
const LONGEST_REST: Duration = Duration::from_secs(60);
const WELL: Duration = Duration::from_secs(10);

/// How long the `Present` calls at a picture's place take. They run on the thread that
/// sends the title's lists, under the submission lock, so what holds one (another
/// program's frame limit or overlay) holds all of the title's submissions.
pub(crate) struct Calls {
    /// When each ended, what it took over the card's own steps, and for how many long ones it counts.
    lately: VecDeque<(Instant, Duration, u32)>,
    rests: u32,
    until: Option<Instant>,
}

pub(crate) static CALLS: Mutex<Calls> = Mutex::new(Calls::new());

/// Places are left for a while.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Left {
    /// The first time, or the first since places did well.
    pub(crate) first: bool,
    pub(crate) rest: Duration,
}

impl Calls {
    const fn new() -> Calls {
        Calls { lately: VecDeque::new(), rests: 0, until: None }
    }

    /// Whether pictures go by the clock now, as they did before there were places.
    pub(crate) fn rest(&self, now: Instant) -> bool {
        self.until.is_some_and(|until| now < until)
    }

    /// A call that ended `now` took `took`, with the pictures `step` apart. Rests are
    /// forgotten once places have done well for [`WELL`].
    pub(crate) fn took(&mut self, now: Instant, took: Duration, step: Duration) -> Option<Left> {
        if self.until.is_some_and(|until| now >= until + WELL) {
            self.rests = 0;
            self.until = None;
        }
        let long = LONG.max((step * 2).min(LONGEST));
        let held = took.saturating_sub(step.min(LONGEST).saturating_sub(REFRESH));
        self.lately.push_back((now, held, (took.as_micros() / long.as_micros()) as u32));
        while self.lately.front().is_some_and(|&(at, ..)| now.saturating_duration_since(at) > LATELY) {
            self.lately.pop_front();
        }
        let long: u32 = self.lately.iter().map(|&(.., long)| long).sum();
        let all: Duration = self.lately.iter().map(|&(_, took, _)| took).sum();
        if long < MOST_LONG && all < LATELY.mul_f64(MOST_SHARE) {
            return None;
        }
        self.lately.clear();
        let rest = (REST * (1 << self.rests.min(5))).min(LONGEST_REST);
        self.rests += 1;
        self.until = Some(now + rest);
        Some(Left { first: self.rests == 1, rest })
    }
}

/// How a picture was sent to be shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum How {
    /// The first generated one of a frame, which waits for nothing.
    First,
    /// At its place among the title's lists.
    Placed,
    /// By the clock.
    Clock,
    /// As it still waited at the title's next present.
    Present,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Way {
    pub(crate) how: How,
    /// The title's lists sent since the frame's first picture.
    pub(crate) lists: u32,
    /// The place it had and was not sent at.
    pub(crate) missed: Option<u32>,
}

/// Two pictures this close, in ms, are a pair: one is not seen at 60 Hz.
pub(crate) const CLOSE_MS: f64 = 8.0;

/// How the pictures were sent that came right behind another.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Pairs {
    last: Option<Way>,
    pub(crate) steps: u32,
    /// Pairs, by how the later one was sent ([`How`]).
    pub(crate) later: [u32; 4],
    /// Of those with a frame's first picture as the later one: how the one before was.
    /// That one is late then.
    pub(crate) before_first: [u32; 4],
    /// Pictures that missed their place: all, and those that made a pair, with the lists
    /// of their places and those they went behind, summed.
    pub(crate) missed: u32,
    pub(crate) missed_close: (u32, u64, u64),
}

impl Pairs {
    /// A picture came to the screen, `ms` after the one before (`None`: not known).
    pub(crate) fn shown(&mut self, way: Way, ms: Option<f64>) {
        self.missed += u32::from(way.missed.is_some());
        let before = self.last.replace(way);
        let Some(ms) = ms else { return };
        self.steps += 1;
        if ms >= CLOSE_MS {
            return;
        }
        self.later[way.how as usize] += 1;
        let mut late = Some(way);
        if way.how == How::First {
            late = before;
            if let Some(before) = before {
                self.before_first[before.how as usize] += 1;
            }
        }
        if let Some((lists, place)) = late.and_then(|w| Some((w.lists, w.missed?))) {
            let (n, places, sent) = &mut self.missed_close;
            (*n, *places, *sent) = (*n + 1, *places + u64::from(place), *sent + u64::from(lists));
        }
    }

    pub(crate) fn take(&mut self) -> Pairs {
        std::mem::replace(self, Pairs { last: self.last, ..Pairs::default() })
    }

    /// For the log.
    pub(crate) fn text(&self) -> String {
        let of = |by: &[u32; 4]| {
            let [first, placed, clock, present] = *by;
            format!("{placed} placed among the game's lists, {clock} sent by the clock, {present} at the game's present, {first} a frame's first")
        };
        let (n, places, sent) = self.missed_close;
        let mean = |sum: u64| sum as f64 / f64::from(n.max(1));
        format!(
            "{} of {} pictures came under {CLOSE_MS} ms behind another; the later one: {}; before a frame's first: {}; {} missed their \
             place, {n} of them in such pairs (their place at list {:.0} of the game's on average, sent behind list {:.0})",
            self.later.iter().sum::<u32>(),
            self.steps,
            of(&self.later),
            of(&self.before_first),
            self.missed,
            mean(places),
            mean(sent),
        )
    }
}

/// No picture waits for its place.
const NONE: u32 = u32::MAX;

/// The title's lists sent since the last frame's first picture, and how many of
/// them the next picture goes behind ([`NONE`]: none waits). The first is counted
/// by whoever submits, the second set by whoever holds the pictures; a list
/// counted to the frame before or after by that does no harm.
pub(crate) struct Mark {
    sent: AtomicU32,
    at: AtomicU32,
}

pub(crate) static MARK: Mark = Mark::new();

impl Mark {
    const fn new() -> Mark {
        Mark { sent: AtomicU32::new(0), at: AtomicU32::new(NONE) }
    }

    /// A frame's first picture was sent.
    pub(crate) fn begin(&self) {
        self.at.store(NONE, Relaxed);
        self.sent.store(0, Relaxed);
    }

    /// The next picture goes behind `lists` of them.
    pub(crate) fn set(&self, lists: Option<u32>) {
        self.at.store(lists.unwrap_or(NONE), Relaxed);
    }

    /// The lists the picture that waits goes behind, if one has a place.
    pub(crate) fn place(&self) -> Option<u32> {
        Some(self.at.load(Relaxed)).filter(|&at| at != NONE)
    }

    pub(crate) fn sent(&self) -> u32 {
        self.sent.load(Relaxed)
    }

    pub(crate) fn add(&self, lists: usize) {
        self.sent.fetch_add(lists as u32, Relaxed);
    }

    /// Whether a picture goes in front of the next list.
    pub(crate) fn reached(&self) -> bool {
        self.left() == Some(0)
    }

    /// How many more lists a picture that waits goes behind.
    fn left(&self) -> Option<usize> {
        let at = self.at.load(Relaxed);
        (at != NONE).then(|| at.saturating_sub(self.sent()) as usize)
    }

    /// The place in `from..to` of a submission's lists that a picture goes in
    /// front of, if one does: the first of `firsts` (where the lists of each of the
    /// title's begin, rising) at or behind its own. `to` itself is none: the
    /// next submission's first list is that place.
    pub(crate) fn cut(&self, firsts: &[usize], from: usize, to: usize) -> Option<usize> {
        let at = from + self.left()?;
        if at >= to {
            return None;
        }
        let first = firsts[firsts.partition_point(|&f| f < at)..].first().copied()?;
        (first < to).then_some(first)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_beside_another_programs_dll_only_where_asked_for() {
        for (asked, proxy, guests, on, says) in [
            (true, None, false, true, "by places"),
            (true, None, true, true, "no dxgi.dll"),
            (true, Some("dxgi.dll"), false, false, "as a dxgi.dll of another"),
            (true, Some("dxgi.dll"), true, true, "LARP_FG_PLACE_GUESTS=1)"),
            (false, Some("dxgi.dll"), true, false, "LARP_FG_PLACE turns"),
            (false, None, false, false, "LARP_FG_PLACE turns"),
        ] {
            let (is, why) = chosen(asked, proxy, guests);
            assert_eq!(is, on, "{asked} {proxy:?} {guests}");
            assert!(why.contains(says), "{why}");
            assert_eq!(why.contains("by places"), on, "{why}");
        }
    }

    fn seen(nth: u32, lists: u32, ms: f64) -> (Sent, f64) {
        (Sent { nth, lists, idle: false }, ms)
    }

    #[test]
    fn places_are_left_where_their_calls_are_held() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        // Calls of `long` ms, `apart` ms from one to the next: when places are left, if they are.
        let left = |calls: &mut Calls, from: Instant, long: &dyn Fn(u64) -> u64, apart: u64| {
            (0..2000).find_map(|n| {
                let now = from + ms(n * apart);
                calls.took(now, ms(long(n)), ms(16)).map(|left| (now, left))
            })
        };
        // Windows' own limit on a 60 Hz screen, as measured: 2x with up to 31 ms once in a
        // while, 3x with 13 on average, 33 every fifth.
        let held: [(&dyn Fn(u64) -> u64, u64); 3] = [
            (&|n: u64| if n % 20 == 0 { 31 } else { 4 }, 39),
            (&|n: u64| if n % 5 == 0 { 33 } else { 8 }, 29),
            // One in a while past it.
            (&|n: u64| if n % 60 == 0 { 42 } else { 13 }, 37),
        ];
        for (long, apart) in held {
            assert_eq!(left(&mut Calls::new(), start, long, apart), None);
        }
        // Every call held by a limiter, or by an overlay for long.
        for (long, apart, within) in [(40, 70, 300), (100, 140, 300), (16, 25, 2100), (500, 600, 1)] {
            let mut calls = Calls::new();
            let (at, first) = left(&mut calls, start, &|_| long, apart).expect("left");
            assert!(at <= start + ms(within), "{long}: {:?}", at - start);
            assert_eq!(first, Left { first: true, rest: REST });
            assert!(calls.rest(at) && calls.rest(at + REST - ms(1)) && !calls.rest(at + REST));
            // Again at once after each rest: twice as long each time, a minute at the most.
            let mut at = at + REST;
            for secs in [4, 8, 16, 32, 60, 60] {
                let (now, again) = left(&mut calls, at, &|_| long, apart).expect("left again");
                assert_eq!(again, Left { first: false, rest: Duration::from_secs(secs) });
                at = now + again.rest;
                assert!(calls.rest(at - ms(1)) && !calls.rest(at));
            }
        }
    }

    #[test]
    fn a_slow_games_own_waits_are_not_a_hold() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        // 20 frames a second at 2x, as measured: 22 ms on average, up to 41.
        let took = |calls: &mut Calls, from: Instant, step: u64| {
            (0..2000).find_map(|n| calls.took(from + ms(n * 50), ms(if n % 6 == 0 { 41 } else { 18 }), ms(step)))
        };
        assert_eq!(took(&mut Calls::new(), start, 25), None);
        assert!(took(&mut Calls::new(), start, 16).is_some());
        // The pictures 33 ms apart on average, 45 and 23 by turns, 30 calls a second.
        let slow = |took: u64| {
            let mut calls = Calls::new();
            (0..2000).find_map(|n| calls.took(start + ms(n * 33), ms(took), ms(if n % 3 == 0 { 45 } else { 23 })))
        };
        assert_eq!(slow(25), None);
        assert!(slow(33).is_some());
        // Held for long at any pace.
        let mut calls = Calls::new();
        assert!((0..4).any(|n| calls.took(start + ms(n * 300), ms(210), ms(120)).is_some()));
    }

    #[test]
    fn a_hitch_once_in_a_while_costs_a_short_rest() {
        let ms = Duration::from_millis;
        let (mut calls, mut now) = (Calls::new(), Instant::now());
        for _ in 0..5 {
            let left = (0..4).find_map(|_| calls.took(now, ms(200), ms(16))).expect("left");
            assert_eq!(left, Left { first: true, rest: REST });
            now += REST + WELL;
            assert_eq!(calls.took(now, ms(5), ms(16)), None);
        }
    }

    #[test]
    fn a_close_pair_is_counted_by_how_it_was_sent() {
        let way = |how, lists, missed| Way { how, lists, missed };
        let mut p = Pairs::default();
        p.shown(way(How::First, 0, None), None);
        p.shown(way(How::Placed, 60, None), Some(12.0));
        // Sent by the clock 5 ms behind it, past its place.
        p.shown(way(How::Clock, 150, Some(110)), Some(5.0));
        // The title's own late, at the title's present, and the next frame's first right behind.
        p.shown(way(How::First, 0, None), Some(14.0));
        p.shown(way(How::Present, 170, Some(80)), Some(20.0));
        p.shown(way(How::First, 0, None), Some(1.0));
        let took = p.take();
        assert_eq!((took.steps, took.later, took.before_first), (5, [1, 0, 1, 0], [0, 0, 0, 1]));
        assert_eq!((took.missed, took.missed_close), (2, (2, 190, 320)));
        let text = took.text();
        assert!(text.starts_with("2 of 5 pictures came under 8 ms") && text.contains("at list 95 ") && text.ends_with("list 160)"), "{text}");
        // What came last is known to the next stretch.
        p.shown(way(How::First, 0, None), Some(2.0));
        assert_eq!((p.later, p.before_first), ([1, 0, 0, 0], [1, 0, 0, 0]));
    }

    #[test]
    fn a_picture_goes_where_the_card_comes_to_at_its_time() {
        let mut p = Places::default();
        assert_eq!(p.lists_before(1, 1), None);
        p.interval(34.0);
        assert_eq!(p.lists_before(1, 1), None);
        // Behind all of the next frame, as the clock sends it with the card behind.
        let (sent, ms) = seen(1, 170, 34.0);
        p.landed(sent, ms);
        assert_eq!(p.lists_before(1, 1), Some(85));
        // The first half of the lists costs more than the second.
        for _ in 0..12 {
            let lists = p.lists_before(1, 1).unwrap();
            p.landed(Sent { nth: 1, lists, idle: false }, f64::from(lists) * 0.25);
        }
        assert!(p.lists_before(1, 1).unwrap().abs_diff(68) <= 1, "{p:?}");
        // 3x: each by its own, or by another's until it is known.
        let [first, second] = [1, 2].map(|nth| p.lists_before(nth, 2).unwrap());
        assert!(second.abs_diff(first * 2) <= 1, "{first} {second}");
        assert_eq!((p.lists_before(0, 1), p.lists_before(crate::fgrate::PARTS as u32 + 1, 8)), (None, None));
    }

    #[test]
    fn with_the_card_idle_the_place_stays_behind_the_clock() {
        let mut p = Places::default();
        p.interval(33.0);
        for _ in 0..20 {
            // 60 lists are there by the picture's time, and have run long before.
            p.landed(Sent { nth: 1, lists: 60, idle: true }, 16.5);
        }
        assert_eq!(p.lists_before(1, 1), Some(75));
        // The card falls behind: found again within some frames.
        for _ in 0..12 {
            p.landed(Sent { nth: 1, lists: 60, idle: false }, 30.0);
        }
        assert!(p.lists_before(1, 1).unwrap() < 35, "{p:?}");
    }

    #[test]
    fn one_long_frame_moves_the_place_little() {
        let mut p = Places::default();
        for _ in 0..10 {
            p.interval(34.0);
            p.landed(Sent { nth: 1, lists: 85, idle: false }, 17.0);
        }
        assert_eq!(p.lists_before(1, 1), Some(85));
        p.interval(120.0);
        p.interval(400.0);
        p.interval(34.0);
        assert_eq!(p.lists_before(1, 1), Some(85));
        p.landed(Sent { nth: 1, lists: 85, idle: false }, 100.0);
        assert!(p.lists_before(1, 1).unwrap() > 60);
        for wrong in [0.0, -3.0, f64::NAN, 1e9] {
            let was = p.lists_before(1, 1);
            p.landed(Sent { nth: 1, lists: 85, idle: false }, wrong);
            p.landed(Sent { nth: 1, lists: 0, idle: false }, 17.0);
            p.interval(wrong);
            assert_eq!(p.lists_before(1, 1), was);
        }
        // A second long one is the new pace.
        p.interval(80.0);
        p.interval(80.0);
        assert!(p.lists_before(1, 1).unwrap() > 85);
    }

    #[test]
    fn a_submission_is_cut_where_one_of_the_titles_lists_begins() {
        let mark = Mark::new();
        // Lists of the title's with one or two of ours before some of them.
        let firsts = [0, 2, 3, 6, 7];
        assert_eq!(mark.cut(&firsts, 0, 8), None);
        mark.set(Some(4));
        assert_eq!(mark.cut(&firsts, 0, 8), Some(6));
        assert_eq!(mark.cut(&firsts, 0, 6), None, "at its end: the next one's first");
        assert_eq!(mark.cut(&firsts, 0, 3), None);
        mark.add(3);
        assert!(!mark.reached());
        assert_eq!(mark.cut(&firsts, 0, 8), Some(2));
        assert_eq!(mark.cut(&firsts, 7, 8), None, "no list of the title's begins there");
        mark.add(3);
        assert!(mark.reached());
        assert_eq!(mark.cut(&firsts, 3, 8), Some(3), "late: at once");
        mark.begin();
        assert_eq!((mark.sent(), mark.cut(&firsts, 0, 8)), (0, None));
        assert!(!mark.reached());
    }

    /// A title and a card with one queue for the title's lists and our pictures.
    #[derive(Clone, Copy, Debug)]
    struct Play {
        /// What a frame takes the title's threads, and the card, ms.
        title: f64,
        card: f64,
        each: u32,
        /// Both come up to this many hundredths longer or shorter.
        jitter: u64,
        /// The title sends its lists in this many submissions.
        submissions: usize,
        /// Pictures go to their places, or by the clock alone.
        placed: bool,
        from_made: bool,
        /// Pictures at moments of their own, not `each` to a frame.
        rate: Option<crate::fgrate::Rate>,
    }

    struct Seen {
        /// Between two pictures, in parts of an even step.
        steps: Vec<f64>,
        /// Frames a second.
        rate: f64,
        /// Pictures a second.
        shown: f64,
        /// From a frame's present to its own picture on the screen, mean, ms.
        delay: f64,
    }

    impl Seen {
        fn near(&self) -> f64 {
            self.steps.iter().filter(|&&s| s < 0.4).count() as f64 / self.steps.len() as f64
        }

        fn at(&self, share: f64) -> f64 {
            let mut steps = self.steps.clone();
            steps.sort_by(f64::total_cmp);
            steps[((steps.len() - 1) as f64 * share) as usize]
        }
    }

    /// Plays 240 frames. A frame of the title's begins at its last present, or once
    /// the card has run the frame before that one; its lists differ in cost.
    fn play(p: Play) -> Seen {
        use crate::fgpace::{Line, Next, Shown};
        use crate::fgrate::{Phases, Steps};
        use std::time::{Duration, Instant};
        const FRAMES: usize = 240;
        const LISTS: usize = 170;
        const MAKING: f64 = 3.0;
        const SHOWING: f64 = 0.3;
        let zero = Instant::now();
        let at = |ms: f64| zero + Duration::from_secs_f64(ms / 1e3);
        let mut random = 12345u64;
        let mut some = || {
            random = random.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (random >> 33) as f64 / (1u64 << 31) as f64
        };
        let weigh = |i: usize| if i.is_multiple_of(17) { 12.0 } else if i < 60 { 2.0 } else { 1.0 };
        let whole: f64 = (0..LISTS).map(weigh).sum();
        let mark = Mark::new();
        let mut places = Places::default();
        let mut line: Line<usize> = Line::new();
        let (mut steps, mut moments) = (Steps::new(), Vec::<Phases>::new());
        // When the card has run all it was given.
        let mut free = 0.0f64;
        let run = |free: &mut f64, now: f64, ms: f64| {
            *free = free.max(now) + ms;
            *free
        };
        // What the stamps will say, each from when its list has run.
        let mut stamps: std::collections::VecDeque<(f64, usize, Option<Sent>)> = Default::default();
        let (mut first, mut screen) = ((usize::MAX, 0.0), Vec::<(f64, usize, Shown)>::new());
        let mut made = vec![f64::MAX; FRAMES];
        let mut presents = vec![0.0; FRAMES];
        let mut now = 0.0f64;
        let (mut wake, mut step, mut last) = (f64::MAX, 0, 0.0);
        let mut begun = 0.0;
        let mut scale = [1.0, 1.0];
        let mut n = 0;
        let mut done = 0.0;
        while n < FRAMES || wake < f64::MAX {
            // The title's next submission, or its present behind the last, or the thread's wake.
            let next = if n < FRAMES { begun + p.title * scale[0] * (step + 1) as f64 / (p.submissions + 1) as f64 } else { f64::MAX };
            now = next.min(wake).max(now);
            while let Some((there, of, sent)) = stamps.pop_front_if(|s| s.0 <= now).map(|s| (s.0, s.1, s.2.map(|x| (s.0, x)))) {
                match sent {
                    None => {
                        if first.0 != usize::MAX {
                            places.interval(there - first.1);
                        }
                        first = (of, there);
                    }
                    Some((there, sent)) if first.0 == of => places.landed(sent, there - first.1),
                    Some(_) => {}
                }
            }
            let show = |of: usize, shown: Shown, free: &mut f64, screen: &mut Vec<_>, stamps: &mut std::collections::VecDeque<_>, moments: &[Phases]| {
                let nth = match (p.rate, shown) {
                    (Some(_), _) => moments[of].part_of(shown),
                    (None, Shown::Generated(i)) => i as u32,
                    (None, Shown::Kept) => p.each,
                };
                let sent = Sent { nth, lists: mark.sent(), idle: *free <= now };
                let there = run(free, now, SHOWING);
                screen.push((there, of, shown));
                stamps.push_back((there, of, (nth > 0).then_some(sent)));
                if nth == 0 {
                    mark.begin();
                }
            };
            if next <= now && step < p.submissions {
                // One submission holds as much as the others together.
                let part = |s: usize| if s <= p.submissions / 2 { s * LISTS / (2 * p.submissions) } else { LISTS - (p.submissions - s) * LISTS / (2 * p.submissions) };
                let lists: Vec<usize> = (part(step)..part(step + 1)).collect();
                let firsts: Vec<usize> = (0..lists.len()).collect();
                let mut from = 0;
                while let Some(cut) = mark.cut(&firsts, from, lists.len()) {
                    mark.add(cut - from);
                    lists[from..cut].iter().for_each(|&i| { let _ = run(&mut free, now, weigh(i) / whole * p.card * scale[1]); });
                    from = cut;
                    let due = line.in_place(at(now)).unwrap();
                    show(due.of, due.shown, &mut free, &mut screen, &mut stamps, &moments);
                    let place = line.waits().filter(|_| p.placed).and_then(|(nth, share)| places.lists_for(nth, share));
                    line.has_place = place.is_some();
                    mark.set(place);
                }
                mark.add(lists.len() - from);
                lists[from..].iter().for_each(|&i| { let _ = run(&mut free, now, weigh(i) / whole * p.card * scale[1]); });
                step += 1;
            } else if next <= now {
                while let Some(due) = line.out(at(now)) {
                    show(due.of, due.shown, &mut free, &mut screen, &mut stamps, &moments);
                }
                if n > 0 {
                    line.presented(Duration::from_secs_f64((now - last) / 1e3));
                }
                (last, presents[n]) = (now, now);
                made[n] = run(&mut free, now, MAKING);
                if let Some(rate) = p.rate {
                    let step = if n > 0 { now - presents[n - 1] } else { p.title.max(p.card) };
                    moments.push(steps.next(rate, Duration::from_secs_f64(step / 1e3)));
                    line.push_phases(n as u64 + 1, at(now), moments[n], p.from_made, n);
                    // (The frame's own list is what the pictures are timed from.)
                    stamps.push_back((made[n], n, None));
                    mark.begin();
                } else {
                    line.push(n as u64 + 1, at(now), p.each, p.from_made, n);
                }
                // (The next begins once the card is done with the one before this.)
                begun = now.max(done);
                done = made[n];
                scale = [0; 2].map(|_: i32| 1.0 + (some() * 2.0 - 1.0) * p.jitter as f64 / 100.0);
                (n, step) = (n + 1, 0);
            }
            let reached = made.iter().filter(|&&m| m <= now).count() as u64;
            wake = loop {
                match line.next(at(now), false, |value| value <= reached) {
                    Next::Show(due) => show(due.of, due.shown, &mut free, &mut screen, &mut stamps, &moments),
                    Next::In(d) => break now + d.as_secs_f64() * 1e3 + some(),
                    Next::Idle => break f64::MAX,
                }
            };
            let place = line.waits().filter(|_| p.placed).and_then(|(nth, share)| places.lists_for(nth, share));
            line.has_place = place.is_some();
            mark.set(place);
        }
        // In the order of the frames, none of the title's own left out.
        assert!(screen.windows(2).all(|w| w[0].0 <= w[1].0 && w[0].1 <= w[1].1), "{p:?}");
        let own: Vec<_> = screen.iter().filter(|s| s.2 == Shown::Kept).collect();
        assert!(p.rate.is_some() || own.len() == FRAMES, "{p:?}");
        let from = screen.iter().position(|s| s.1 == 40).unwrap();
        let time = screen.last().unwrap().0 - screen[from].0;
        let even = time / (screen.len() - from - 1) as f64;
        Seen {
            steps: screen[from..].windows(2).map(|w| (w[1].0 - w[0].0) / even).collect(),
            rate: (FRAMES - 41) as f64 * 1e3 / (presents[FRAMES - 1] - presents[40]),
            delay: own.iter().filter(|s| s.1 >= 40).map(|s| s.0 - presents[s.1]).sum::<f64>() / (FRAMES - 40) as f64,
            shown: 1e3 / even,
        }
    }

    fn plays() -> impl Iterator<Item = Play> {
        // The card the limit, both about alike, the title's threads, and a cap.
        let loads = [(20.0, 30.0), (26.0, 28.0), (33.0, 33.0), (33.0, 20.0), (16.7, 6.0), (45.0, 50.0)];
        loads.into_iter().flat_map(|(title, card)| {
            (1..=3).flat_map(move |each| {
                [(0, 10), (8, 10), (8, 3)].map(|(jitter, submissions)| Play {
                    title,
                    card,
                    each,
                    jitter,
                    submissions,
                    placed: true,
                    from_made: true,
                    rate: None,
                })
            })
        })
    }

    #[test]
    fn on_one_queue_the_steps_are_even_with_the_card_behind() {
        for p in plays().filter(|p| p.card > p.title) {
            let s = play(p);
            assert!(s.near() < 0.05, "{p:?}: {:.2} near, {:.2} / {:.2}", s.near(), s.at(0.05), s.at(0.95));
            assert!(s.at(0.95) < 1.6, "{p:?}: {:.2}", s.at(0.95));
            // By the clock alone short and long ones come in turn.
            let clock = play(Play { placed: false, ..p });
            assert!(clock.at(0.95) > 1.5, "{p:?}: {:.2}", clock.at(0.95));
            // It costs the title nothing.
            assert!(s.rate > clock.rate * 0.99, "{p:?}: {} against {}", s.rate, clock.rate);
        }
    }

    /// Pictures at moments of their own come as evenly, at the rate asked for.
    #[test]
    fn on_one_queue_a_rate_is_held_in_even_steps() {
        use crate::fgrate::Rate;
        // 22, 25 and 28 frames a second: the card the limit, the title's threads the limit.
        for (title, card) in [(30.0, 42.0), (28.0, 36.7), (26.0, 32.4), (45.0, 25.0), (40.0, 22.0), (35.7, 20.0)] {
            for jitter in [0, 8] {
                for rate in [Rate::Target(30), Rate::Target(60), Rate::Tenths(12), Rate::Tenths(15), Rate::Tenths(25)] {
                    let p = Play { title, card, each: 1, jitter, submissions: 10, placed: true, from_made: true, rate: Some(rate) };
                    let s = play(p);
                    let want = match rate {
                        Rate::Target(n) => f64::from(n),
                        Rate::Tenths(n) => s.rate * f64::from(n) / 10.0,
                    };
                    println!(
                        "{title} / {card} ms, jitter {jitter}, {rate}: {:.1} of {:.1} frames, wanted {want:.1}; {:.2} near, {:.2} / {:.2} / {:.2}",
                        s.shown, s.rate, s.near(), s.at(0.05), s.at(0.5), s.at(0.95)
                    );
                    assert!((s.shown / want - 1.0).abs() < 0.05, "{p:?}: {:.1} shown, wanted {want:.1}", s.shown);
                    assert!(s.near() < 0.05, "{p:?}: {:.2} near", s.near());
                }
            }
        }
    }

    #[test]
    fn on_one_queue_a_card_that_keeps_up_is_paced_as_by_the_clock() {
        for p in plays().filter(|p| p.card <= p.title) {
            let (s, clock) = (play(p), play(Play { placed: false, ..p }));
            assert!(s.near() <= clock.near() + 0.02, "{p:?}: {:.2} against {:.2}", s.near(), clock.near());
            assert!(s.at(0.95) <= clock.at(0.95) + 0.1, "{p:?}: {:.2} against {:.2}", s.at(0.95), clock.at(0.95));
        }
    }

    #[test]
    #[ignore = "prints a table"]
    fn steps_at_a_target() {
        use crate::fgrate::Rate;
        for (title, card) in [(28.0, 34.0), (26.0, 36.0), (28.0, 40.0), (28.0, 45.0), (33.3, 31.0), (34.5, 33.0), (45.0, 45.0)] {
            for jitter in [3, 8] {
                for rate in [Rate::Target(30), Rate::Target(40), Rate::Target(60)] {
                    let told = [true, false].map(|placed| {
                        let s = play(Play { title, card, each: 1, jitter, submissions: 10, placed, from_made: true, rate: Some(rate) });
                        let off = s.steps.iter().map(|x| (x - 1.0).abs()).sum::<f64>() / s.steps.len() as f64;
                        format!("{:.1}/{:.1} {:.2} {:.2} {:.2} off {off:.3}", s.shown, s.rate, s.at(0.05), s.at(0.5), s.at(0.95))
                    });
                    println!("T {title}/{card} j{jitter} {rate}: {}", told.join(" | "));
                }
            }
        }
    }

    /// The clock from the card's first picture (1.0.12 on), from the title's present
    /// (as 1.0.11), and by place, for the report.
    #[test]
    #[ignore = "prints a table"]
    fn steps_on_one_queue() {
        for p in plays() {
            let told = [(false, true), (false, false), (true, true)].map(|(placed, from_made)| {
                let s = play(Play { placed, from_made, ..p });
                let (a, b, c) = (s.at(0.05), s.at(0.5), s.at(0.95));
                format!("{a:.2} {b:.2} {c:.2} near {:3.0} % {:.1} fps {:.0} ms", s.near() * 100.0, s.rate, s.delay)
            });
            println!("title {} card {} {}x jitter {} in {}: {}", p.title, p.card, p.each + 1, p.jitter, p.submissions, told.join(" | "));
        }
    }
}
