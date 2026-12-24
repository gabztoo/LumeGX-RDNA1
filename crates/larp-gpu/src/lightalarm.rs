//! An alarm on the title's records of its lamps (`LARP_LIGHT_ALARM`, on; `0` turns it off).
//!
//! The title keeps 384 records of 512 bytes in a ring of two buffers. Each frame one thread of its
//! own builds the frame's lamps, each whole on its stack, and stores them into the frame's buffer
//! under one write lock; the lock's close sends the whole buffer up (`crate::shadow`'s
//! `close_upload`), and the lamp shadow masks, the water and the lit surfaces read it on the card.
//! They take a lamp's number from cells other programs filled, so any of the 384 may be read, and
//! a record says itself how many planes cut its lamp: what is no record costs the card a loop of
//! up to 255 rounds for every pixel, or shows wrong light.
//!
//! What is looked at, on the title's thread, once a frame:
//! - at the close: every record that is not all zeros has a finite place and radius and no more
//!   planes than it has room for ([`Check::Planes`], [`Check::Place`], [`Check::Radius`]).
//!   Only records in use count: the title writes them in order from 0, never clears the rest, and
//!   stores their number behind the close, so what the close found is judged, and said, as the
//!   ring's next buffer is opened, a frame later;
//! - at the next opening of the same buffer: its bytes are those of its last close
//!   ([`Check::Changed`]: something wrote it with no lock), and the submission that took them up has
//!   finished ([`Check::Early`]: the ring has come round to a buffer still to be read).
//!
//! That it looks is said once, at the first records judged, with how many are in use; and once if
//! the ring is not found or a record cannot be read. None of these lines: the title closed no lock
//! on an array of this size.
//!
//! It changes nothing. A line names the frame, the buffer of the ring, how many frames ago its
//! last close was, the check and the thread; of a record also its words, its address, how many
//! records are in use and the submission that takes them up at the earliest (frame and thread are
//! the close's). Each check says its
//! first eight, then the powers of two.
//!
//! What it cannot see: it reads the title's memory as the lock closes. The card reads a copy, sent
//! from upload memory: bytes that go wrong on that way, or a view of other memory, are not found
//! here. No line and a wrong count on the card would point there.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};

/// The title's array: its records, and a record's bytes.
const RECORDS: usize = 384;
const RECORD: usize = 512;
/// The array's bytes: what tells its buffers from others before anything else is asked.
pub(crate) const BYTES: usize = RECORDS * RECORD;
/// The planes a record has room for: 32 bytes each from 0x90 to 0x1f0.
const PLANES: u32 = 11;
/// A place is this near the camera at most (metres): the world is smaller.
const FAR: f32 = 1e6;
/// What is read of a record: place, radius, and at 0x3c the planes' count in the top byte.
const HEAD: usize = 16;
type Head = [u32; HEAD];

/// Where the title keeps the pointer to the ring (0: not known for this build, or off).
static RING: AtomicUsize = AtomicUsize::new(0);
/// Where it keeps how many records the last close left in use (u32).
static COUNT: AtomicUsize = AtomicUsize::new(0);

/// The front end's places in the title: of its pointer to the ring, a structure whose first two or
/// three words point to its buffers, each with its memory's address at +0x18, and of the number of
/// records in use. `None`: not known for this build. Before the title runs.
pub fn install(places: Option<(usize, usize)>) {
    if std::env::var("LARP_LIGHT_ALARM").is_ok_and(|v| matches!(v.trim(), "0" | "off")) {
        return;
    }
    let Some((ring, count)) = places else {
        tracing::warn!("lamp records: not looked at, their place in this build of the title is not known (LARP_LIGHT_ALARM)");
        return;
    };
    COUNT.store(count, Relaxed);
    RING.store(ring, Relaxed);
    tracing::info!("lamp records: looked at as the title writes them (LARP_LIGHT_ALARM)");
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Check {
    /// Record, planes.
    Planes(usize, u32),
    /// Record, the word that is no place.
    Place(usize, f32),
    /// Record, radius and its inverse square, as half floats.
    Radius(usize, u32),
    /// Other bytes than at the last close, in the records up to this one.
    Changed(usize),
    /// The submission that took the bytes up, and the last one finished.
    Early(u64, u64),
}

impl Check {
    fn kind(self) -> usize {
        match self {
            Check::Planes(..) => 0,
            Check::Place(..) => 1,
            Check::Radius(..) => 2,
            Check::Changed(..) => 3,
            Check::Early(..) => 4,
        }
    }
}

/// What the heads of the records say: the first that is no record, how many are not all zeros,
/// one past the last of those, and a sum of the records up to there.
#[derive(Debug, Default, PartialEq)]
struct Look {
    bad: Option<Check>,
    /// Its number and words.
    bad_head: (usize, Head),
    bad_records: usize,
    records: usize,
    end: usize,
    sum: u64,
}

fn no_record(i: usize, h: &Head) -> Option<Check> {
    if let Some(&w) = h[..3].iter().find(|&&w| !(f32::from_bits(w).abs() <= FAR)) {
        return Some(Check::Place(i, f32::from_bits(w)));
    }
    // (A half float with all its exponent's bits is none or endless.)
    if [h[3] >> 16, h[3] & 0xffff].iter().any(|h| h & 0x7c00 == 0x7c00) {
        return Some(Check::Radius(i, h[3]));
    }
    let planes = h[15] >> 24;
    (planes > PLANES).then_some(Check::Planes(i, planes))
}

/// Looks at the first `most` records; `None` where one cannot be read.
fn look(most: usize, mut read: impl FnMut(usize, &mut Head) -> bool) -> Option<Look> {
    let mut l = Look::default();
    let mut sum = 0u64;
    for i in 0..most {
        let mut h = [0; HEAD];
        if !read(i, &mut h) {
            return None;
        }
        sum = h.chunks_exact(2).fold(sum, |s, w| {
            (s ^ (u64::from(w[0]) | u64::from(w[1]) << 32)).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29)
        });
        if h == [0; HEAD] {
            continue;
        }
        (l.records, l.end, l.sum) = (l.records + 1, i + 1, sum);
        if let Some(bad) = no_record(i, &h) {
            l.bad_records += 1;
            if l.bad.is_none() {
                (l.bad, l.bad_head) = (Some(bad), (i, h));
            }
        }
    }
    Some(l)
}

/// One buffer of the ring, as its last close left it.
#[derive(Clone, Copy, Default)]
struct Slot {
    memory: usize,
    frame: u64,
    end: usize,
    sum: u64,
    /// The submission that took its bytes up (0: none yet).
    sent: u64,
}

struct Watch([Slot; 3], Option<Closed>);

/// The last close, until the title has stored how many of its records are in use.
#[derive(Clone, Copy, Debug)]
struct Closed {
    slot: usize,
    memory: usize,
    frame: u64,
    /// The frame of the buffer's close before.
    before: u64,
    thread: u32,
    /// The first submission that can take the bytes up.
    submission: u64,
    /// The first of all records that is none, with its number and words.
    bad: Option<(Check, (usize, Head))>,
}

/// The records in use as the title says it, and whether that is a number the array has room for.
fn in_use(count: u32) -> (usize, bool) {
    ((count as usize).min(RECORDS), (1..=RECORDS as u32).contains(&count))
}

impl Watch {
    fn slot(&mut self, memory: usize) -> Option<(usize, &mut Slot)> {
        self.0.iter_mut().enumerate().find(|(_, s)| s.memory == memory && memory != 0)
    }

    /// The buffer at `memory` is about to be written again; `finished`: the last submission that has.
    fn opened(&mut self, memory: usize, finished: u64, read: impl FnMut(usize, &mut Head) -> bool) -> [Option<(usize, u64, Check)>; 2] {
        let Some((n, s)) = self.slot(memory) else { return [None; 2] };
        let changed = look(s.end, read).is_some_and(|l| l.sum != s.sum);
        [
            changed.then_some((n, s.frame, Check::Changed(s.end))),
            (s.sent > finished).then_some((n, s.frame, Check::Early(s.sent, finished))),
        ]
    }

    /// The buffer at `memory`, number `n` of the ring, was written in `frame`.
    fn closed(&mut self, n: usize, memory: usize, frame: u64, l: &Look) {
        self.0[n] = Slot { memory, frame, end: l.end, sum: l.sum, sent: 0 };
    }

    fn sent(&mut self, memory: usize, number: u64) {
        if let Some((_, s)) = self.slot(memory) {
            s.sent = number;
        }
    }
}

static WATCH: Mutex<Watch> = Mutex::new(Watch([Slot { memory: 0, frame: 0, end: 0, sum: 0, sent: 0 }; 3], None));

fn watch() -> std::sync::MutexGuard<'static, Watch> {
    WATCH.lock().unwrap_or_else(|e| e.into_inner())
}

fn word(at: usize) -> usize {
    let mut w = 0usize;
    let ok = at >= 0x1_0000 && crate::safecopy::copy_known(at as *const u8, (&raw mut w).cast(), size_of::<usize>());
    if ok { w } else { 0 }
}

/// Which buffer of the ring lies at `memory`.
fn number(memory: usize) -> Option<usize> {
    let ring = word(RING.load(Relaxed));
    (ring != 0).then(|| (0..3).find(|n| word(word(ring + 8 * n).wrapping_add(0x18)) == memory))?
}

fn head(memory: usize) -> impl FnMut(usize, &mut Head) -> bool {
    move |i, h| crate::safecopy::copy_known((memory + i * RECORD) as *const u8, h.as_mut_ptr().cast(), size_of::<Head>())
}

/// Whether an object of `len` bytes may be one of the ring's.
#[inline]
fn may_be(len: usize) -> bool {
    len == BYTES && RING.load(Relaxed) != 0
}

/// A write lock on the buffer object at `memory` opened, before the title has its pointer.
pub(crate) fn opened(memory: usize, len: usize) {
    if !may_be(len) {
        return;
    }
    let (last, found) = {
        let mut w = watch();
        (w.1.take(), w.opened(memory, crate::host::finished(), head(memory)))
    };
    if let Some(c) = last {
        judge(&c);
    }
    let (frame, thread) = (crate::frame::current(), thread());
    for (n, last, check) in found.into_iter().flatten() {
        say((n, last), (frame, thread), check, "");
    }
}

/// What the close `c` found, now that the title says how many records it wrote.
fn judge(c: &Closed) {
    static FIRST: AtomicBool = AtomicBool::new(true);
    let mut count = 0u32;
    let read = crate::safecopy::copy_known(COUNT.load(Relaxed) as *const u8, (&raw mut count).cast(), size_of::<u32>());
    let (used, fits) = in_use(count);
    if !read || !fits {
        static ONCE: AtomicBool = AtomicBool::new(true);
        if ONCE.swap(false, Relaxed) {
            tracing::warn!(count, read, "lamp records: no number of records in use that the array has room for; {used} are looked at (said once; LARP_LIGHT_ALARM)");
        }
    }
    if FIRST.swap(false, Relaxed) {
        tracing::info!(in_use = used, of = RECORDS, slot = c.slot, frame = c.frame, "lamp records: the first whole look is done (LARP_LIGHT_ALARM)");
    }
    let Some((bad, (i, h))) = c.bad.filter(|b| b.1.0 < used) else { return };
    let place = [0, 1, 2].map(|w| f32::from_bits(h[w]));
    let none = look(used, head(c.memory)).map_or(0, |l| l.bad_records);
    let more = format!(
        "; its place {place:?}, word 3 {:#010x}, word 15 {:#010x}, at {:#x}; {none} of the {used} records in use are none; for submission {} or later",
        h[3], h[15], c.memory + i * RECORD, c.submission
    );
    say((c.slot, c.before), (c.frame, c.thread), bad, &more);
}

fn thread() -> u32 {
    // SAFETY: a plain query.
    unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }
}

/// Closes of locks on arrays of the ring's size that are none of its buffers, before one that is.
static STRAYS: AtomicU64 = AtomicU64::new(0);
/// So many, some seconds of play, and the ring counts as not found (one may be another array's).
const STRAYS_MOST: u64 = 256;
/// Set in [`STRAYS`] once a buffer of the ring was seen.
const FOUND: u64 = 1 << 63;

/// Counts a close that is none of the ring's: true once, at the [`STRAYS_MOST`]th with none before.
fn stray(strays: &AtomicU64) -> bool {
    strays.load(Relaxed) & FOUND == 0 && strays.fetch_add(1, Relaxed) + 1 == STRAYS_MOST
}

/// A write lock on it is about to close: the title's stores are in, nothing went up yet.
pub(crate) fn closing(memory: usize, len: usize) {
    if !may_be(len) {
        return;
    }
    let Some(slot) = number(memory) else {
        if stray(&STRAYS) {
            tracing::warn!(at = format_args!("{memory:#x}"), "lamp records: their ring is not found, nothing is looked at so far (said once; LARP_LIGHT_ALARM)");
        }
        return;
    };
    STRAYS.fetch_or(FOUND, Relaxed);
    let Some(l) = look(RECORDS, head(memory)) else {
        static ONCE: AtomicBool = AtomicBool::new(true);
        if ONCE.swap(false, Relaxed) {
            tracing::warn!(slot, at = format_args!("{memory:#x}"), "lamp records: a record cannot be read, this buffer is not looked at (said once; LARP_LIGHT_ALARM)");
        }
        watch().1 = None;
        return;
    };
    let frame = crate::frame::current();
    let submission = crate::host::started() + 1;
    let mut w = watch();
    let before = w.slot(memory).map_or(frame, |(_, s)| s.frame);
    w.closed(slot, memory, frame, &l);
    w.1 = Some(Closed { slot, memory, frame, before, thread: thread(), submission, bad: l.bad.map(|bad| (bad, l.bad_head)) });
}

/// How often each check found something, by [`Check::kind`].
static SAID: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// Submission `number` takes the bytes of the object at `memory` up.
#[inline]
pub(crate) fn sent(memory: usize, len: usize, number: u64) {
    if may_be(len) {
        watch().sent(memory, number);
    }
}

/// Says `check` of buffer `slot`, last closed in frame `last`, found in `frame` on `thread`.
fn say((slot, last): (usize, u64), (frame, thread): (u64, u32), check: Check, more: &str) {
    let times = SAID[check.kind()].fetch_add(1, Relaxed) + 1;
    if times > 8 && !times.is_power_of_two() {
        return;
    }
    let what = match check {
        Check::Planes(i, n) => format!("record {i} says {n} planes, it has room for {PLANES}"),
        Check::Place(i, v) => format!("record {i} has {v} in its place"),
        Check::Radius(i, w) => format!("record {i} has no radius ({w:#010x})"),
        Check::Changed(end) => format!("the first {end} records changed since the last close, with no lock"),
        Check::Early(sent, finished) => {
            format!("written again while submission {sent}, which took it up, runs (finished: {finished}, begun: {})", crate::host::started())
        }
    };
    tracing::warn!(frame, slot, age = frame.saturating_sub(last), thread, times, "lamp records: {what}{more} (LARP_LIGHT_ALARM)");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lamp() -> Head {
        let mut h = [0; HEAD];
        (h[0], h[1], h[2]) = (4.5f32.to_bits(), (-20.0f32).to_bits(), 1.0f32.to_bits());
        // Radius 8, its inverse square 1/64; eight planes.
        (h[3], h[15]) = (0x4800_2400, 8 << 24 | 0x1234);
        h
    }

    fn of(records: &[Head]) -> impl FnMut(usize, &mut Head) -> bool + '_ {
        |i, h| records.get(i).map(|r| *h = *r).is_some()
    }

    #[test]
    fn records_as_the_title_makes_them_are_let_be() {
        let mut full = lamp();
        full[15] = PLANES << 24;
        let l = look(4, of(&[lamp(), [0; HEAD], full, [0; HEAD]])).unwrap();
        assert_eq!((l.bad, l.bad_records, l.records, l.end), (None, 0, 2, 3));
        // The empty records behind the last are not in the sum.
        assert_eq!(look(3, of(&[lamp(), [0; HEAD], full])).unwrap().sum, l.sum);
    }

    #[test]
    fn what_is_no_record_is_named() {
        let with = |i: usize, w: u32| {
            let mut h = lamp();
            h[i] = w;
            look(2, of(&[lamp(), h])).unwrap().bad
        };
        assert_eq!(with(15, 12 << 24), Some(Check::Planes(1, 12)));
        assert_eq!(with(15, u32::MAX), Some(Check::Planes(1, 255)));
        assert!(matches!(with(1, f32::NAN.to_bits()), Some(Check::Place(1, v)) if v.is_nan()));
        assert_eq!(with(2, f32::INFINITY.to_bits()), Some(Check::Place(1, f32::INFINITY)));
        assert_eq!(with(3, 0x7c00_2400), Some(Check::Radius(1, 0x7c00_2400)));
        assert_eq!(with(3, 0x4800_7e00), Some(Check::Radius(1, 0x4800_7e00)));
    }

    #[test]
    fn a_record_that_cannot_be_read_says_nothing() {
        assert_eq!(look(3, of(&[lamp()])), None);
    }

    #[test]
    fn a_buffer_written_again_too_early_or_with_no_lock_is_named() {
        let mut w = Watch([Slot::default(); 3], None);
        let mut records = [lamp(), lamp()];
        let l = look(2, of(&records)).unwrap();
        w.closed(1, 0x1000, 70, &l);
        // Not taken up yet, or finished: nothing.
        assert_eq!(w.opened(0x1000, 5, of(&records)), [None; 2]);
        w.sent(0x1000, 9);
        w.sent(0x2000, 10);
        assert_eq!(w.opened(0x1000, 9, of(&records)), [None; 2]);
        assert_eq!(w.opened(0x1000, 8, of(&records)), [None, Some((1, 70, Check::Early(9, 8)))]);
        records[1][0] ^= 1;
        assert_eq!(w.opened(0x1000, 9, of(&records)), [Some((1, 70, Check::Changed(2))), None]);
        // Another buffer, and none.
        assert_eq!(w.opened(0x2000, 0, of(&records)), [None; 2]);
        assert_eq!(w.opened(0, 0, of(&records)), [None; 2]);
    }

    #[test]
    fn the_number_in_use_is_held_to_the_array() {
        assert_eq!([0, 1, 384, 385, u32::MAX].map(in_use), [(0, false), (1, true), (384, true), (384, false), (384, false)]);
    }

    #[test]
    fn a_ring_not_found_is_said_once_and_not_after_it_was_seen() {
        let strays = AtomicU64::new(0);
        assert_eq!((0..3 * STRAYS_MOST).filter(|_| stray(&strays)).count(), 1);
        let strays = AtomicU64::new(3 | FOUND);
        assert_eq!((0..3 * STRAYS_MOST).filter(|_| stray(&strays)).count(), 0);
    }

    /// The whole way over a ring in memory laid out as the title's.
    #[test]
    fn the_rings_buffers_are_found_and_looked_at() {
        let mut memory = vec![0u32; 2 * BYTES / 4];
        let base = memory.as_mut_ptr() as usize;
        let at = |n: usize| base + n * BYTES;
        let mut count = 200u32;
        COUNT.store(&raw const count as usize, Relaxed);
        let buffers = [[0, 0, 0, at(0)], [0, 0, 0, at(1)]];
        let ring = [&raw const buffers[0] as usize, &raw const buffers[1] as usize, 0];
        let global = &raw const ring as usize;
        RING.store(&raw const global as usize, Relaxed);
        assert_eq!((number(at(0)), number(at(1)), number(at(1) + 64)), (Some(0), Some(1), None));
        let second = at(1);
        for i in 0..200 {
            let from = (BYTES + i * RECORD) / 4;
            memory[from..from + HEAD].copy_from_slice(&lamp());
        }
        closing(second, BYTES);
        let began = std::time::Instant::now();
        for _ in 0..200 {
            closing(second, BYTES);
            opened(second, BYTES);
        }
        println!("a frame's looks: {:.1} us", began.elapsed().as_secs_f64() * 1e6 / 200.0);
        let (n, s) = watch().slot(second).map(|(n, s)| (n, *s)).unwrap();
        assert_eq!((n, s.end), (1, 200));
        // What is no record is judged by the number the title stores behind the close: one it
        // never wrote is let be, one in use is said (counted under planes).
        let planes = || SAID[0].load(Relaxed);
        memory[(BYTES + 200 * RECORD) / 4 + 15] = u32::MAX;
        closing(second, BYTES);
        let before = planes();
        opened(at(0), BYTES);
        assert_eq!(planes(), before, "a record not in use");
        closing(second, BYTES);
        // SAFETY: the test's own number, which nothing else reads now.
        unsafe { (&raw mut count).write_volatile(201) };
        opened(at(0), BYTES);
        assert_eq!(planes(), before + 1);
        assert!(watch().1.is_none(), "judged once");
        opened(at(0), BYTES);
        assert_eq!(planes(), before + 1);
        COUNT.store(0, Relaxed);
        RING.store(0, Relaxed);
    }
}
