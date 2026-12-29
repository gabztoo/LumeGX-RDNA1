//! The host lists of submissions the card has finished, until they are given back for use again
//! (`crate::list::recycle`): what they hold, descriptor slots, pages of table lists and scratch
//! memory, is free only then.
//!
//! `larp-land` gives them back (`crate::host`'s `lander`). Nothing bounded how many waited for it:
//! the limit of lists in the air leaves out those that landed. On a very busy PC it fell behind, and
//! with no list coming back every recording made new ones: some 7,400 lists were alive where 900
//! are usual, the descriptor slots ran out, and draws and dispatches were left out one after another.
//!
//! So past [`MOST`] lists the title's thread that submitted gives some back itself ([`helps`],
//! `LARP_LAND_HELP`), at the end of its call, where it holds no lock of the queues or of the host.
//! Only a flight the card has finished is ever in the pile (the relay puts it there), so no fence is
//! looked at here and nothing waits, for the card or for `larp-land`. A flight stays whole, its
//! lists with the order they ran in, and flights leave in the order they came; what tells the title
//! that its work is done was told before a flight comes here.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// Lists waiting, those being given back included, up to which `larp-land` is left to it: some two
/// frames' lists. At the looks of some 125 runs there were under 100.
const MOST: usize = 512;
/// Past this many the submitter goes on past [`TIME`]. (With some 800 waiting no slot had been
/// refused in a run.)
const FULL: usize = 1024;
/// What one call gives back at most: these lists and flights (there are flights without a list), or
/// twice what was sent since the last call if that is more, so that more leaves the pile than joins
/// it. A frame has some 230 lists in nine submissions, so a pile is worked off in a few frames, and
/// a list takes some 5 us to give back in usual play: about 0.3 ms a call.
const LISTS: usize = 64;
const FLIGHTS: usize = 8;
/// And how long it goes on, where giving back is slow, until the pile is [`FULL`].
const TIME: Duration = Duration::from_millis(2);

/// Whether lists are given back by the submitting thread too (`LARP_LAND_HELP`, on; `0`: by
/// `larp-land` alone, however many wait).
pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::env_bool(&ON, "LARP_LAND_HELP", "the submitting thread gives finished lists back too where many wait")
}

/// Lists and flights.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Share {
    pub(crate) lists: usize,
    pub(crate) flights: usize,
}

/// Whether a call that gave back `done` in `spent` gives back one flight more, `waiting` lists being
/// left and `sent` having been sent since the last call.
pub(crate) fn helps(waiting: usize, sent: Share, done: Share, spent: Duration) -> bool {
    many(waiting)
        && done.lists < LISTS.max(2 * sent.lists)
        && done.flights < FLIGHTS.max(2 * sent.flights)
        && (waiting > FULL || spent < TIME)
}

fn many(waiting: usize) -> bool {
    waiting > MOST
}

/// The host's pile's [`Pile::lists`], to be read without its lock.
static WAITING: AtomicUsize = AtomicUsize::new(0);
/// What was sent since the last [`asked`].
static SENT: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// `lists` lists were sent to the card as one flight.
pub(crate) fn sent(lists: usize) {
    SENT[0].fetch_add(lists, Relaxed);
    SENT[1].fetch_add(1, Relaxed);
}

/// The host's pile changed, under its lock.
pub(crate) fn told<T>(pile: &Pile<T>) {
    WAITING.store(pile.lists, Relaxed);
}

/// At the end of a submission call: what was sent since the last one, if there is something to help
/// with. All that is done of it in usual play.
pub(crate) fn asked() -> Option<Share> {
    let [lists, flights] = SENT.each_ref().map(|n| n.swap(0, Relaxed));
    (many(WAITING.load(Relaxed)) && on()).then_some(Share { lists, flights })
}

/// A flight that landed: when, its lists with their order, and how many they are.
pub(crate) struct Lot<T> {
    pub(crate) at: Instant,
    pub(crate) what: T,
    lists: usize,
}

impl<T> Lot<T> {
    pub(crate) fn lists(&self) -> usize {
        self.lists
    }
}

/// The flights that wait, oldest first, and what was taken out and is not given back yet.
pub(crate) struct Pile<T> {
    waiting: VecDeque<Lot<T>>,
    /// Lists waiting or in a hand, each once.
    lists: usize,
    /// Flights in a hand: `larp-land`'s, a submitter's.
    hands: usize,
}

impl<T> Pile<T> {
    pub(crate) const fn new() -> Self {
        Pile { waiting: VecDeque::new(), lists: 0, hands: 0 }
    }

    pub(crate) fn add(&mut self, at: Instant, what: T, lists: usize) {
        self.lists += lists;
        self.waiting.push_back(Lot { at, what, lists });
    }

    /// The oldest flight, for the caller to give back and then to say so ([`Pile::gave`]).
    pub(crate) fn take(&mut self) -> Option<Lot<T>> {
        let lot = self.waiting.pop_front()?;
        self.hands += 1;
        Some(lot)
    }

    /// A flight of `lists` lists was given back. Whether that was the last of all.
    pub(crate) fn gave(&mut self, lists: usize) -> bool {
        self.hands -= 1;
        self.lists -= lists;
        self.none()
    }

    /// Nothing waits and nothing is in a hand.
    pub(crate) fn none(&self) -> bool {
        self.hands == 0 && self.waiting.is_empty()
    }

    /// Lists not given back yet.
    pub(crate) fn lists(&self) -> usize {
        self.lists
    }

    /// Since when the oldest flight that nobody has in hand waits.
    pub(crate) fn since(&self) -> Option<Instant> {
        self.waiting.front().map(|lot| lot.at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flight's lists by number, and the order they ran in.
    type Flight = (Vec<u32>, Vec<usize>);

    /// What `crate::host`'s `help_land` does, with the time each flight takes given.
    fn help(pile: &mut Pile<Flight>, sent: Share, each: Duration, given: &mut Vec<Flight>) {
        let mut done = Share::default();
        let mut spent = Duration::ZERO;
        while helps(pile.lists(), sent, done, spent) {
            let Some(lot) = pile.take() else { break };
            done = Share { lists: done.lists + lot.lists(), flights: done.flights + 1 };
            spent += each;
            let n = lot.lists();
            given.push(lot.what);
            pile.gave(n);
        }
    }

    #[test]
    fn with_the_land_thread_stalled_the_pile_stays_bounded_and_in_order() {
        // Quick and very slow giving back; flights of one list, of a usual size, and of many; one or
        // twenty flights to a call (a queue that ran what it held).
        for each in [Duration::from_micros(150), Duration::from_millis(50)] {
            for size in [1usize, 26, 32, 200] {
                for flights in [1usize, 20] {
                    let mut pile = Pile::new();
                    let mut given = Vec::new();
                    let mut next = 0;
                    let mut most = 0;
                    let mut held = None;
                    for call in 0..1_500 {
                        for _ in 0..flights {
                            let lists: Vec<u32> = (next..next + size as u32).collect();
                            next += size as u32;
                            pile.add(Instant::now(), (lists, (0..size).rev().collect()), size);
                        }
                        // `larp-land` takes the first and does not come back with it.
                        if call == 0 {
                            held = pile.take();
                        }
                        help(&mut pile, Share { lists: size * flights, flights }, each, &mut given);
                        most = most.max(pile.lists());
                    }
                    assert!(most <= FULL + size * flights, "{flights} flights of {size} lists, {each:?} each: {most}");
                    assert!(!pile.none());
                    let held = held.unwrap();
                    assert_eq!(held.what.0[0], 0);
                    pile.gave(held.lists());
                    while let Some(lot) = pile.take() {
                        let n = lot.lists();
                        given.push(lot.what);
                        pile.gave(n);
                    }
                    assert!(pile.none() && pile.lists() == 0);
                    // Every list once, in the order they landed, each flight with its own order.
                    assert!(given.iter().flat_map(|f| &f.0).copied().eq(size as u32..next));
                    assert!(given.iter().all(|f| f.1.iter().copied().eq((0..size).rev())));
                }
            }
        }
    }

    #[test]
    fn in_usual_play_a_call_gives_nothing_back() {
        let sent = Share { lists: 26, flights: 1 };
        let none = Share::default();
        for waiting in [0, 98, 256, MOST] {
            assert!(!helps(waiting, sent, none, Duration::ZERO));
        }
        assert!(helps(MOST + 1, sent, none, Duration::ZERO));
        // Its share is done, by lists, by flights (some have no list), or by time until the pile is full.
        let done = |lists, flights| Share { lists, flights };
        assert!(!helps(5_000, sent, done(LISTS, 2), Duration::ZERO));
        assert!(helps(5_000, Share { lists: 100, flights: 1 }, done(LISTS, 2), Duration::ZERO));
        assert!(!helps(5_000, sent, done(0, FLIGHTS), Duration::ZERO));
        assert!(helps(5_000, Share { lists: 26, flights: 10 }, done(0, FLIGHTS), Duration::ZERO));
        assert!(!helps(FULL, sent, done(32, 1), TIME));
        assert!(helps(FULL + 1, sent, done(32, 1), TIME));
    }

    #[test]
    fn what_is_in_a_hand_counts_and_the_last_hand_says_so() {
        let mut pile = Pile::new();
        assert!(pile.none() && pile.since().is_none());
        let start = Instant::now();
        pile.add(start, 'a', 30);
        pile.add(start + TIME, 'b', 0);
        pile.add(start + 2 * TIME, 'c', 5);
        let (a, b) = (pile.take().unwrap(), pile.take().unwrap());
        assert_eq!((a.what, b.what, pile.lists(), pile.since()), ('a', 'b', 35, Some(start + 2 * TIME)));
        assert!(!pile.gave(b.lists()));
        let c = pile.take().unwrap();
        assert!(pile.take().is_none() && !pile.none());
        assert!(!pile.gave(a.lists()), "another has a flight still");
        assert_eq!(pile.lists(), 5);
        assert!(pile.gave(c.lists()));
    }

    /// Several give back while flights still land: each once, none lost.
    #[test]
    fn several_hands_give_each_flight_back_once() {
        let pile = std::sync::Mutex::new(Pile::new());
        let given = std::sync::Mutex::new(Vec::new());
        let last = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for n in 0..4u32 {
                let (pile, given, last) = (&pile, &given, &last);
                s.spawn(move || {
                    for i in 0..500u32 {
                        pile.lock().unwrap().add(Instant::now(), n * 1_000 + i, (i % 3) as usize);
                        let lot = pile.lock().unwrap().take();
                        let Some(lot) = lot else { continue };
                        given.lock().unwrap().push(lot.what);
                        if pile.lock().unwrap().gave(lot.lists()) {
                            last.fetch_add(1, Relaxed);
                        }
                    }
                });
            }
        });
        let pile = pile.into_inner().unwrap();
        assert!(pile.none() && pile.lists() == 0 && last.into_inner() > 0);
        let mut given = given.into_inner().unwrap();
        given.sort_unstable();
        assert!(given.iter().copied().eq((0..4).flat_map(|n| (0..500).map(move |i| n * 1_000 + i))));
    }
}
