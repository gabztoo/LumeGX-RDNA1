//! The fed heap with a lock for each [`BYTES`] of it, in place of one for the
//! whole heap: written straight into card memory the CPU maps
//! (`LARP_FEED_RANGES`), or through upload memory and the feed's queue of
//! copies (`LARP_FEED_RANGES_COPIED`).
//!
//! What a lock is for: two announcements of the same bytes must reach the
//! card in the order in which the bytes were read, or the older ones stay
//! there. Only announcements that overlap need that, so each byte of the
//! heap belongs to one lock ([`Ranged::range_of`]), held from the read of
//! title memory to the fence behind the store, or to the copy's place in the
//! queue. Nothing else here needs one: where the heap lies and where it is
//! mapped never change once it is made.
//!
//! Through the queue, under the range's lock: a piece of upload memory is
//! cut under the feed's lock; the bytes are copied into it with that lock
//! let go; the piece is queued under the feed's lock again. So
//! - the queue holds finished pieces only, and a submission takes all of it
//!   with the feed's lock alone: it waits for no copy under way and passes
//!   none over;
//! - pieces that share a byte are queued in the order the byte was read,
//!   since the later one is not cut before the earlier one is queued;
//! - a piece cut and not yet queued counts as waiting in its arena
//!   (`crate::staging`), which is then neither cut anew nor let go;
//! - upload memory is made with no lock held, the range's neither.
//!
//! An announcement whose call has returned is all in the queue, and so goes
//! ahead of every submission begun after that. One still under way as a
//! submission takes the queue goes in part with that one and in part with
//! the next; under the one lock the submission waited for it. The title can
//! count on neither: it did not wait for the call to return.
//!
//! An announcement over several ranges goes through them from the lowest
//! up and lets each go before it takes the next: a thread never waits for
//! one while it holds another. Its parts may so land between those of
//! another announcement; each byte is still the last read, and all of them
//! are there, or queued, when the call returns.
//!
//! The order of the locks a thread may hold together, first to last:
//! 1. the locks of the title's shared tables (`apps/larp` `tablelocks`),
//!    held over title code that announces;
//! 2. [`Ranged::told`], by [`Ranged::cards_own`] alone;
//! 3. one range's lock;
//! 4. the feed's own (`FEED`), for a cut or a piece queued.
//!
//! Under a range's lock no title code runs. A thread that holds the feed's
//! lock takes no range's: the first fill copies under it alone, before there
//! is a [`Ranged`], and makes that under it while no other thread can see it.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, TryLockError};

use super::{EVENTS, Event, FEED, HELD_US, REFUSED, count, outside, queue_apart, queue_apart_together, take, written_through};
use crate::staging::{Made, Want};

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

/// `LARP_FEED_RANGES_COPIED` (off): the same where the heap is fed by
/// copies.
pub(super) fn copied_on() -> bool {
    larp_core::switch::on_or("LARP_FEED_RANGES_COPIED", false)
}

/// A range's lock, on a cache line of its own, over the card's own parts of
/// the range (sorted and apart), and how often it was taken: written only by
/// who holds the lock, on the line that thread has anyway.
#[repr(align(64))]
struct Range(Mutex<Vec<(usize, usize)>>, AtomicU64);

impl Range {
    /// Its lock was taken, by the caller.
    fn count(&self) {
        self.1.store(self.1.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
    }
}

/// The heap, by ranges.
pub(super) struct Ranged {
    /// Title memory `[start, end)`.
    start: usize,
    end: usize,
    /// Where its first byte is mapped in the card buffer. 0: it is not, and
    /// the bytes go by the feed's queue.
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

impl Ranged {
    /// Title memory `[start, end)` mapped at `into` for writing, for the
    /// run (0: through the feed's queue); `own`: the card's own ranges
    /// (sorted and apart).
    ///
    /// # Safety
    /// `into` is 0, or mapped writable memory of `end - start` bytes for as long
    /// as this lives, and what lies there is written only through it.
    pub(super) unsafe fn new(start: usize, end: usize, into: usize, own: &[(usize, usize)]) -> Ranged {
        // SAFETY: by the contract.
        unsafe { Ranged::with(start, end, into, SHIFT, own) }
    }

    /// [`Ranged::new`], with ranges of `1 << shift` bytes.
    ///
    /// # Safety
    /// As there.
    unsafe fn with(start: usize, end: usize, into: usize, shift: u32, own: &[(usize, usize)]) -> Ranged {
        let count = (end - start - 1 >> shift) + 1;
        let ranges = (0..count).map(|_| Range(Mutex::new(Vec::new()), AtomicU64::new(0))).collect();
        let ranged = Ranged { start, end, into, shift, ranges, told: Mutex::new(Vec::new()) };
        ranged.cards_own(own);
        ranged
    }

    /// The range that `at` of title memory lies in.
    fn range_of(&self, at: usize) -> usize {
        at - self.start >> self.shift
    }

    /// Title memory of range `i`, cut to the heap.
    fn span(&self, i: usize) -> (usize, usize) {
        (self.start + (i << self.shift), (self.start + (i + 1 << self.shift)).min(self.end))
    }

    /// How often its ranges' locks were taken for announcements, since it was made.
    pub(super) fn taken(&self) -> u64 {
        self.ranges.iter().map(|r| r.1.load(Ordering::Relaxed)).sum()
    }

    fn lock(&self, i: usize, event: Event, len: usize) -> MutexGuard<'_, Vec<(usize, usize)>> {
        let own = self.lock_of(i, event, len);
        self.ranges[i].count();
        own
    }

    fn lock_of(&self, i: usize, event: Event, len: usize) -> MutexGuard<'_, Vec<(usize, usize)>> {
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

    /// Whether the bytes go by the feed's queue of copies.
    pub(super) fn copied(&self) -> bool {
        self.into == 0
    }

    /// Title memory `[from, to)`, cut to the heap, is in the card buffer (or
    /// its copy there queued) when this returns, with the bytes it has now
    /// or later ones, but for the card's own ranges. `Err`: there was no
    /// upload memory for what begins there, and nothing from there on went.
    pub(super) fn written(&self, from: usize, to: usize, event: Event) -> Result<(), usize> {
        self.written_by(from, to, event, &mut |a, b, made| self.up(a, b, event, made), Want::make)
    }

    /// [`Ranged::written`] with `up` for each part under its range's lock
    /// and `make` for the memory one wants, with no lock held.
    fn written_by<M, W>(
        &self,
        from: usize,
        to: usize,
        event: Event,
        up: &mut impl FnMut(usize, usize, &mut Option<M>) -> Result<(), W>,
        make: impl Fn(W) -> Option<M>,
    ) -> Result<(), usize> {
        let (mut at, to) = (from.max(self.start), to.min(self.end));
        let (mut kept, mut passed) = (0, 0);
        let mut made: Option<M> = None;
        let mut short = None;
        while at < to {
            let i = self.range_of(at);
            let end = to.min(self.span(i).1);
            let own = self.lock(i, event, to - at);
            let (held, since) = (std::time::Instant::now(), crate::timeline::since());
            // How far this section came, and what the rest of the range wants.
            let (mut reached, mut wanted) = (end, None);
            let mut part = |a: usize, b: usize| match up(a, b, &mut made) {
                Ok(()) => {
                    kept += b - a;
                    true
                }
                Err(want) => {
                    (reached, wanted) = (a, Some(want));
                    false
                }
            };
            if own.is_empty() {
                part(at, end);
            } else {
                // (All: up to the first that wants memory.)
                outside(at, end, &own).into_iter().all(|(a, b)| part(a, b));
            }
            passed += reached - at;
            // Before the lock goes: the next to store here comes behind.
            // (A piece's bytes were let out before it was queued.)
            if !self.copied() {
                written_through();
            }
            drop(own);
            count(HELD_US, held.elapsed().as_micros() as u64);
            crate::timeline::long(since, crate::timeline::FEED_HELD + event as u32, (reached - at) as u64);
            // Made for a part that came out otherwise: dropped unlocked.
            drop(made.take());
            at = reached;
            if let Some(want) = wanted {
                made = make(want);
                if made.is_none() {
                    short = Some(at);
                    break;
                }
            }
        }
        if kept > 0 {
            count(2 * event as usize, 1);
            count(2 * event as usize + 1, kept as u64);
        }
        if kept < passed {
            count(REFUSED, 1);
            count(REFUSED + 1, (passed - kept) as u64);
        }
        short.map_or(Ok(()), Err)
    }

    /// [`Ranged::written`] for `parts` (sorted and apart): each range's lock is taken once for all
    /// of them that lie in it. What found no upload memory made comes back, and none of it went.
    pub(super) fn written_together(&self, parts: &[(usize, usize)], event: Event) -> Vec<(usize, usize)> {
        self.together_by(parts, event, &mut |pieces| {
            if self.copied() {
                return queue_apart_together(&FEED, self.start, pieces, event);
            }
            for &(a, b) in pieces {
                take(a, (self.into + (a - self.start)) as *mut u8, b - a);
            }
            pieces.len()
        })
    }

    /// [`Ranged::written_together`] with `up` for the pieces of one range under its lock: how many
    /// of them went, from the first on.
    fn together_by(
        &self,
        parts: &[(usize, usize)],
        event: Event,
        up: &mut impl FnMut(&[(usize, usize)]) -> usize,
    ) -> Vec<(usize, usize)> {
        let (mut left, mut pieces) = (Vec::new(), Vec::new());
        // Pieces and bytes gone, parts with bytes of the card's own and those bytes.
        let mut counts = [0usize; 4];
        let mut parts = parts.iter().map(|&(a, b)| (a.max(self.start), b.min(self.end))).filter(|&(a, b)| a < b).peekable();
        // The part under way, from where it goes on.
        let mut next = parts.next();
        while let Some((at, _)) = next {
            let i = self.range_of(at);
            let end = self.span(i).1;
            let own = self.lock(i, event, end - at);
            let (held, since) = (std::time::Instant::now(), crate::timeline::since());
            pieces.clear();
            let mut meant = 0;
            while let Some((a, b)) = next.filter(|&(a, _)| a < end) {
                let to = b.min(end);
                meant += to - a;
                if own.is_empty() {
                    pieces.push((a, to));
                } else {
                    pieces.extend(outside(a, to, &own));
                }
                next = if to < b { Some((to, b)) } else { parts.next() };
            }
            let of_the_heaps: usize = pieces.iter().map(|&(a, b)| b - a).sum();
            let went = up(&pieces);
            // As in `written_by`: before the lock goes.
            if !self.copied() {
                written_through();
            }
            drop(own);
            count(HELD_US, held.elapsed().as_micros() as u64);
            crate::timeline::long(since, crate::timeline::FEED_HELD + event as u32, meant as u64);
            counts[0] += went;
            counts[1] += pieces[..went].iter().map(|&(a, b)| b - a).sum::<usize>();
            if of_the_heaps < meant {
                counts[2] += 1;
                counts[3] += meant - of_the_heaps;
            }
            left.extend_from_slice(&pieces[went..]);
        }
        for (at, n) in [2 * event as usize, 2 * event as usize + 1, REFUSED, REFUSED + 1].into_iter().zip(counts) {
            if n > 0 {
                count(at, n as u64);
            }
        }
        left
    }

    /// `[from, to)`, inside one range whose lock is held, goes up.
    fn up(&self, from: usize, to: usize, event: Event, made: &mut Option<Made>) -> Result<(), Want> {
        if self.copied() {
            return queue_apart(&FEED, self.start, from, to, event, made);
        }
        take(from, (self.into + (from - self.start)) as *mut u8, to - from);
        Ok(())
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
mod queue_tests;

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
        fn ranged(&mut self, ranges: bool, own: &[(usize, usize)]) -> Ranged {
            let start = self.title.as_ptr() as usize + EDGE;
            let own: Vec<_> = own.iter().map(|&(a, b)| (start + a, start + b)).collect();
            // SAFETY: the card's bytes, kept by the caller for the test.
            unsafe { Ranged::with(start, start + LEN, self.card.as_mut_ptr() as usize + EDGE, if ranges { SHIFT } else { WHOLE }, &own) }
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
        let (a, b) = (one.ranged(false, &own), many.ranged(true, &own));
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
                d.written(at, at + len, Event::WriteBack).unwrap();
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

    /// A job's announcements, one by one as they come and all at its end: the same bytes on the
    /// card once the job is over, and none in the card's own ranges.
    #[test]
    fn a_jobs_announcements_made_at_its_end_send_the_same_bytes() {
        let own = [(100, 4000), (BYTES - 50, BYTES + 70), (3 * BYTES, 4 * BYTES)];
        let (mut one, mut end) = (Both::new(), Both::new());
        let (a, b) = (one.ranged(true, &own), end.ranged(true, &own));
        let mut r = Rng(99);
        let mut told = 0;
        for job in 0..300 {
            let mut kept = Vec::new();
            for n in 0..r.below(60) {
                // Records from the top down, lists side by side, ones over a range's end and past the heap's.
                let from = match n % 5 {
                    0 | 1 => LEN - 96 * (1 + r.below(200)),
                    2 => 64 * r.below(LEN / 64),
                    3 => EDGE + BYTES * (1 + r.below(5)) - 1 - r.below(90),
                    _ => r.below(LEN + 2 * EDGE - 700),
                };
                let len = [92, 64, 130, 1 + r.below(700)][r.below(4)].min(LEN + 2 * EDGE - from);
                for both in [&one, &end] {
                    let at = both.title.as_ptr() as usize + from;
                    put(at, (job + n) as u8);
                    put(at + len - 1, n as u8);
                }
                let at = one.title.as_ptr() as usize + from;
                a.written(at, at + len, Event::WriteBack).unwrap();
                let at = end.title.as_ptr() as usize + from;
                kept.push((at, at + len));
            }
            let mut joined = kept.clone();
            super::super::join(&mut joined);
            assert!(joined.windows(2).all(|w| w[0].1 < w[1].0));
            assert!(kept.iter().all(|k| joined.iter().any(|j| j.0 <= k.0 && k.1 <= j.1)));
            assert!(b.written_together(&joined, Event::WriteBack).is_empty());
            assert!(one.card == end.card, "job {job}");
            told += kept.len() as u64;
        }
        // One lock for each announcement or more, against one for each of the 6 ranges a job has bytes in at the most.
        assert!(a.taken() >= told - 300 && b.taken() <= 6 * 300, "{told}: {} and {}", a.taken(), b.taken());
    }

    /// Eight threads, each with bytes of its own spread over the heap, write
    /// them and announce a range that holds them and other threads' bytes
    /// too, most over a range's end. Every write is announced after it, so
    /// the card must hold each thread's byte from its announcement's return
    /// on (older bytes landing last are counted), and title memory at the
    /// end.
    fn race(ranges: bool, together: bool) -> (Both, usize) {
        const THREADS: usize = 8;
        let mut both = Both::new();
        let ranged = both.ranged(ranges, &[]);
        let start = ranged.start;
        ranged.written(start, start + LEN, Event::WriteBack).unwrap();
        let old = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for t in 0..THREADS {
                let (ranged, old) = (&ranged, &old);
                s.spawn(move || {
                    let mut r = Rng(t as u64 * 977 + 13);
                    // SAFETY: a byte of the card's that holds only this thread's.
                    let card = |at: usize| unsafe { ((ranged.into + at) as *const u8).read_volatile() };
                    let mut last = None;
                    let mut kept: Vec<(usize, usize)> = Vec::new();
                    for n in 0..20_000usize {
                        // About a range's end, in the same few places for all.
                        let middle = BYTES * (1 + r.below(5));
                        let at = (middle - 32 + r.below(64)) / THREADS * THREADS + t;
                        let v = (n * 7 + t) as u8;
                        old.fetch_add(usize::from(last.is_some_and(|(at, v)| card(at) != v)), Ordering::Relaxed);
                        last = Some((at, v));
                        put(start + at, v);
                        let (before, after) = if n % 64 == 0 { (r.below(BYTES), r.below(BYTES)) } else { (r.below(600), r.below(600)) };
                        let of_job = (start + at.saturating_sub(before), start + at + 1 + after);
                        if together {
                            // (Nothing is promised before a job's end.)
                            kept.push(of_job);
                            last = None;
                            if n % 40 == 39 {
                                super::super::join(&mut kept);
                                assert!(ranged.written_together(&kept, Event::WriteBack).is_empty());
                                kept.clear();
                                last = Some((at, v));
                            }
                            continue;
                        }
                        ranged.written(of_job.0, of_job.1, Event::WriteBack).unwrap();
                        old.fetch_add(usize::from(card(at) != v), Ordering::Relaxed);
                    }
                });
            }
        });
        drop(ranged);
        (both, old.into_inner())
    }

    #[test]
    fn crossing_writes_of_many_threads_leave_what_the_one_lock_leaves() {
        let ((one, a), (many, b), (jobs, c)) = (race(false, false), race(true, false), race(true, true));
        assert_eq!((a, b, c), (0, 0, 0), "older bytes landed behind newer ones");
        assert!(jobs.card == one.card, "told at the jobs' ends");
        assert!(one.title == many.title, "the threads write the same bytes");
        assert!(one.card[EDGE..EDGE + LEN] == one.title[EDGE..EDGE + LEN], "one lock");
        assert!(many.card[EDGE..EDGE + LEN] == many.title[EDGE..EDGE + LEN], "ranges");
        assert!(one.card == many.card);
    }

    #[test]
    fn a_crossing_write_holds_one_range_at_a_time_from_the_lowest_up() {
        let mut both = Both::new();
        let ranged = both.ranged(true, &[]);
        let (start, done) = (ranged.start, AtomicBool::new(false));
        let card = |at: usize| unsafe { ((ranged.into + at) as *const u8).read_volatile() };
        std::thread::scope(|s| {
            let held = ranged.ranges[2].0.lock().unwrap();
            s.spawn(|| {
                ranged.written(start + BYTES - 9, start + 4 * BYTES, Event::WriteBack).unwrap();
                done.store(true, Ordering::Release);
            });
            // Ranges 0 and 1 are through when their last bytes are there and their locks free.
            let title = |at: usize| unsafe { ((start + at) as *const u8).read_volatile() };
            while card(BYTES - 1) != title(BYTES - 1) || card(2 * BYTES - 1) != title(2 * BYTES - 1) {
                std::thread::yield_now();
            }
            drop(ranged.ranges[0].0.lock().unwrap());
            drop(ranged.ranges[1].0.lock().unwrap());
            assert!(!done.load(Ordering::Acquire));
            assert_eq!(card(2 * BYTES), 0xEE);
            assert_eq!(card(3 * BYTES), 0xEE);
            // Another thread's record elsewhere does not wait meanwhile.
            ranged.written(start + 4 * BYTES + 8, start + 4 * BYTES + 100, Event::Layer).unwrap();
            assert_eq!(card(4 * BYTES + 8), title(4 * BYTES + 8));
            drop(held);
        });
        assert!(done.load(Ordering::Acquire));
        assert!(both.card[EDGE + BYTES - 9..EDGE + 4 * BYTES] == both.title[EDGE + BYTES - 9..EDGE + 4 * BYTES]);
    }

    #[test]
    fn nothing_goes_where_the_card_has_its_own_once_that_is_told() {
        let mut both = Both::new();
        let ranged = both.ranged(true, &[]);
        let start = ranged.start;
        let own = (BYTES / 2, 3 * BYTES + 100);
        let (stop, turns) = (AtomicBool::new(false), AtomicUsize::new(0));
        let card = |a: usize, b: usize| unsafe { std::slice::from_raw_parts((ranged.into + a) as *const u8, b - a) }.to_vec();
        std::thread::scope(|s| {
            for t in 0..3 {
                let (ranged, stop, turns) = (&ranged, &stop, &turns);
                s.spawn(move || {
                    let mut n = 0u8;
                    while !stop.load(Ordering::Acquire) {
                        n = n.wrapping_add(1);
                        for at in (t..LEN).step_by(997) {
                            put(start + at, n);
                        }
                        ranged.written(start, start + LEN, Event::WriteBack).unwrap();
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
                ranged.cards_own(&[(start + own.0, start + own.1)]);
                let was = card(own.0, own.1);
                wait(6);
                let same = card(own.0, own.1) == was;
                ranged.cards_own(&[]);
                if !same {
                    stop.store(true, Ordering::Release);
                }
                assert!(same);
            }
            stop.store(true, Ordering::Release);
        });
        // Given back, it is written again.
        ranged.written(start, start + LEN, Event::WriteBack).unwrap();
        assert!(both.card[EDGE..EDGE + LEN] == both.title[EDGE..EDGE + LEN]);
    }

    #[test]
    fn a_thread_that_ends_under_a_lock_does_not_stop_the_others() {
        let mut both = Both::new();
        let ranged = both.ranged(true, &[]);
        let ended = std::thread::scope(|s| {
            s.spawn(|| {
                let _held = ranged.ranges[1].0.lock().unwrap();
                panic!("under the lock, as the test means it");
            })
            .join()
        });
        assert!(ended.is_err());
        ranged.written(ranged.start, ranged.end, Event::WriteBack).unwrap();
        ranged.cards_own(&[(ranged.start, ranged.start + 8)]);
        assert!(both.card[EDGE..EDGE + LEN] == both.title[EDGE..EDGE + LEN]);
    }
}
