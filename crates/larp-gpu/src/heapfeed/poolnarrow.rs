//! `LARP_FED_POOL_NARROW` (on): the title's write-back of its whole gpupool region sends only what is
//! not a free record of one of the title's memory pools inside it.
//!
//! The facts it rests on (the title's code, `larp_game::hooks::MemoryPools`):
//! - The pools are made once at render init: fixed-stride records, each with a byte whose bit 0
//!   is set while the record is in use.
//! - The allocator sets the bit right after it pops the free list, before its caller writes the
//!   record.
//! - The deferred free clears the bit one frame slot after the free was asked and writes the
//!   free-list link into the record's first dword; nothing else writes a free record.
//!
//! The rule, at the write-back of the whole region, before the title's own write-back:
//! 1. Read every pool's map. Every byte of the region goes up as before but the records whose
//!    bit 0 is clear ([`narrow`]); bytes in no pool go up as before.
//! 2. After those sends, read the maps again: a record that was free at the first read and is in
//!    use now went into use during the sends, and goes up whole ([`now_in_use`]).
//!
//! So every byte of a record in use at the write-back goes up with the bytes title memory holds
//! then, as with the whole region; a record that goes into use after it goes up at the next
//! write-back of the region (as every record written after it does today). What is not sent is a
//! free record's bytes (its link dword and what its last lifetime left), which no list reads: a
//! list still in flight on a record freed since its recording reads the record's last in-use
//! bytes, which is what it was recorded against (today it would read the link over its first
//! dword).
//!
//! The pool of 48-byte records is not in the title's table of pools: it goes up whole. While
//! `crate::recfree` holds a record given back, its bit stays set, so a record goes unsent only
//! when no list in flight can name it.

/// One of the title's pools: records `[records, records + stride * count)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pool {
    pub records: usize,
    pub stride: usize,
    pub count: usize,
}

impl Pool {
    fn end(&self) -> usize {
        self.records + self.stride * self.count
    }
}

/// Free bytes between two ranges in use are sent with them when they are fewer than this: a
/// range costs a turn of the feed's lock and a copy of its own, and a free record's bytes do no
/// harm (they always went up).
pub const JOIN: usize = 512;

/// The most free runs left out: with more, the shorter ones are sent too, so that the pieces
/// can never cost more than the bytes left out save (measured: 0.08 to 0.1 us a piece beside its
/// bytes, and 1,000 pieces cost next to nothing).
const MOST_RUNS: usize = 2_000;

/// More records than any pool of the title's has (its links have 17 bits).
const MOST: usize = 1 << 17;

/// What [`narrow`] found: the region's ranges to send, the runs of free records (pool, first,
/// one past the last), the bytes left out and those in no pool. Kept by the caller from one
/// write-back to the next, for its memory.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Narrowed {
    pub sends: Vec<(usize, usize)>,
    pub free: Vec<(u32, u32, u32)>,
    pub free_bytes: u64,
    pub outside_bytes: u64,
    skip: Vec<(usize, usize)>,
    spans: Vec<(usize, usize)>,
}

/// The pools lying wholly inside `[from, to)`, with a stride and records in reason; others are
/// not read, and their bytes go up whole.
fn inside(from: usize, to: usize, pools: &[Pool]) -> impl Iterator<Item = (usize, &Pool)> {
    pools.iter().enumerate().filter(move |(_, p)| {
        p.stride > 0 && p.stride <= to - from && (1..=MOST).contains(&p.count) && p.records >= from && p.end() <= to
    })
}

/// The region `[from, to)` less the free records of `pools` (`in_use(pool, record)`), into
/// `out`; free runs under `join` bytes are not left out.
pub fn narrow(from: usize, to: usize, pools: &[Pool], join: usize, in_use: impl Fn(usize, usize) -> bool, out: &mut Narrowed) {
    let Narrowed { sends, free, free_bytes, outside_bytes, skip, spans } = out;
    sends.clear();
    free.clear();
    skip.clear();
    spans.clear();
    for (i, p) in inside(from, to, pools) {
        spans.push((p.records, p.end()));
        let mut k = 0;
        while k < p.count {
            if in_use(i, k) {
                k += 1;
                continue;
            }
            let first = k;
            while k < p.count && !in_use(i, k) {
                k += 1;
            }
            free.push((i as u32, first as u32, k as u32));
            skip.push((p.records + first * p.stride, p.records + k * p.stride));
        }
    }
    *outside_bytes = (to - from) as u64 - union(spans);
    union(skip);
    let mut least = join;
    skip.retain(|&(a, b)| b - a >= least);
    while skip.len() > MOST_RUNS {
        least = (2 * least).max(64);
        skip.retain(|&(a, b)| b - a >= least);
    }
    *free_bytes = skip.iter().map(|&(a, b)| (b - a) as u64).sum();
    // `skip` is sorted and apart.
    let mut at = from;
    for &(a, b) in skip.iter() {
        if a > at {
            sends.push((at, a));
        }
        at = at.max(b);
    }
    if at < to {
        sends.push((at, to));
    }
}

/// `ranges` sorted and joined in place; their bytes.
fn union(ranges: &mut Vec<(usize, usize)>) -> u64 {
    ranges.sort_unstable();
    let mut joined: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for &(a, b) in ranges.iter() {
        match joined.last_mut() {
            Some(l) if a <= l.1 => l.1 = l.1.max(b),
            _ => joined.push((a, b)),
        }
    }
    *ranges = joined;
    ranges.iter().map(|&(a, b)| (b - a) as u64).sum()
}

/// Of the records in `free` ([`Narrowed::free`]), those in use now, as joined ranges.
pub fn now_in_use(pools: &[Pool], free: &[(u32, u32, u32)], in_use: impl Fn(usize, usize) -> bool) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for &(i, first, end) in free {
        let p = &pools[i as usize];
        for k in first as usize..end as usize {
            if !in_use(i as usize, k) {
                continue;
            }
            let (a, b) = (p.records + k * p.stride, p.records + (k + 1) * p.stride);
            match out.last_mut() {
                Some(l) if l.1 == a => l.1 = b,
                _ => out.push((a, b)),
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn narrow(from: usize, to: usize, pools: &[Pool], in_use: impl Fn(usize, usize) -> bool) -> Narrowed {
        let mut out = Narrowed::default();
        super::narrow(from, to, pools, 0, in_use, &mut out);
        out
    }

    #[test]
    fn small_gaps_go_with_their_neighbours_and_senseless_pools_go_whole() {
        let pools = [Pool { records: 0x1000, stride: 0x100, count: 16 }];
        // Free: 2 (0x100 bytes) and 5 to 9 (0x500 bytes).
        let used = |_: usize, k: usize| k != 2 && !(5..10).contains(&k);
        let mut out = Narrowed::default();
        super::narrow(0x1000, 0x3000, &pools, 0x200, used, &mut out);
        assert_eq!(out.sends, vec![(0x1000, 0x1500), (0x1A00, 0x3000)]);
        assert_eq!((out.free_bytes, out.free.as_slice()), (0x500, &[(0, 2, 3), (0, 5, 10)][..]));
        // Record 2, sent as free, and 6, left out, are taken meanwhile: both go up.
        assert_eq!(now_in_use(&pools, &out.free, |_, k| k == 2 || k == 6), vec![(0x1200, 0x1300), (0x1600, 0x1700)]);
        for odd in [
            Pool { records: 0x1000, stride: 0, count: 16 },
            Pool { records: 0x1000, stride: 1 << 40, count: 16 },
            Pool { records: 0x1000, stride: 0x100, count: 1 << 31 },
            Pool { records: 0x800, stride: 0x100, count: 16 },
        ] {
            super::narrow(0x1000, 0x3000, &[odd], 0, |_, _| false, &mut out);
            assert_eq!((out.sends.as_slice(), out.free.len(), out.free_bytes), (&[(0x1000, 0x3000)][..], 0, 0), "{odd:?}");
        }
    }

    /// A small linear generator, for the synthetic sequences.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            self.0 >> 33
        }
    }

    #[test]
    fn free_records_are_left_out_and_the_rest_goes_whole() {
        let pools = [Pool { records: 0x100, stride: 0x10, count: 4 }, Pool { records: 0x200, stride: 0x20, count: 2 }];
        // Pool 0: records 1 and 2 free; pool 1: record 1 free.
        let used = |i: usize, k: usize| !matches!((i, k), (0, 1) | (0, 2) | (1, 1));
        let n = narrow(0x80, 0x300, &pools, used);
        assert_eq!(n.sends, vec![(0x80, 0x110), (0x130, 0x220), (0x240, 0x300)]);
        assert_eq!(n.free, vec![(0, 1, 3), (1, 1, 2)]);
        assert_eq!(n.free_bytes, 0x40);
        assert_eq!(n.outside_bytes, (0x280 - 0x40 - 0x40) as u64);
        // A pool not wholly inside the region is not read: sent whole.
        let n = narrow(0x80, 0x220, &pools, |_, _| false);
        assert_eq!(n.sends, vec![(0x80, 0x100), (0x140, 0x220)]);
        // Nothing free: the region whole, as before.
        assert_eq!(narrow(0x80, 0x300, &pools, |_, _| true).sends, vec![(0x80, 0x300)]);
    }

    #[test]
    fn many_small_runs_do_not_make_many_pieces() {
        // Every other record of 16 bytes is free; and one run of 0x1000 bytes.
        let pools = [Pool { records: 0, stride: 16, count: 50_000 }, Pool { records: 0x10_0000, stride: 16, count: 0x100 }];
        let n = narrow(0, 0x11_0000, &pools, |i, k| i == 0 && k % 2 == 0);
        assert_eq!(n.sends, vec![(0, 0x10_0000), (0x10_1000, 0x11_0000)]);
        assert_eq!((n.free_bytes, n.free.len()), (0x1000, 25_001));
    }

    #[test]
    fn a_record_that_goes_into_use_during_the_sends_goes_up() {
        let pools = [Pool { records: 0, stride: 8, count: 8 }];
        let n = narrow(0, 64, &pools, |_, k| k % 2 == 0);
        assert_eq!(n.free.len(), 4);
        // Records 3 and 5 taken meanwhile.
        assert_eq!(now_in_use(&pools, &n.free, |_, k| k % 2 == 0 || k == 3 || k == 5), vec![(24, 32), (40, 48)]);
        assert!(now_in_use(&pools, &n.free, |_, k| k % 2 == 0).is_empty());
    }

    /// A synthetic run of frames: the title allocates (bit set, then the record written),
    /// frees (bit cleared one slot late, link written), writes in use records in place and
    /// writes bytes outside the pools, with write-backs between. The card under the narrowed
    /// sends must hold, for every byte inside a record in use at a write-back, what the card
    /// under the whole-region sends holds; and every byte in no pool alike.
    #[test]
    fn narrowed_sends_reproduce_full_sends_inside_in_use_records() {
        const REGION: usize = 4096;
        let pools = [Pool { records: 256, stride: 48, count: 40 }, Pool { records: 2304, stride: 96, count: 16 }];
        let mut rng = Rng(7);
        let mut title = vec![0u8; REGION];
        let mut used: Vec<Vec<bool>> = pools.iter().map(|p| vec![false; p.count]).collect();
        let mut freeing: Vec<(usize, usize)> = Vec::new();
        let (mut full, mut narrowed) = (vec![0u8; REGION], vec![0u8; REGION]);
        let in_pool = |at: usize| pools.iter().enumerate().find(|(_, p)| at >= p.records && at < p.end()).map(|(i, p)| (i, (at - p.records) / p.stride));
        for frame in 0..400 {
            // The deferred free of the slot before.
            for (i, k) in std::mem::take(&mut freeing) {
                used[i][k] = false;
                let at = pools[i].records + k * pools[i].stride;
                title[at..at + 4].copy_from_slice(&(rng.next() as u32).to_le_bytes());
            }
            for _ in 0..30 {
                match rng.next() % 4 {
                    0 => {
                        // Allocate and write a record.
                        let i = (rng.next() % 2) as usize;
                        let k = (rng.next() as usize) % pools[i].count;
                        if !used[i][k] {
                            used[i][k] = true;
                            let at = pools[i].records + k * pools[i].stride;
                            for b in &mut title[at..at + pools[i].stride] {
                                *b = rng.next() as u8;
                            }
                        }
                    }
                    1 => {
                        // Free one (bit cleared at the next slot).
                        let i = (rng.next() % 2) as usize;
                        let k = (rng.next() as usize) % pools[i].count;
                        if used[i][k] && !freeing.contains(&(i, k)) {
                            freeing.push((i, k));
                        }
                    }
                    2 => {
                        // An in-place write of a record in use.
                        let at = (rng.next() as usize) % REGION;
                        if in_pool(at).is_some_and(|(i, k)| used[i][k]) {
                            title[at] = rng.next() as u8;
                        }
                    }
                    _ => {
                        // A write in no pool.
                        let at = (rng.next() as usize) % REGION;
                        if in_pool(at).is_none() {
                            title[at] = rng.next() as u8;
                        }
                    }
                }
            }
            // The write-back of the whole region.
            full.copy_from_slice(&title);
            // (Every other frame with the joining of small gaps.)
            let mut n = Narrowed::default();
            super::narrow(0, REGION, &pools, 100 * (frame % 2), |i, k| used[i][k], &mut n);
            for &(a, b) in &n.sends {
                narrowed[a..b].copy_from_slice(&title[a..b]);
            }
            for (a, b) in now_in_use(&pools, &n.free, |i, k| used[i][k]) {
                narrowed[a..b].copy_from_slice(&title[a..b]);
            }
            for at in 0..REGION {
                let read = match in_pool(at) {
                    Some((i, k)) => used[i][k],
                    None => true,
                };
                if read {
                    assert_eq!(narrowed[at], full[at], "frame {frame}, byte {at}");
                }
            }
        }
    }
}
