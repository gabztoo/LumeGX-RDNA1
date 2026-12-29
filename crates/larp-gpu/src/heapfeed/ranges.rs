//! The fed heap written straight into card memory the CPU maps: a lock for
//! each [`BYTES`] of it, in place of one for the whole heap.
//!
//! What a lock is for: two announcements of the same bytes must reach the
//! card in the order in which the bytes were read, or the older ones stay
//! there. Only announcements that overlap need that, so each byte of the
//! heap belongs to one lock ([`Direct::range_of`]), held from the read of
//! title memory to the fence behind the store. Nothing else here needs one:
//! where the heap lies and where it is mapped never change once it is made.
//! (Fed by copies the heap has no such locks: the order is then that of the
//! queue, and the queue and its upload memory are under the feed's lock.)
//!
//! An announcement over several ranges goes through them from the lowest
//! up and lets each go before it takes the next: a thread never waits for
//! one while it holds another. Its parts may so land between those of
//! another announcement; each byte is still the last read, and all of them
//! are there when the call returns.
//!
//! The order of the locks a thread may hold together, first to last:
//! 1. the lock of the title's shared tables (`apps/larp` `hooks`,
//!    `GLOBAL_TABLE_LOCK`), held over title code that announces;
//! 2. [`Direct::told`], by [`Direct::cards_own`] alone;
//! 3. one range's lock.
//!
//! Under a range's lock no title code runs and no other lock of the feed is
//! taken. The feed's own lock (`FEED`) is let go before any of these: the
//! first fill copies under it alone, before there is a [`Direct`], and makes
//! that under it while no other thread can see it.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, TryLockError};

use super::{EVENTS, Event, HELD_US, REFUSED, count, outside, take, written_through};

/// The bytes of a range, as a shift: 128 KiB, a constant page of the title.
/// Smaller ones make a large write-back slower (a lock, a fence and a copy
/// begun for each) and do not shorten the waits.
const SHIFT: u32 = 17;
pub(super) const BYTES: usize = 1 << SHIFT;

/// The shift with one range over any heap, to compare with.
#[cfg(test)]
const WHOLE: u32 = 63;

/// `LARP_FEED_RANGES` (on; `0`: the feed's one lock for the whole heap, held for
/// the whole of an announcement).
pub(super) fn on() -> bool {
    larp_core::switch::on_or("LARP_FEED_RANGES", true)
}

/// A range's lock, on a cache line of its own, over the card's own parts of
/// the range (sorted and apart).
#[repr(align(64))]
struct Range(Mutex<Vec<(usize, usize)>>);

/// The heap in card memory the CPU maps.
pub(super) struct Direct {
    /// Title memory `[start, end)`.
    start: usize,
    end: usize,
    /// Where its first byte is mapped in the card buffer.
    into: usize,
    shift: u32,
    ranges: Box<[Range]>,
    /// The card's own ranges as last told.
    told: Mutex<Vec<(usize, usize)>>,
}

/// Since the last line: waits for a range's lock, their nanoseconds, the
/// longest.
static WAITS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Takes [`WAITS`].
pub(super) fn waits() -> [u64; 3] {
    WAITS.each_ref().map(|w| w.swap(0, Ordering::Relaxed))
}

impl Direct {
    /// Title memory `[start, end)` mapped at `into` for writing, for the
    /// run; `own`: the card's own ranges (sorted and apart).
    ///
    /// # Safety
    /// `into` is mapped writable memory of `end - start` bytes for as long
    /// as this lives, and what lies there is written only through it.
    pub(super) unsafe fn new(start: usize, end: usize, into: usize, own: &[(usize, usize)]) -> Direct {
        // SAFETY: by the contract.
        unsafe { Direct::with(start, end, into, SHIFT, own) }
    }

    /// [`Direct::new`], with ranges of `1 << shift` bytes.
    ///
    /// # Safety
    /// As there.
    unsafe fn with(start: usize, end: usize, into: usize, shift: u32, own: &[(usize, usize)]) -> Direct {
        let count = (end - start - 1 >> shift) + 1;
        let ranges = (0..count).map(|_| Range(Mutex::new(Vec::new()))).collect();
        let direct = Direct { start, end, into, shift, ranges, told: Mutex::new(Vec::new()) };
        direct.cards_own(own);
        direct
    }

    /// The range that `at` of title memory lies in.
    fn range_of(&self, at: usize) -> usize {
        at - self.start >> self.shift
    }

    /// Title memory of range `i`, cut to the heap.
    fn span(&self, i: usize) -> (usize, usize) {
        (self.start + (i << self.shift), (self.start + (i + 1 << self.shift)).min(self.end))
    }

    fn lock(&self, i: usize, event: Event, len: usize) -> MutexGuard<'_, Vec<(usize, usize)>> {
        match self.ranges[i].0.try_lock() {
            Ok(own) => own,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) => {
                let (began, since) = (std::time::Instant::now(), crate::timeline::since());
                let own = self.ranges[i].0.lock().unwrap_or_else(|e| e.into_inner());
                let ns = began.elapsed().as_nanos() as u64;
                WAITS[0].fetch_add(1, Ordering::Relaxed);
                WAITS[1].fetch_add(ns, Ordering::Relaxed);
                WAITS[2].fetch_max(ns, Ordering::Relaxed);
                crate::timeline::long(since, crate::timeline::FEED_WAITED + event as u32, len as u64);
                own
            }
        }
    }

    /// Title memory `[from, to)`, cut to the heap, is in the card buffer
    /// when this returns, with the bytes it has now or later ones, but for
    /// the card's own ranges.
    pub(super) fn written(&self, from: usize, to: usize, event: Event) {
        let (mut at, to) = (from.max(self.start), to.min(self.end));
        let (mut kept, mut passed) = (0, 0);
        while at < to {
            let i = self.range_of(at);
            let end = to.min(self.span(i).1);
            let own = self.lock(i, event, to - at);
            let (held, since) = (std::time::Instant::now(), crate::timeline::since());
            if own.is_empty() {
                self.copy(at, end);
                kept += end - at;
            } else {
                for (a, b) in outside(at, end, &own) {
                    self.copy(a, b);
                    kept += b - a;
                }
            }
            passed += end - at;
            // Before the lock goes: the next to store here comes behind.
            written_through();
            drop(own);
            count(HELD_US, held.elapsed().as_micros() as u64);
            crate::timeline::long(since, crate::timeline::FEED_HELD + event as u32, (end - at) as u64);
            at = end;
        }
        if kept > 0 {
            count(2 * event as usize, 1);
            count(2 * event as usize + 1, kept as u64);
        }
        if kept < passed {
            count(REFUSED, 1);
            count(REFUSED + 1, (passed - kept) as u64);
        }
    }

    /// `[from, to)`, inside one range whose lock is held.
    fn copy(&self, from: usize, to: usize) {
        take(from, (self.into + (from - self.start)) as *mut u8, to - from);
    }

    /// The card's own ranges are `own` now (sorted and apart): when this
    /// returns, no announcement writes there any more, one under way
    /// neither.
    pub(super) fn cards_own(&self, own: &[(usize, usize)]) {
        let mut told = self.told.lock().unwrap_or_else(|e| e.into_inner());
        if *told == own {
            return;
        }
        for (i, range) in self.ranges.iter().enumerate() {
            let (from, to) = self.span(i);
            let parts = own.iter().filter(|&&(a, b)| a < to && b > from).map(|&(a, b)| (a.max(from), b.min(to))).collect();
            *range.0.lock().unwrap_or_else(|e| e.into_inner()) = parts;
        }
        *told = own.to_vec();
    }
}

const _: () = assert!(REFUSED == 2 * EVENTS);

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    /// Title memory and the card's, with the heap a little inside both, off
    /// the ranges' grid at both ends.
    struct Both {
        title: Vec<u8>,
        card: Vec<u8>,
    }

    const LEN: usize = 5 * BYTES + 4321;
    const EDGE: usize = 64;

    impl Both {
        fn new() -> Both {
            Both { title: (0..LEN + 2 * EDGE).map(|i| (i * 31 >> 3) as u8).collect(), card: vec![0xEE; LEN + 2 * EDGE] }
        }
        fn direct(&mut self, ranges: bool, own: &[(usize, usize)]) -> Direct {
            let start = self.title.as_ptr() as usize + EDGE;
            let own: Vec<_> = own.iter().map(|&(a, b)| (start + a, start + b)).collect();
            // SAFETY: the card's bytes, kept by the caller for the test.
            unsafe { Direct::with(start, start + LEN, self.card.as_mut_ptr() as usize + EDGE, if ranges { SHIFT } else { WHOLE }, &own) }
        }
    }

    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }
    }

    fn put(at: usize, v: u8) {
        // SAFETY: a byte of the test's title memory, written by one thread.
        unsafe { (at as *mut u8).write_volatile(v) }
    }

    #[test]
    fn ranges_send_the_bytes_the_one_lock_sends() {
        let own = [(100, 4000), (BYTES - 50, BYTES + 70), (3 * BYTES, 4 * BYTES)];
        let (mut one, mut many) = (Both::new(), Both::new());
        let (a, b) = (one.direct(false, &own), many.direct(true, &own));
        assert_eq!((a.ranges.len(), b.ranges.len()), (1, 6));
        let mut r = Rng(7);
        for round in 0..400 {
            // Small ones, ones over a range's end, large ones, and ones past the heap's ends.
            let from = match round % 4 {
                0 => r.below(LEN + 2 * EDGE),
                1 => EDGE + BYTES * (1 + r.below(5)) - 1 - r.below(90),
                2 => r.below(2 * BYTES),
                _ => LEN - r.below(200),
            };
            let len = if round % 4 == 2 { r.below(LEN) } else { 1 + r.below(200) }.min(LEN + 2 * EDGE - from);
            for (d, both) in [(&a, &one), (&b, &many)] {
                let at = both.title.as_ptr() as usize + from;
                put(at, round as u8);
                d.written(at, at + len, Event::WriteBack);
            }
            if round % 40 == 0 {
                assert!(one.card == many.card, "round {round}");
            }
        }
        assert!(one.card == many.card);
        // Nothing beside the heap, nor in the card's own ranges.
        assert!(many.card[..EDGE].iter().chain(&many.card[EDGE + LEN..]).all(|&x| x == 0xEE));
        assert!(own.iter().all(|&(a, b)| many.card[EDGE + a..EDGE + b].iter().all(|&x| x == 0xEE)));
        assert!(many.card[EDGE + BYTES + 70..EDGE + 2 * BYTES] == many.title[EDGE + BYTES + 70..EDGE + 2 * BYTES]);
    }

    /// Eight threads, each with bytes of its own spread over the heap, write
    /// them and announce a range that holds them and other threads' bytes
    /// too, most over a range's end. Every write is announced after it, so
    /// the card must hold each thread's byte from its announcement's return
    /// on (older bytes landing last are counted), and title memory at the
    /// end.
    fn race(ranges: bool) -> (Both, usize) {
        const THREADS: usize = 8;
        let mut both = Both::new();
        let direct = both.direct(ranges, &[]);
        let start = direct.start;
        direct.written(start, start + LEN, Event::WriteBack);
        let old = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for t in 0..THREADS {
                let (direct, old) = (&direct, &old);
                s.spawn(move || {
                    let mut r = Rng(t as u64 * 977 + 13);
                    // SAFETY: a byte of the card's that holds only this thread's.
                    let card = |at: usize| unsafe { ((direct.into + at) as *const u8).read_volatile() };
                    let mut last = None;
                    for n in 0..20_000usize {
                        // About a range's end, in the same few places for all.
                        let middle = BYTES * (1 + r.below(5));
                        let at = (middle - 32 + r.below(64)) / THREADS * THREADS + t;
                        let v = (n * 7 + t) as u8;
                        old.fetch_add(usize::from(last.is_some_and(|(at, v)| card(at) != v)), Ordering::Relaxed);
                        last = Some((at, v));
                        put(start + at, v);
                        let (before, after) = if n % 64 == 0 { (r.below(BYTES), r.below(BYTES)) } else { (r.below(600), r.below(600)) };
                        direct.written(start + at.saturating_sub(before), start + at + 1 + after, Event::WriteBack);
                        old.fetch_add(usize::from(card(at) != v), Ordering::Relaxed);
                    }
                });
            }
        });
        drop(direct);
        (both, old.into_inner())
    }

    #[test]
    fn crossing_writes_of_many_threads_leave_what_the_one_lock_leaves() {
        let ((one, a), (many, b)) = (race(false), race(true));
        assert_eq!((a, b), (0, 0), "older bytes landed behind newer ones");
        assert!(one.title == many.title, "the threads write the same bytes");
        assert!(one.card[EDGE..EDGE + LEN] == one.title[EDGE..EDGE + LEN], "one lock");
        assert!(many.card[EDGE..EDGE + LEN] == many.title[EDGE..EDGE + LEN], "ranges");
        assert!(one.card == many.card);
    }

    #[test]
    fn a_crossing_write_holds_one_range_at_a_time_from_the_lowest_up() {
        let mut both = Both::new();
        let direct = both.direct(true, &[]);
        let (start, done) = (direct.start, AtomicBool::new(false));
        let card = |at: usize| unsafe { ((direct.into + at) as *const u8).read_volatile() };
        std::thread::scope(|s| {
            let held = direct.ranges[2].0.lock().unwrap();
            s.spawn(|| {
                direct.written(start + BYTES - 9, start + 4 * BYTES, Event::WriteBack);
                done.store(true, Ordering::Release);
            });
            // Ranges 0 and 1 are through when their last bytes are there and their locks free.
            let title = |at: usize| unsafe { ((start + at) as *const u8).read_volatile() };
            while card(BYTES - 1) != title(BYTES - 1) || card(2 * BYTES - 1) != title(2 * BYTES - 1) {
                std::thread::yield_now();
            }
            drop(direct.ranges[0].0.lock().unwrap());
            drop(direct.ranges[1].0.lock().unwrap());
            assert!(!done.load(Ordering::Acquire));
            assert_eq!(card(2 * BYTES), 0xEE);
            assert_eq!(card(3 * BYTES), 0xEE);
            // Another thread's record elsewhere does not wait meanwhile.
            direct.written(start + 4 * BYTES + 8, start + 4 * BYTES + 100, Event::Layer);
            assert_eq!(card(4 * BYTES + 8), title(4 * BYTES + 8));
            drop(held);
        });
        assert!(done.load(Ordering::Acquire));
        assert!(both.card[EDGE + BYTES - 9..EDGE + 4 * BYTES] == both.title[EDGE + BYTES - 9..EDGE + 4 * BYTES]);
    }

    #[test]
    fn nothing_goes_where_the_card_has_its_own_once_that_is_told() {
        let mut both = Both::new();
        let direct = both.direct(true, &[]);
        let start = direct.start;
        let own = (BYTES / 2, 3 * BYTES + 100);
        let (stop, turns) = (AtomicBool::new(false), AtomicUsize::new(0));
        let card = |a: usize, b: usize| unsafe { std::slice::from_raw_parts((direct.into + a) as *const u8, b - a) }.to_vec();
        std::thread::scope(|s| {
            for t in 0..3 {
                let (direct, stop, turns) = (&direct, &stop, &turns);
                s.spawn(move || {
                    let mut n = 0u8;
                    while !stop.load(Ordering::Acquire) {
                        n = n.wrapping_add(1);
                        for at in (t..LEN).step_by(997) {
                            put(start + at, n);
                        }
                        direct.written(start, start + LEN, Event::WriteBack);
                        turns.fetch_add(1, Ordering::AcqRel);
                    }
                });
            }
            let wait = |n: usize| {
                let to = turns.load(Ordering::Acquire) + n;
                while turns.load(Ordering::Acquire) < to {
                    std::thread::yield_now();
                }
            };
            for _ in 0..20 {
                wait(1);
                direct.cards_own(&[(start + own.0, start + own.1)]);
                let was = card(own.0, own.1);
                wait(6);
                let same = card(own.0, own.1) == was;
                direct.cards_own(&[]);
                if !same {
                    stop.store(true, Ordering::Release);
                }
                assert!(same);
            }
            stop.store(true, Ordering::Release);
        });
        // Given back, it is written again.
        direct.written(start, start + LEN, Event::WriteBack);
        assert!(both.card[EDGE..EDGE + LEN] == both.title[EDGE..EDGE + LEN]);
    }

    #[test]
    fn a_thread_that_ends_under_a_lock_does_not_stop_the_others() {
        let mut both = Both::new();
        let direct = both.direct(true, &[]);
        let ended = std::thread::scope(|s| {
            s.spawn(|| {
                let _held = direct.ranges[1].0.lock().unwrap();
                panic!("under the lock, as the test means it");
            })
            .join()
        });
        assert!(ended.is_err());
        direct.written(direct.start, direct.end, Event::WriteBack);
        direct.cards_own(&[(direct.start, direct.start + 8)]);
        assert!(both.card[EDGE..EDGE + LEN] == both.title[EDGE..EDGE + LEN]);
    }
}
