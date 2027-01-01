//! More workers that read, no more that unpack (`LARP_DSTORAGE_READERS`).
//!
//! A worker that reads a file mostly sleeps; one that unpacks holds a processor. On small
//! processors there are four workers, as more of them that unpack at once took turns with the
//! title's threads. But then four reads at once are all a drive is asked for, and on one that takes
//! 2 ms and more for a read (most SATA drives) the title's reads fell behind in many a minute.
//!
//! With the switch, on [`FROM`] to [`UP_TO`] processors, there are [`WORKERS`] workers, and:
//! - **what is read waits for one of a few places to be unpacked** ([`Places`]): four, two on
//!   [`FEW`] processors or fewer; four while a loading screen is up, where no frame waits. The
//!   oldest read has the next one, as the title takes its batches in that order. What does not come
//!   from the streamer never waits: the sound's thread spins until its read is in. A place is
//!   waited for with the read's own bytes in hand and nothing else, so that who has one never waits
//!   for who has none;
//! - **past the fourth, a read of a file is begun only** while all of their buffers stay under
//!   [`BUFFERS`] (the staging buffer's size holds what is packed alone), and never once a file lies
//!   on a drive that seeks ([`More`]). So it is never less than without the switch.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

/// For fewer processors than this four workers are a lot already; for more than [`UP_TO`] there are
/// twelve.
const FROM: usize = 6;
const UP_TO: usize = 12;
const WORKERS: usize = 8;
/// So many processors or fewer unpack on [`PLACES_FEW`].
const FEW: usize = 8;
const PLACES_FEW: usize = 2;
const PLACES: usize = 4;
/// The workers without the switch: what so many begin is not looked at.
const AS_BEFORE: usize = 4;
/// The buffers of all file reads at once, where more than [`AS_BEFORE`] run.
const BUFFERS: u64 = 64 << 20;

/// What the switch comes to on this PC.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Split {
    pub(super) workers: usize,
    pub(super) places: usize,
}

/// [`Split`] for `logical` processors, where it is `asked` for.
pub(super) fn split_for(asked: bool, logical: usize) -> Option<Split> {
    (asked && (FROM..=UP_TO).contains(&logical))
        .then_some(Split { workers: WORKERS, places: if logical <= FEW { PLACES_FEW } else { PLACES } })
}

/// `LARP_DSTORAGE_READERS`: off where it is not set.
pub(super) fn split() -> Option<Split> {
    split_for(larp_core::switch::on_or("LARP_DSTORAGE_READERS", false), larp_gpu::threadpol::usable_processors())
}

/// A game file lies on a drive that seeks, or on one the host can't tell.
static SEEKS: AtomicBool = AtomicBool::new(false);

pub(super) fn opened(seeks: Option<bool>) {
    if seeks != Some(false) {
        SEEKS.store(true, Relaxed);
    }
}

/// File reads that run, and whether one more is begun.
pub(super) struct More {
    /// Off: always.
    on: bool,
    running: usize,
    buffers: u64,
    seeks: fn() -> bool,
}

impl More {
    pub(super) fn new(on: bool) -> More {
        More { on, running: 0, buffers: 0, seeks: || SEEKS.load(Relaxed) }
    }

    #[cfg(test)]
    pub(super) fn seeking(seeks: fn() -> bool) -> More {
        More { seeks, ..More::new(true) }
    }

    /// Whether a read with a buffer of `bytes` may begin (0: no file's).
    pub(super) fn may(&self, bytes: u64) -> bool {
        !self.on || bytes == 0 || self.running < AS_BEFORE || (self.buffers + bytes <= BUFFERS && !(self.seeks)())
    }

    pub(super) fn begun(&mut self, bytes: u64) {
        self.running += usize::from(bytes != 0);
        self.buffers += bytes;
    }

    pub(super) fn over(&mut self, bytes: u64) {
        self.running -= usize::from(bytes != 0);
        self.buffers -= bytes;
    }
}

/// The places to unpack at.
pub(super) struct Places {
    most: usize,
    /// Whether the title shows a loading screen: [`PLACES`] then.
    loading: fn() -> bool,
    state: Mutex<State>,
    freed: Condvar,
}

#[derive(Default)]
struct State {
    taken: usize,
    /// Reads that wait, by their number: the oldest first.
    waiting: BTreeSet<u64>,
}

/// One of them, given back as it is dropped.
pub(super) struct Place<'a>(&'a Places);

impl Places {
    pub(super) fn new(most: usize, loading: fn() -> bool) -> Places {
        Places { most, loading, state: Mutex::default(), freed: Condvar::new() }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A place for read number `seq`, once it is the oldest that waits and one is free.
    pub(super) fn take(&self, seq: u64) -> Place<'_> {
        let mut state = self.lock();
        state.waiting.insert(seq);
        while state.waiting.first() != Some(&seq) || state.taken >= self.now() {
            state = self.freed.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
        state.waiting.remove(&seq);
        state.taken += 1;
        if !state.waiting.is_empty() && state.taken < self.now() {
            // (The next in line looked while this one was before it.)
            self.freed.notify_all();
        }
        Place(self)
    }

    fn now(&self) -> usize {
        if (self.loading)() { self.most.max(PLACES) } else { self.most }
    }

    #[cfg(test)]
    pub(super) fn waiting(&self) -> usize {
        self.lock().waiting.len()
    }
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.taken -= 1;
        if !state.waiting.is_empty() {
            self.0.freed.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::time::{Duration, Instant};

    #[test]
    fn the_split_is_for_small_processors_and_only_when_asked() {
        let of = |n| split_for(true, n).map(|s| (s.workers, s.places));
        assert_eq!([4, 6, 8, 9, 12, 13, 32].map(of), [None, Some((8, 2)), Some((8, 2)), Some((8, 4)), Some((8, 4)), None, None]);
        assert_eq!(split_for(false, 8), None);
    }

    #[test]
    fn past_the_fourth_a_read_needs_room_and_a_drive_that_does_not_seek() {
        let mut more = More::seeking(|| false);
        // Four of any size, as without the switch.
        for _ in 0..4 {
            assert!(more.may(u64::from(u32::MAX)));
            more.begun(16 << 20);
        }
        assert!(!more.may(1), "64 MB are held");
        assert!(more.may(0), "one from memory");
        more.over(16 << 20);
        more.begun(4096);
        assert!(more.may(16 << 20 >> 1) && !more.may(16 << 20));
        let mut more = More::seeking(|| true);
        for _ in 0..4 {
            assert!(more.may(1));
            more.begun(1);
        }
        assert!(!more.may(1) && more.may(0));
        let mut off = More::new(false);
        for _ in 0..64 {
            assert!(off.may(1 << 30));
            off.begun(1 << 30);
        }
    }

    #[test]
    fn no_more_than_the_places_unpack_and_the_oldest_goes_first() {
        let places = Places::new(2, || false);
        let (now, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let order = Mutex::new(Vec::new());
        let held = [places.take(100), places.take(101)];
        std::thread::scope(|s| {
            for seq in [7, 3, 9, 1, 5, 8] {
                let (places, now, most, order) = (&places, &now, &most, &order);
                s.spawn(move || {
                    let place = places.take(seq);
                    order.lock().unwrap().push(seq);
                    most.fetch_max(now.fetch_add(1, Relaxed) + 1, Relaxed);
                    std::thread::sleep(Duration::from_millis(5));
                    now.fetch_sub(1, Relaxed);
                    drop(place);
                });
            }
            while places.waiting() < 6 {
                std::thread::yield_now();
            }
            let [first, second] = held;
            drop(first);
            // One place until all have been: strictly in order.
            while places.waiting() > 0 {
                std::thread::yield_now();
            }
            drop(second);
        });
        assert_eq!(*order.lock().unwrap(), [1, 3, 5, 7, 8, 9]);
        assert_eq!(most.into_inner(), 1);
        assert_eq!(places.lock().taken, 0);
    }

    #[test]
    fn a_panic_gives_the_place_back_and_a_loading_screen_has_four() {
        let places = Places::new(1, || false);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _place = places.take(1);
            panic!("a decoder");
        }));
        drop(places.take(2));
        let places = Places::new(2, || true);
        let began = Instant::now();
        let all: Vec<_> = (0..4).map(|n| places.take(n)).collect();
        assert_eq!(places.lock().taken, 4);
        assert!(began.elapsed() < Duration::from_secs(5));
        drop(all);
    }
}
