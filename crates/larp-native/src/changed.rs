//! What the title wrote that the card's own memory does not have yet, where the processor cannot write that memory in
//! place (no Resizable BAR).
//!
//! The title says of every stretch when it is done with it, thousands of times a frame and often of the same bytes
//! again. Nothing is copied then: the bytes are only marked, with no lock taken, and the next submission takes all that
//! is marked in as few runs as there are ([`Changed::take`]). A stretch told of ten times is copied once.
//!
//! **Exactly the bytes told of are taken.** What lies beside them may be the card's own writing, which title memory does
//! not have, or another thread's that is not done. Whole blocks of [`BLOCK`] bytes are a bit each; what is left at either
//! end of a stretch is kept as it was told.

use std::sync::atomic::Ordering::{AcqRel, Acquire, Release};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Mutex, MutexGuard};

use crate::space::GRANULE;

/// Bytes a bit stands for.
pub const BLOCK: u64 = 16;
const WORDS: usize = (GRANULE / BLOCK / 64) as usize;

/// The marks of one granule.
pub(crate) struct Marks {
    bits: [AtomicU64; WORDS],
    /// It is in [`Changed::granules`].
    listed: AtomicBool,
}

impl Default for Marks {
    fn default() -> Self {
        Marks { bits: [const { AtomicU64::new(0) }; WORDS], listed: AtomicBool::new(false) }
    }
}

impl Marks {
    /// Blocks `from..to`: marked, or no longer.
    fn set(&self, from: u64, to: u64, marked: bool) {
        let mut at = from;
        while at < to {
            let (word, bit) = ((at / 64) as usize, at % 64);
            let n = (64 - bit).min(to - at);
            let bits = (u64::MAX >> (64 - n)) << bit;
            if marked {
                self.bits[word].fetch_or(bits, Release);
            } else {
                self.bits[word].fetch_and(!bits, Release);
            }
            at += n;
        }
    }

    fn take(&self, granule: u64, out: &mut Vec<(u64, u64)>) {
        for (i, word) in self.bits.iter().enumerate() {
            let mut bits = word.swap(0, Acquire);
            while bits != 0 {
                let from = u64::from(bits.trailing_zeros());
                let n = u64::from((bits >> from).trailing_ones());
                bits &= !((u64::MAX >> (64 - n)) << from);
                let start = granule * GRANULE + (i as u64 * 64 + from) * BLOCK;
                out.push((start, start + n * BLOCK));
            }
        }
    }
}

#[derive(Default)]
pub struct Changed {
    /// Granules with marks.
    granules: Mutex<Vec<u64>>,
    /// The ends of stretches that fill no block: from, to.
    ends: Mutex<Vec<(u64, u64)>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Changed {
    /// The title is done with the bytes `from..to`. `marks`: those of a granule.
    pub(crate) fn told<'a>(&self, from: u64, to: u64, marks: impl Fn(u64) -> &'a Marks) {
        if from >= to {
            return;
        }
        let (first, last) = (from.next_multiple_of(BLOCK), to / BLOCK * BLOCK);
        if first >= last {
            lock(&self.ends).push((from, to));
            return;
        }
        if from < first || last < to {
            let mut ends = lock(&self.ends);
            ends.extend([(from, first), (last, to)].into_iter().filter(|(a, b)| a < b));
        }
        let mut at = first;
        while at < last {
            let g = at / GRANULE;
            let end = ((g + 1) * GRANULE).min(last);
            let m = marks(g);
            m.set((at % GRANULE) / BLOCK, (end - g * GRANULE) / BLOCK, true);
            // (The marks first: whoever takes them clears the flag before he looks at them.)
            if !m.listed.swap(true, AcqRel) {
                lock(&self.granules).push(g);
            }
            at = end;
        }
    }

    /// What was told of in `from..to` is owed no longer. (Of the blocks at its ends what lies in it alone.)
    pub(crate) fn untold<'a>(&self, from: u64, to: u64, marks: impl Fn(u64) -> Option<&'a Marks>) {
        let mut at = from.next_multiple_of(BLOCK);
        let last = to / BLOCK * BLOCK;
        while at < last {
            let g = at / GRANULE;
            let end = ((g + 1) * GRANULE).min(last);
            if let Some(m) = marks(g) {
                m.set((at % GRANULE) / BLOCK, (end - g * GRANULE) / BLOCK, false);
            }
            at = end;
        }
        lock(&self.ends).retain(|&(a, b)| a < from || b > to);
    }

    /// What was told of in `granules` (in order) is owed no longer: their memory is another's from now on.
    pub(crate) fn forget<'a>(&self, granules: &[u64], marks: impl Fn(u64) -> Option<&'a Marks>) {
        for m in granules.iter().filter_map(|g| marks(*g)) {
            m.bits.iter().for_each(|word| word.store(0, Release));
        }
        // (An end lies in one granule: whoever tells of a stretch does so granule by granule.)
        lock(&self.ends).retain(|(from, _)| granules.binary_search(&(from / GRANULE)).is_err());
    }

    /// All that was told of since the last time, in order and joined: from, to.
    pub(crate) fn take<'a>(&self, marks: impl Fn(u64) -> &'a Marks) -> Vec<(u64, u64)> {
        let mut runs = std::mem::take(&mut *lock(&self.ends));
        for g in std::mem::take(&mut *lock(&self.granules)) {
            let m = marks(g);
            m.listed.swap(false, AcqRel);
            m.take(g, &mut runs);
        }
        runs.sort_unstable();
        runs.dedup_by(|next, run| {
            let joins = next.0 <= run.1;
            if joins {
                run.1 = run.1.max(next.1);
            }
            joins
        });
        runs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn four() -> Vec<Marks> {
        (0..4).map(|_| Marks::default()).collect()
    }

    #[test]
    fn exactly_the_bytes_told_of_are_taken_and_only_once() {
        let (c, m) = (Changed::default(), four());
        let of = |g: u64| &m[g as usize];
        for (from, to) in [(3, 5), (100, 200), (4096, 8192), (100, 200), (65_000, 70_001), (9, 9)] {
            c.told(from, to, of);
        }
        assert_eq!(c.take(of), [(3, 5), (100, 200), (4096, 8192), (65_000, 70_001)]);
        assert!(c.take(of).is_empty());
    }

    #[test]
    fn neighbours_are_one_run_and_a_gap_of_one_byte_stays() {
        let (c, m) = (Changed::default(), four());
        let of = |g: u64| &m[g as usize];
        for (from, to) in [(0, 2 * GRANULE), (2 * GRANULE, 2 * GRANULE + 7), (2 * GRANULE + 8, 2 * GRANULE + 64)] {
            c.told(from, to, of);
        }
        assert_eq!(c.take(of), [(0, 2 * GRANULE + 7), (2 * GRANULE + 8, 2 * GRANULE + 64)]);
    }

    #[test]
    fn nothing_told_of_while_others_take_is_lost() {
        let (c, m) = (Changed::default(), four());
        let of = |g: u64| &m[g as usize];
        let seen = Mutex::new(vec![false; (4 * GRANULE / 64) as usize]);
        let note = |runs: Vec<(u64, u64)>| {
            let mut seen = lock(&seen);
            for (from, to) in runs {
                (from / 64..to / 64).for_each(|i| seen[i as usize] = true);
            }
        };
        let done = AtomicBool::new(false);
        std::thread::scope(|s| {
            let tellers: Vec<_> = (0..4u64)
                .map(|t| {
                    let c = &c;
                    s.spawn(move || (t..4 * GRANULE / 64).step_by(4).for_each(|i| c.told(i * 64, i * 64 + 64, of)))
                })
                .collect();
            s.spawn(|| {
                while !done.load(Acquire) {
                    note(c.take(of));
                }
            });
            tellers.into_iter().for_each(|t| t.join().unwrap());
            done.store(true, Release);
        });
        note(c.take(of));
        assert!(lock(&seen).iter().all(|s| *s));
    }
}
