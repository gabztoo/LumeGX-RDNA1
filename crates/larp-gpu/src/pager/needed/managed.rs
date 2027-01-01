//! Loading on a processor with few threads, managed while it is late: the player's choice
//! (`managed_loading`, off), or `LARP_STREAM_MANAGED`.
//!
//! The title's loader takes up to 512 loads at once and works through them by age. Where it does not
//! keep up, what is wanted now waits behind what was wanted seconds ago, and nothing of the title's
//! answers to that. With the loader and the streamer raised for good everything comes in time, and the
//! frame pays for all of it.
//!
//! So both only while loads are late ([`Behind`]): the two threads are raised
//! (`threadpol::streaming::lift`), and fewer loads are let in at once ([`Window`]). The others wait on
//! the title's side, where a wish that is not made again is gone and the greatest number goes first. The
//! lists are cut before the title takes them ([`choose`]): it empties them after each hand-over anyway
//! and makes them again.
//!
//! - Let in always: scripts, the interface, animations and the world's collision, also past a full
//!   loader, as [`super::before_issue`] does it for refused loads.
//! - What was held back for [`OLD`] goes first, for a part of the places. (A record keeps the source that
//!   asked first: what the world wanted once and a script needs now still counts as the world's.)
//! - Loads the pool refuses keep their places and do not count in the window, or it would never open.
//!   With many of them it is the pool that is late, not the processor: nothing is managed then.
//! - Nor while a loading screen is up, in the title's pauses and blocking loads, or in its two modes with
//!   twice the loads.
//!
//! While nothing is late this costs a look at a few counts at each hand-over.

use super::*;
use crate::threadpol::streaming;
use std::collections::VecDeque;

/// Held back so long, or the loader without a turn for [`STALLED`]: loads are late.
const LATE_AFTER: Duration = Duration::from_millis(250);
const STALLED: Duration = Duration::from_millis(100);
/// Nothing held back for longer than this, for [`CALM`]: they are late no more.
const IN_TIME: Duration = Duration::from_millis(100);
const CALM: Duration = Duration::from_millis(500);
/// Hand-overs that find the same turn of the loader before it counts as without one: a single long
/// frame is none of its doing.
const LOOKS: u32 = 3;
/// The loads a loader is to have for it to have work.
const WORK: u32 = 8;

/// The window holds what the loader gets through in this time, so a load let in is through in about it.
const THROUGH: Duration = Duration::from_millis(300);
const LEAST: u32 = 96;
const MOST: u32 = IN_FLIGHT;
/// All that loading may take of the processor, in percent; how often that is asked.
const SHARE_MOST: u32 = 12;
const ASKED: Duration = Duration::from_millis(500);
/// The window's part of that by which too much takes from it, and by which it comes back.
const SMALLEST: f32 = 0.25;

/// Held back so long, a load goes before greater numbers, for at most one place in [`OLD_PART`].
const OLD: Duration = Duration::from_secs(3);
const OLD_PART: usize = 4;
/// Said where one of those let in always waits for longer.
const LONG_WAIT: Duration = Duration::from_secs(1);

/// The title's lanes, in which its hand-over takes turns, by the source of a request (its table at
/// +0x61FDEC0).
const LANES: [u8; SOURCES] = [
    0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 3, 1, 1, 1, 2, 2, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 3, 3, 3, 3, 3, 5, 5, 6, 6,
    4, 4, 4, 4, 7, 7, 9, 0,
];
const LANE_COUNT: usize = 11;

/// What only the layer's front end knows: the processor time its storage workers have had, and whether
/// the title shows a loading screen.
struct Outside {
    storage: fn() -> Duration,
    loading: fn() -> bool,
}

static OUTSIDE: OnceLock<Outside> = OnceLock::new();

pub fn install(storage: fn() -> Duration, loading: fn() -> bool) {
    let _ = OUTSIDE.set(Outside { storage, loading });
}

/// It was managed at the last hand-over: once turned off, one more puts all back ([`State::end`]).
static ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(super) fn on() -> bool {
    #[cfg(test)]
    {
        false
    }
    #[cfg(not(test))]
    {
        streaming::managed() || ACTIVE.load(Relaxed)
    }
}

/// Whether loads are late, with two thresholds.
#[derive(Default)]
struct Behind {
    on: bool,
    calm: Option<Instant>,
}

impl Behind {
    /// The longest any load is held back at `now`, and whether the loader stands; `barred`: not now.
    fn look(&mut self, now: Instant, held: Duration, stalled: bool, barred: bool) -> bool {
        if barred {
            *self = Behind::default();
        } else if !self.on {
            self.on = held >= LATE_AFTER || stalled;
            self.calm = None;
        } else if held >= IN_TIME || stalled {
            self.calm = None;
        } else if now.duration_since(*self.calm.get_or_insert(now)) >= CALM {
            *self = Behind::default();
        }
        self.on
    }
}

/// Whether the loader has work and makes no turn.
#[derive(Default)]
struct Turns {
    seen: u64,
    /// Since when, and how many looks.
    same: Option<(Instant, u32)>,
}

impl Turns {
    fn stand(&mut self, now: Instant, turns: u64, loads: u32) -> bool {
        if turns == 0 || turns != self.seen || loads < WORK {
            (self.seen, self.same) = (turns, None);
            return false;
        }
        let (since, looks) = self.same.get_or_insert((now, 0));
        *looks += 1;
        *looks >= LOOKS && now.duration_since(*since) >= STALLED
    }
}

/// How many loads the loader may hold.
struct Window {
    /// Its loads at the last hand-over, those handed over in it with them.
    held: u32,
    /// What it finished, by hand-over, for the last [`THROUGH`], and their sum.
    done: VecDeque<(Instant, u32)>,
    sum: u32,
    part: f32,
    /// When the processor time was last asked for, and what loading had had.
    asked: Option<(Instant, Duration)>,
}

impl Window {
    const fn new() -> Window {
        Window { held: 0, done: VecDeque::new(), sum: 0, part: 1.0, asked: None }
    }

    /// A hand-over begins at `now` and finds `loads`.
    fn finds(&mut self, now: Instant, loads: u32) {
        let done = self.held.saturating_sub(loads);
        if done != 0 {
            self.done.push_back((now, done));
            self.sum += done;
        }
        while let Some(&(at, n)) = self.done.front().filter(|d| now.duration_since(d.0) > THROUGH) {
            debug_assert!(at <= now);
            self.sum -= n;
            self.done.pop_front();
        }
        self.held = loads;
    }

    fn size(&self) -> u32 {
        ((self.sum as f32 * self.part) as u32).clamp(LEAST, MOST)
    }

    /// The part by the share of the processor that loading takes: `spent` since the start, of `processors`.
    fn share(&mut self, now: Instant, processors: usize, spent: impl FnOnce() -> Duration) {
        if self.asked.is_some_and(|(at, _)| now.duration_since(at) < ASKED) {
            return;
        }
        let spent = spent();
        if let Some((at, before)) = self.asked.replace((now, spent)) {
            let all = now.duration_since(at).as_secs_f32() * processors.max(1) as f32;
            let much = spent.saturating_sub(before).as_secs_f32() * 100.0 > all * SHARE_MOST as f32;
            self.part = if much { (self.part * 0.75).max(SMALLEST) } else { (self.part * 1.15).min(1.0) };
        }
    }
}

/// A request in the title's lists.
#[derive(Clone, Copy)]
struct Wish {
    list: usize,
    at: usize,
    id: u32,
    number: f32,
    source: u16,
    /// Let in always.
    first: bool,
}

/// The numbers of the world's collision.
fn collision() -> Option<std::ops::Range<u32>> {
    static RANGE: OnceLock<std::ops::Range<u32>> = OnceLock::new();
    if RANGE.get().is_none() {
        let mut from = 0;
        for (store, end, _) in ranges() {
            if name_at(store).as_deref() == Some(COLLISION) {
                let _ = RANGE.set(from..end);
                break;
            }
            from = end;
        }
    }
    RANGE.get().cloned()
}

/// # Safety
/// As [`super::before_issue`].
unsafe fn wishes(manager: *const u8) -> Vec<Wish> {
    let collision = collision().unwrap_or(0..0);
    let mut all = Vec::new();
    // SAFETY: the lists the title is about to read, on this thread, as in [`keep_needed`].
    unsafe {
        let lists = manager.add(LISTS).cast::<u32>().read_unaligned() as usize;
        let first = manager.add(LIST_AT).cast::<*const u8>().read_unaligned();
        for list in 0..lists {
            let l = first.add(list * LIST_SIZE);
            let n = l.add(LIST_COUNT).cast::<u32>().read_unaligned() as usize;
            if n == 0 {
                continue;
            }
            let requests = l.add(LIST_REQUESTS).cast::<*const u8>().read_unaligned();
            for at in 0..n {
                let r = requests.add(at * REQUEST);
                let id = r.cast::<u32>().read_unaligned() & clips::NUMBER;
                let source = r.add(REQUEST_SOURCE).cast::<u16>().read_unaligned();
                let first = is_marked(source) || ANIMATIONS.contains(&source) || collision.contains(&id);
                all.push(Wish { list, at, id, number: r.add(4).cast::<f32>().read_unaligned(), source, first });
            }
        }
    }
    all
}

/// Which of these go in with `room` places for those not let in always, held back for `ages` so far: in
/// the title's order, each lane's greatest number first and the lanes in turn, after the old ones' part.
fn choose(all: &[Wish], ages: &[Duration], room: usize) -> Vec<bool> {
    let mut goes: Vec<bool> = all.iter().map(|w| w.first).collect();
    if room == 0 {
        return goes;
    }
    let greater = |&a: &usize, &b: &usize| all[a].number.total_cmp(&all[b].number);
    let mut left = room;
    let mut old: Vec<usize> = (0..all.len()).filter(|&i| !goes[i] && ages[i] >= OLD).collect();
    old.sort_unstable_by(|a, b| ages[*b].cmp(&ages[*a]));
    for i in old.into_iter().take(room.div_ceil(OLD_PART)) {
        goes[i] = true;
        left -= 1;
    }
    let mut lanes: [Vec<usize>; LANE_COUNT] = Default::default();
    for i in (0..all.len()).filter(|&i| !goes[i]) {
        lanes[usize::from(LANES.get(usize::from(all[i].source)).copied().unwrap_or(0))].push(i);
    }
    lanes.iter_mut().for_each(|l| l.sort_unstable_by(greater));
    while left != 0 {
        let before = left;
        for lane in &mut lanes {
            if left == 0 {
                break;
            }
            if let Some(i) = lane.pop() {
                goes[i] = true;
                left -= 1;
            }
        }
        if before == left {
            break;
        }
    }
    goes
}

/// Leaves in the title's lists what `goes`, in its order.
///
/// # Safety
/// As [`wishes`], which `all` is from, with nothing changed since.
unsafe fn cut(manager: *mut u8, all: &[Wish], goes: &[bool]) {
    // SAFETY: by the contract.
    unsafe {
        let lists = manager.add(LIST_AT).cast::<*mut u8>().read_unaligned();
        let mut i = 0;
        while i < all.len() {
            let list = all[i].list;
            let l = lists.add(list * LIST_SIZE);
            let requests = l.add(LIST_REQUESTS).cast::<*mut u8>().read_unaligned();
            let mut to = 0;
            while i < all.len() && all[i].list == list {
                if goes[i] {
                    if to != all[i].at {
                        std::ptr::copy_nonoverlapping(requests.add(all[i].at * REQUEST), requests.add(to * REQUEST), REQUEST);
                    }
                    to += 1;
                }
                i += 1;
            }
            l.add(LIST_COUNT).cast::<u32>().write_unaligned(to as u32);
        }
    }
}

/// How many requests the title's lists hold.
///
/// # Safety
/// As [`wishes`].
unsafe fn count(manager: *const u8) -> u32 {
    // SAFETY: by the contract.
    unsafe {
        let lists = manager.add(LISTS).cast::<u32>().read_unaligned() as usize;
        let first = manager.add(LIST_AT).cast::<*const u8>().read_unaligned();
        (0..lists).map(|i| first.add(i * LIST_SIZE + LIST_COUNT).cast::<u32>().read_unaligned()).sum()
    }
}

/// Of the minute, for the log.
#[derive(Default)]
struct Minute {
    since: Option<Instant>,
    began: u32,
    late: Duration,
    /// Hand-overs while they were late, the windows in them together, the least.
    looks: u32,
    windows: u64,
    least: u32,
    held_back: u64,
    /// The longest one of those let in always was held back, and any other.
    longest: [Duration; 2],
}

struct State {
    behind: Behind,
    turns: Turns,
    window: Window,
    /// The longest a load was held back at the last hand-over that cut the lists.
    held: Duration,
    last: Option<Instant>,
    minute: Minute,
    /// Since the start.
    times: u64,
}

static STATE: Mutex<State> = Mutex::new(State::new());

impl State {
    const fn new() -> State {
        let minute = Minute {
            since: None,
            began: 0,
            late: Duration::ZERO,
            looks: 0,
            windows: 0,
            least: u32::MAX,
            held_back: 0,
            longest: [Duration::ZERO; 2],
        };
        State {
            behind: Behind { on: false, calm: None },
            turns: Turns { seen: 0, same: None },
            window: Window::new(),
            held: Duration::ZERO,
            last: None,
            minute,
            times: 0,
        }
    }

    fn say(&mut self, now: Instant) {
        let since = *self.minute.since.get_or_insert(now);
        if now.duration_since(since) < SAY {
            return;
        }
        let m = std::mem::replace(&mut self.minute, Minute { since: Some(now), least: u32::MAX, ..Minute::default() });
        if m.looks == 0 {
            return;
        }
        let tenths = |d: Duration| (d.as_secs_f64() * 10.0).round() / 10.0;
        tracing::info!(
            times = m.began,
            times_in_all = self.times,
            late_s = tenths(m.late),
            of_s = tenths(now.duration_since(since)),
            window_least = m.least,
            window_mean = m.windows / u64::from(m.looks),
            held_back = m.held_back,
            longest_s = tenths(m.longest[1]),
            longest_first_s = tenths(m.longest[0]),
            "late loads: managed for a part of the last minute (window: loads the game's loader may hold; held_back: at each \
             hand-over anew; longest_first_s: of scripts, the interface, animations and collision, let in always)"
        );
    }
}

/// How many loads the pool refuses now, tried within the last second.
fn stuck(now: Instant) -> u32 {
    known().waits.values().filter(|w| now.duration_since(w.tried) < LATE).count() as u32
}

/// The title is about to hand its requests over at `now`: its loader has `loads` of `bound`, and `held` is
/// the longest any was held back so far where that is full. `None`: goes on as without this; else what
/// [`super::before_issue`] is to give.
///
/// # Safety
/// As [`super::before_issue`].
pub(super) unsafe fn before_issue(
    manager: *mut u8,
    loads: u32,
    bound: u32,
    held: Duration,
    now: Instant,
) -> Option<Option<(u32, u32)>> {
    let managed = streaming::managed();
    ACTIVE.store(managed, Relaxed);
    if !managed {
        STATE.lock().unwrap_or_else(|e| e.into_inner()).end(streaming::lift);
        return None;
    }
    // SAFETY: by the contract.
    let barred = bound != IN_FLIGHT
        || OUTSIDE.get().is_some_and(|o| (o.loading)())
        || pressure::blocking()
        || title().streaming_pause();
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: as above.
    unsafe { s.before_issue(manager, loads, bound, held, now, barred, streaming::turns(), streaming::lift) }
}

impl State {
    /// The player has turned it off: everything is the title's own, and begins anew if it is turned on again.
    fn end(&mut self, lift: impl Fn(bool)) {
        if self.behind.on {
            lift(false);
        }
        *self = State { times: self.times, ..State::new() };
    }

    /// # Safety
    /// As [`super::before_issue`].
    #[allow(clippy::too_many_arguments)]
    unsafe fn before_issue(
        &mut self,
        manager: *mut u8,
        loads: u32,
        bound: u32,
        held: Duration,
        now: Instant,
        barred: bool,
        turns: u64,
        lift: impl Fn(bool),
    ) -> Option<Option<(u32, u32)>> {
        let passed = self.last.replace(now).map_or(Duration::ZERO, |at| now.duration_since(at));
        self.window.finds(now, loads);
        let stalled = self.turns.stand(now, turns, loads);
        let held = held.max(std::mem::take(&mut self.held));
        let was = self.behind.on;
        let stuck = if !barred && (was || stalled || held >= LATE_AFTER) { stuck(now) } else { 0 };
        let on = self.behind.look(now, held, stalled, barred || stuck * 4 > loads);
        if on != was {
            lift(on);
            if on {
                self.times += 1;
                self.minute.began += 1;
            } else {
                self.window.part = 1.0;
                self.window.asked = None;
            }
        }
        self.say(now);
        let free = bound.saturating_sub(loads);
        if !on {
            // SAFETY: by the contract.
            self.window.held += unsafe { count(manager) }.min(free);
            return None;
        }
        let spent = || OUTSIDE.get().map_or(Duration::ZERO, |o| (o.storage)()) + streaming::time();
        self.window.share(now, crate::threadpol::usable_processors(), spent);
        let size = self.window.size();
        let m = &mut self.minute;
        m.late += if was { passed } else { Duration::ZERO };
        m.looks += 1;
        m.windows += u64::from(size);
        m.least = m.least.min(size);
        // SAFETY: by the contract.
        let all = unsafe { wishes(manager) };
        let first = all.iter().filter(|w| w.first).count() as u32;
        let room = size.saturating_sub(loads.saturating_sub(stuck)).min(free);
        if free != 0 && all.len() as u32 - first <= room {
            self.window.held += (all.len() as u32).min(free);
            return Some(None);
        }
        let ages = held::ages(all.iter().map(|w| w.id), now);
        let goes = choose(&all, &ages, room as usize);
        let going = goes.iter().filter(|&&g| g).count() as u32;
        // Past a full loader: a few at a time, so many in all.
        let most = (bound + PAST).min(IN_FLIGHT_MOST - SPARE);
        let let_past = if free == 0 { going.min(AT_ONCE).min(most.saturating_sub(loads)) } else { 0 };
        let back: Vec<Wish> = all.iter().zip(&goes).filter(|(_, g)| !**g || free == 0 && let_past == 0).map(|(w, _)| *w).collect();
        let asked: Vec<(u32, bool)> = back.iter().map(|w| (w.id, ANIMATIONS.contains(&w.source))).collect();
        // (At a full loader they are noted already.)
        let ages = if free == 0 { held::ages(asked.iter().map(|a| a.0), now) } else { held::left(&asked, now) };
        for (w, &age) in back.iter().zip(&ages) {
            let longest = &mut self.minute.longest[usize::from(!w.first)];
            *longest = (*longest).max(age);
            self.held = self.held.max(age);
        }
        self.minute.held_back += back.len() as u64;
        if free == 0 && let_past == 0 {
            return Some(None);
        }
        // SAFETY: by the contract.
        unsafe { cut(manager, &all, &goes) };
        if free != 0 {
            self.window.held += going.min(free);
            return Some(None);
        }
        self.window.held += let_past;
        LET_PAST.fetch_add(u64::from(let_past), Relaxed);
        let lowered = bound - let_past;
        // SAFETY: as in [`super::before_issue`].
        unsafe { manager.add(LOADS).cast::<u32>().write_unaligned(lowered) };
        Some(Some((loads, lowered)))
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Manager, full, try_load};
    use super::*;
    use std::cell::Cell;

    const FRAME: Duration = Duration::from_millis(20);
    const MS: Duration = Duration::from_millis(1);

    fn wish(source: u16, number: f32) -> Wish {
        Wish { list: 0, at: 0, id: 0, number, source, first: is_marked(source) || ANIMATIONS.contains(&source) }
    }

    #[test]
    fn late_begins_and_ends_at_different_lines() {
        let start = Instant::now();
        let mut b = Behind::default();
        // Never late: never on.
        for n in 0..1000 {
            assert!(!b.look(start + FRAME * n, MS * 249, false, false));
        }
        assert!(b.look(start, MS * 250, false, false));
        // Between the lines it stays, however long.
        for n in 1..1000 {
            assert!(b.look(start + FRAME * n, MS * 100, false, false));
        }
        let start = start + FRAME * 1000;
        // In time for less than the pause, late again: the pause begins anew.
        assert!(b.look(start, MS * 99, false, false));
        assert!(b.look(start + MS * 480, MS * 99, false, false));
        assert!(b.look(start + MS * 490, MS * 100, false, false));
        assert!(b.look(start + MS * 500, MS * 0, false, false));
        assert!(b.look(start + MS * 999, MS * 0, false, false));
        assert!(!b.look(start + MS * 1000, MS * 0, false, false));
        // A held back load at the line between does not begin it.
        assert!(!b.look(start + MS * 1020, MS * 200, false, false));
        // Barred ends it at once; the loader without a turn begins it.
        assert!(b.look(start + MS * 1040, MS * 0, true, false));
        assert!(!b.look(start + MS * 1060, MS * 900, true, true));
    }

    #[test]
    fn a_loader_that_stands_is_told_from_one_long_frame() {
        let start = Instant::now();
        let mut t = Turns::default();
        assert!(!t.stand(start, 5, 100));
        assert!(!t.stand(start + MS, 5, 100));
        assert!(!t.stand(start + MS * 300, 5, 100), "one long frame");
        assert!(t.stand(start + MS * 320, 5, 100));
        assert!(!t.stand(start + MS * 340, 6, 100), "a turn");
        let mut t = Turns::default();
        assert!((0..50).all(|n| !t.stand(start + FRAME * n, 0, 100)), "its turns are not seen");
        assert!((0..50).all(|n| !t.stand(start + FRAME * n, 7, 7)), "nothing to do");
    }

    #[test]
    fn the_window_is_what_gets_through_and_less_where_loading_takes_too_much() {
        let start = Instant::now();
        let mut w = Window::new();
        w.held = 512;
        w.finds(start, 512);
        assert_eq!(w.size(), LEAST);
        // Twenty a frame of 20 ms: fifteen or sixteen frames of them.
        for n in 1..100 {
            w.held = 512;
            w.finds(start + FRAME * n, 492);
        }
        assert!((300..=320).contains(&w.size()), "{}", w.size());
        let now = start + FRAME * 100;
        let mut spent = Duration::ZERO;
        w.share(now, 8, || spent);
        // 13 % of eight processors in half a second.
        for n in 1..=3 {
            spent += MS * 520;
            w.share(now + ASKED * n, 8, || spent);
        }
        assert!((0.42..0.43).contains(&w.part));
        w.share(now + ASKED * 3 + MS, 8, || panic!("asked every half second"));
        for n in 4..30 {
            spent += MS * 440;
            w.share(now + ASKED * n, 8, || spent);
        }
        assert_eq!(w.part, 1.0);
        for n in 30..60 {
            spent += MS * 900;
            w.share(now + ASKED * n, 8, || spent);
        }
        assert_eq!(w.part, SMALLEST);
        // Long after the last one: the least, and never more than the title's own.
        w.finds(now + Duration::from_secs(60), 492);
        assert_eq!(w.size(), LEAST);
        (w.sum, w.part) = (5000, 1.0);
        assert_eq!(w.size(), 512);
    }

    #[test]
    fn the_greatest_numbers_go_by_lanes_and_some_have_no_limit() {
        let all = [wish(1, 1.0), wish(1, 9.0), wish(1, 5.0), wish(31, 0.5), wish(31, 0.1), wish(40, 0.0), wish(16, 0.0), wish(44, 0.0)];
        let none = vec![Duration::ZERO; all.len()];
        let first = [false, false, false, false, false, true, true, true];
        assert_eq!(choose(&all, &none, 0), first);
        let with = |more: &[usize]| {
            let mut to = first;
            more.iter().for_each(|&i| to[i] = true);
            to
        };
        assert_eq!(choose(&all, &none, 2), with(&[1, 3]));
        assert_eq!(choose(&all, &none, 3), with(&[1, 3, 2]));
        assert_eq!(choose(&all, &none, 50), [true; 8]);
        // The oldest has one place in four.
        let mut ages = none.clone();
        (ages[0], ages[4]) = (OLD, OLD * 2);
        assert_eq!(choose(&all, &ages, 2), with(&[4, 1]));
        // Sources past the table, and a number that is none.
        assert_eq!(choose(&[wish(900, f32::NAN)], &none[..1], 1), [true]);
    }

    /// A title that asks for `world` loads of the world and one of a script at each hand-over.
    struct Title {
        s: State,
        now: Instant,
        turns: u64,
        lifts: Cell<Vec<bool>>,
        barred: bool,
    }

    impl Title {
        fn new() -> Title {
            Title { s: State::new(), now: Instant::now(), turns: 1, lifts: Cell::default(), barred: false }
        }
        /// The next hand-over with `loads` in the loader: how many are left of each list, and the count the
        /// title sees.
        fn hand_over(&mut self, mode: u32, loads: u32, lists: &[&[u16]]) -> (Vec<usize>, u32) {
            self.now += FRAME;
            self.turns += 1;
            let mut m = Manager::new(mode, loads, lists);
            let at = m.at.as_mut_ptr();
            let bound = if mode == 0 { IN_FLIGHT } else { IN_FLIGHT_MOST };
            let lift = |up| {
                let mut l = self.lifts.take();
                l.push(up);
                self.lifts.set(l);
            };
            // SAFETY: a manager of the title's shape, the test's own.
            let was = unsafe {
                let held = if loads >= bound { held::before_issue(at, self.now) } else { Duration::ZERO };
                self.s.before_issue(at, loads, bound, held, self.now, self.barred || mode != 0, self.turns, lift)
            };
            let seen = m.loads();
            // SAFETY: as above.
            unsafe { after_issue(at, was.flatten()) };
            assert_eq!(m.loads(), loads, "put back");
            ((0..lists.len()).map(|i| m.numbers(i).len()).collect(), seen)
        }
    }

    #[test]
    fn nothing_is_touched_while_nothing_is_late() {
        let _serial = full();
        let mut t = Title::new();
        for n in 0..500u32 {
            // Now and then full for a moment, as on a processor that keeps up.
            let loads = if n % 10 == 0 { 512 } else { 300 + n % 7 * 20 };
            // (Asked for again a second later at the soonest: other loads.)
            let lists: &[&[u16]] = &[&[1; 40], &[40]];
            let (left, seen) = t.hand_over(0, loads, if n % 10 == 0 && n % 100 != 0 { &[&[]] } else { lists });
            assert_eq!(seen, loads);
            assert!(left == [40, 1] || left == [0]);
        }
        assert!(t.lifts.take().is_empty());
        assert_eq!((t.s.times, t.s.minute.looks), (0, 0));
    }

    #[test]
    fn a_full_loader_begins_it_and_the_scripts_go_past() {
        let _serial = full();
        let mut t = Title::new();
        let lists: &[&[u16]] = &[&[1; 200], &[40, 16, 44]];
        let mut frames = 0;
        while !t.s.behind.on {
            let (left, seen) = t.hand_over(0, 512, lists);
            frames += 1;
            if !t.s.behind.on {
                assert_eq!((left, seen), (vec![200, 3], 512));
            }
        }
        // (250 ms from the first.)
        assert_eq!(frames, 14);
        let (left, seen) = t.hand_over(0, 512, lists);
        assert_eq!((left, seen), (vec![0, 3], 512 - 3));
        // So many past a full loader and no more.
        assert_eq!(t.hand_over(0, 640, lists).1, 640);
        // Under the window's least there is room for others, and the scripts do not count in it.
        let (left, seen) = t.hand_over(0, 90, lists);
        assert_eq!(seen, 90);
        assert!(left[1] == 3 && left[0] >= 6, "{left:?}");
        // With room for all the lists stay as they are; then it ends after half a second.
        let mut frames = 0;
        while t.s.behind.on {
            assert_eq!(t.hand_over(0, 20, &[&[1; 30], &[40]]).0, [30, 1]);
            frames += 1;
        }
        assert!((25..=27).contains(&frames), "{frames}");
        assert_eq!(t.lifts.take(), [true, false]);
        assert_eq!(t.s.times, 1);
    }

    #[test]
    fn a_pause_a_loading_screen_and_the_wide_modes_end_it() {
        let _serial = full();
        let mut t = Title::new();
        let lists: &[&[u16]] = &[&[1; 200]];
        for _ in 0..20 {
            t.hand_over(0, 512, lists);
        }
        assert!(t.s.behind.on);
        assert_eq!(t.hand_over(1, 700, lists), (vec![200], 700));
        assert!(!t.s.behind.on);
        t.barred = true;
        for _ in 0..50 {
            assert_eq!(t.hand_over(0, 512, lists), (vec![200], 512));
        }
        assert_eq!(t.lifts.take(), [true, false]);
    }

    /// Turned off while loads are late: the two threads are put back at once, once, and turned on again it
    /// begins from nothing.
    #[test]
    fn turned_off_in_play_it_puts_all_back() {
        let _serial = full();
        let mut t = Title::new();
        let lists: &[&[u16]] = &[&[1; 200]];
        for _ in 0..20 {
            t.hand_over(0, 512, lists);
        }
        assert!(t.s.behind.on);
        for _ in 0..2 {
            let lifts = &t.lifts;
            t.s.end(|up| {
                let mut l = lifts.take();
                l.push(up);
                lifts.set(l);
            });
            assert!(!t.s.behind.on && t.s.last.is_none() && t.s.minute.since.is_none());
        }
        assert_eq!((t.lifts.take(), t.s.times), (vec![true, false], 1));
        // A minute later, with nothing held back meanwhile.
        t.now += Duration::from_secs(60);
        assert_eq!(t.hand_over(0, 300, lists), (vec![200], 300));
        assert!(t.lifts.take().is_empty());
    }

    /// Refused loads keep their places: they take none of the window's, and with many of them nothing is
    /// managed.
    #[test]
    fn loads_the_pool_refuses_do_not_shut_the_window() {
        let _serial = full();
        let mut t = Title::new();
        let lists: &[&[u16]] = &[&[1; 200]];
        for id in 0..20 {
            assert!(!try_load(0xF000_1000 + id, 1, 1 << 20));
        }
        t.now = Instant::now();
        for _ in 0..20 {
            t.hand_over(0, 512, lists);
        }
        assert!(t.s.behind.on);
        t.s.window.sum = 0;
        t.s.window.done.clear();
        t.s.window.held = 0;
        // 96 places, 100 loads, 20 of them stuck.
        assert_eq!(t.hand_over(0, 100, lists).0, [16]);
        assert_eq!(t.hand_over(0, 79, lists).0, [200], "a quarter of them: the pool is late");
        assert_eq!(t.lifts.take(), [true, false]);
    }
}
