//! Card memory for title pages handed out by the page and not by whole grants (`State::by_page`): a page alive holds its
//! own 64 KiB and nothing around it.
//!
//! Free memory lies in blocks of 1 to 32 pages (2 MiB), each at a multiple of its size, two halves joined as soon as both
//! are free. A range gets the smallest block that holds it at the places its pages have in the title's memory, so that it
//! lies in one piece and its large parts are as aligned on the card as in the title, which lets the page table hold them
//! as large pages. Where no such block is left its halves are looked for one by one, down to single pages: a range is
//! refused only where fewer pages are free than it has.

use std::collections::{BTreeMap, BTreeSet};

use super::{Refused, SLAB};
use crate::mem::PAGE;

/// Pages of a slab.
pub(super) const IN_SLAB: u32 = (SLAB / PAGE) as u32;
/// Block sizes: 1, 2, 4 .. 32 pages.
const ORDERS: u32 = 6;
/// Ranges of fewer pages take what small blocks there are, in pieces, before a larger one is cut for them.
const WHOLE_FROM: u64 = 4;

/// A page of the title's and its card memory.
#[derive(Clone, Copy, Debug)]
struct Page {
    /// Pages from the first slab's start.
    memory: u32,
    used: bool,
    /// As the grants' bits of the same names.
    kept: bool,
    old: bool,
    bad: bool,
}

#[derive(Debug, Default)]
pub(super) struct Pages {
    /// Free blocks by size, and free pages by slab.
    free: [BTreeSet<u32>; ORDERS as usize],
    count: Vec<u32>,
    /// By the title's page number.
    pages: BTreeMap<u64, Page>,
    /// The slab being emptied: what is free in it is counted there and handed out to nobody.
    closed: Option<usize>,
}

/// Runs of pages next to each other: first page, pages.
fn joined(pages: impl Iterator<Item = u64>) -> Vec<(u64, u64)> {
    let mut out: Vec<(u64, u64)> = Vec::new();
    for p in pages {
        match out.last_mut() {
            Some((first, n)) if *first + *n == p => *n += 1,
            _ => out.push((p, 1)),
        }
    }
    out
}

fn bytes(runs: Vec<(u64, u64)>) -> Vec<(u64, u64)> {
    runs.into_iter().map(|(first, n)| (first * PAGE, n * PAGE)).collect()
}

fn numbers(at: u64, len: u64) -> std::ops::Range<u64> {
    at / PAGE..(at + len).div_ceil(PAGE)
}

impl Pages {
    // --- Memory ----------------------------------------------------------------------------------------------------

    pub fn add_slab(&mut self, slab: usize) {
        self.count.resize(self.count.len().max(slab + 1), 0);
        self.give(slab as u32 * IN_SLAB, IN_SLAB);
    }

    /// Takes slab `slab`, which is wholly free, out.
    pub fn remove_slab(&mut self, slab: usize) {
        let first = slab as u32 * IN_SLAB;
        let largest = self.free.last_mut().expect("some sizes");
        (first..first + IN_SLAB).step_by(1 << (ORDERS - 1)).for_each(|block| _ = largest.remove(&block));
        self.count[slab] = 0;
        self.closed = self.closed.filter(|&c| c != slab);
    }

    pub fn closed(&self) -> Option<usize> {
        self.closed
    }

    /// Closes the slab of `there` with the most free pages, if none is closed: not one that is wholly free or has a page
    /// that failed a bind, and only if the others have room for its pages and `floor` bytes.
    pub fn close(&mut self, there: impl Iterator<Item = usize>, floor: u64) {
        if self.closed.is_some() {
            return;
        }
        let free = self.free();
        let room = |&(n, _): &(u32, usize)| n < IN_SLAB && free - u64::from(n) >= u64::from(IN_SLAB - n) + floor.div_ceil(PAGE);
        let mut found: Vec<(u32, usize)> = there.map(|k| (self.free_in(k), k)).filter(room).collect();
        if found.is_empty() {
            return;
        }
        let bad: BTreeSet<usize> = self.pages.values().filter(|p| p.bad).map(|p| (p.memory / IN_SLAB) as usize).collect();
        found.retain(|(_, k)| !bad.contains(k));
        let Some(&(_, slab)) = found.iter().max() else { return };
        let first = slab as u32 * IN_SLAB;
        for blocks in &mut self.free {
            blocks.retain(|b| !(first..first + IN_SLAB).contains(b));
        }
        self.closed = Some(slab);
    }

    /// The title's pages in use that lie in the closed slab.
    pub fn in_closed(&self) -> Vec<(u64, u64)> {
        let Some(slab) = self.closed else { return Vec::new() };
        bytes(joined(self.pages.iter().filter(|(_, p)| (p.memory / IN_SLAB) as usize == slab).map(|(&n, _)| n)))
    }

    pub fn free_in(&self, slab: usize) -> u32 {
        self.count.get(slab).copied().unwrap_or(0)
    }

    /// Pages free to be handed out.
    pub fn free(&self) -> u64 {
        self.count.iter().enumerate().filter(|&(k, _)| self.closed != Some(k)).map(|(_, &n)| u64::from(n)).sum()
    }

    /// `n` pages from `first` on are free.
    pub fn give(&mut self, first: u32, n: u32) {
        if n > 0 && self.closed == Some((first / IN_SLAB) as usize) {
            self.count[(first / IN_SLAB) as usize] += n;
            return;
        }
        let (mut at, end) = (first, first + n);
        while at < end {
            let mut order = at.trailing_zeros().min((end - at).ilog2()).min(ORDERS - 1);
            let mut block = at;
            at += 1 << order;
            self.count[(block / IN_SLAB) as usize] += 1 << order;
            while order + 1 < ORDERS && self.free[order as usize].remove(&(block ^ (1 << order))) {
                block &= !(1 << order);
                order += 1;
            }
            self.free[order as usize].insert(block);
        }
    }

    /// A free block of `1 << order` pages, cut from the smallest that holds one; the lowest, so that late slabs empty.
    fn block(&mut self, order: u32) -> Option<u32> {
        let mut size = (order..ORDERS).find(|&k| !self.free[k as usize].is_empty())?;
        let block = self.free[size as usize].pop_first()?;
        while size > order {
            size -= 1;
            self.free[size as usize].insert(block + (1 << size));
        }
        self.count[(block / IN_SLAB) as usize] -= 1 << order;
        Some(block)
    }

    /// Memory for the title's pages `[from, to)`, which lie in the `1 << order` pages at `base`: (page, memory, pages).
    /// There must be enough.
    fn fill(&mut self, base: u64, order: u32, from: u64, to: u64, out: &mut Vec<(u64, u32, u32)>) {
        if from >= to {
            return;
        }
        let size = 1u64 << order;
        if to - from >= WHOLE_FROM.min(size)
            && let Some(block) = self.block(order)
        {
            let (head, n) = ((from - base) as u32, (to - from) as u32);
            self.give(block, head);
            self.give(block + head + n, size as u32 - head - n);
            return out.push((from, block + head, n));
        }
        debug_assert!(order > 0, "fewer free pages than counted");
        if let Some(half) = order.checked_sub(1) {
            let middle = base + (1 << half);
            self.fill(base, half, from, to.min(middle), out);
            self.fill(middle, half, from.max(middle), to, out);
        }
    }

    // --- The title's pages -------------------------------------------------------------------------------------------

    /// Whether `[at, at + len)` has no card memory and could get it with `spare` bytes left.
    pub fn fits(&self, at: u64, len: u64, spare: u64) -> bool {
        self.free() * PAGE >= len + spare && self.pages.range(numbers(at, len)).next().is_none()
    }

    /// Memory for the pages `[at, at + len)`: those that have to be shown, as (page number, memory, pages).
    pub fn place(&mut self, at: u64, len: u64) -> Result<Vec<(u64, u32, u32)>, Refused> {
        let range = numbers(at, len);
        let mut kept = 0;
        for (_, p) in self.pages.range(range.clone()) {
            if p.bad || p.used && !p.kept {
                return Err(Refused::Pages);
            }
            kept += 1;
        }
        if range.end - range.start - kept > self.free() {
            return Err(Refused::Room);
        }
        let bare = joined(range.clone().filter(|n| !self.pages.contains_key(n)));
        // (Kept pages show their memory already.)
        for (_, p) in self.pages.range_mut(range) {
            (p.kept, p.old) = (false, false);
        }
        let largest = 1u64 << (ORDERS - 1);
        let mut out = Vec::new();
        for (first, n) in bare {
            let (mut from, to) = (first, first + n);
            while from < to {
                let end = ((from / largest + 1) * largest).min(to);
                // The smallest block at a multiple of its size with all of the piece in it.
                let order = u64::BITS - (from ^ (end - 1)).leading_zeros();
                self.fill(from >> order << order, order, from, end, &mut out);
                from = end;
            }
        }
        for &(first, memory, n) in &out {
            self.pages.extend((0..n).map(|k| (first + u64::from(k), Page { memory: memory + k, used: true, kept: false, old: false, bad: false })));
        }
        Ok(out)
    }

    /// The pages in `[at, at + len)` are the title's RAM again: the memory to be given back with [`Pages::give`] once the
    /// card is past it, as (memory, pages).
    pub fn unplace(&mut self, at: u64, len: u64) -> Vec<(u32, u32)> {
        let mut out: Vec<(u32, u32)> = Vec::new();
        for n in numbers(at, len) {
            let Some(p) = self.pages.get_mut(&n) else { continue };
            if p.bad {
                (p.used, p.kept, p.old) = (false, false, false);
                continue;
            }
            let memory = p.memory;
            self.pages.remove(&n);
            match out.last_mut() {
                Some((first, n)) if *first + *n == memory && !memory.is_multiple_of(IN_SLAB) => *n += 1,
                _ => out.push((memory, 1)),
            }
        }
        out
    }

    /// Where `at` lies, and the bytes from there, `len` at most, that lie in one piece: slab, offset in it, bytes.
    pub fn memory_at(&self, at: u64, len: u64) -> Option<(usize, u64, u64)> {
        let first = self.pages.get(&(at / PAGE))?.memory;
        let more = self.pages.range(at / PAGE + 1..numbers(at, len).end.max(at / PAGE + 1)).zip(1u32..);
        let n = 1 + more.take_while(|((page, p), k)| **page == at / PAGE + u64::from(*k) && p.memory == first + k && !p.memory.is_multiple_of(IN_SLAB)).count() as u64;
        Some(((first / IN_SLAB) as usize, u64::from(first % IN_SLAB) * PAGE + at % PAGE, (n * PAGE - at % PAGE).min(len)))
    }

    pub fn keep(&mut self, at: u64, len: u64) -> bool {
        let range = numbers(at, len);
        let good = self.pages.range(range.clone()).filter(|(_, p)| p.used && !p.bad).count() as u64;
        if good != range.end - range.start {
            return false;
        }
        for (_, p) in self.pages.range_mut(range) {
            (p.kept, p.old) = (true, false);
        }
        true
    }

    pub fn kept(&self, at: u64, len: u64) -> Vec<(u64, u64)> {
        bytes(joined(self.pages.range(numbers(at, len)).filter(|(_, p)| p.kept).map(|(&n, _)| n)))
    }

    pub fn aged(&mut self, all: bool) -> Vec<(u64, u64)> {
        let due = |(&n, p): (&u64, &mut Page)| {
            let due = p.kept && (all || p.old);
            p.old = p.kept;
            due.then_some(n)
        };
        bytes(joined(self.pages.iter_mut().filter_map(due)))
    }

    /// The pages in `[at, at + len)` (all without a range) keep their memory for good; how many did not before.
    pub fn condemn(&mut self, range: Option<(u64, u64)>) -> u64 {
        let range = range.map_or(0..u64::MAX, |(at, len)| numbers(at, len));
        self.pages.range_mut(range).map(|(_, p)| u64::from(!std::mem::replace(&mut p.bad, true))).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every page is free or lies under one page of the title's, free blocks are apart and joined where both halves are
    /// free, and the counts are right.
    fn sound(p: &Pages, slabs: u32, away: &[(u32, u32)]) {
        let mut owner = vec![0u8; (slabs * IN_SLAB) as usize];
        for (order, blocks) in p.free.iter().enumerate() {
            for &b in blocks {
                assert!(b.is_multiple_of(1 << order));
                assert!(order + 1 == ORDERS as usize || !blocks.contains(&(b ^ (1 << order))), "two free halves at {b}");
                (b..b + (1 << order)).for_each(|k| owner[k as usize] += 1);
            }
        }
        let free: Vec<u32> = owner.chunks(IN_SLAB as usize).map(|s| s.iter().map(|&n| u32::from(n)).sum()).collect();
        assert_eq!(free, p.count);
        p.pages.values().for_each(|p| owner[p.memory as usize] += 1);
        away.iter().for_each(|&(first, n)| (first..first + n).for_each(|k| owner[k as usize] += 1));
        assert!(owner.iter().all(|&n| n == 1));
    }

    fn with(slabs: usize) -> Pages {
        let mut p = Pages::default();
        (0..slabs).for_each(|k| p.add_slab(k));
        p
    }

    #[test]
    fn a_range_lies_in_one_piece_as_aligned_as_in_the_title() {
        let mut p = with(1);
        // 22 pages, the first at an odd place.
        let got = p.place(33 * PAGE, 22 * PAGE).unwrap();
        assert!(matches!(got[..], [(33, m, 22)] if m % 32 == 1), "{got:?}");
        assert_eq!(p.free(), 234, "what is around it stays free");
        // Another of one page is put into what is left over and cuts no larger block.
        let one = p.place(PAGE, PAGE).unwrap();
        assert_eq!(one[0].1 / 32, got[0].1 / 32);
        assert_eq!(p.free[5].len(), 7);
        // Across two 2 MiB of the title's: two pieces.
        assert_eq!(p.place(90 * PAGE, 12 * PAGE).unwrap().len(), 2);
        assert_eq!(p.place(90 * PAGE, PAGE), Err(Refused::Pages));
        sound(&p, 1, &[]);
    }

    #[test]
    fn it_is_refused_only_where_too_few_pages_are_free() {
        let mut p = with(1);
        p.place(0, SLAB).unwrap();
        assert_eq!(p.place(SLAB, PAGE), Err(Refused::Room));
        // Every other page comes back.
        for k in (0..256).step_by(2) {
            for (first, n) in p.unplace(k * PAGE, PAGE) {
                p.give(first, n);
            }
        }
        assert_eq!((p.free(), p.free[0].len()), (128, 128));
        assert!(!p.fits(SLAB, 128 * PAGE, PAGE) && p.fits(SLAB, 128 * PAGE, 0));
        assert_eq!(p.place(SLAB, 129 * PAGE), Err(Refused::Room));
        sound(&p, 1, &[]);
        assert_eq!(p.place(SLAB, 128 * PAGE).unwrap().len(), 128, "in single pages, but all of it");
        assert_eq!(p.free(), 0);
        // All of it back: whole again.
        for (first, n) in p.unplace(0, 2 * SLAB) {
            p.give(first, n);
        }
        assert_eq!((p.free(), p.free[5].len()), (256, 8));
        sound(&p, 1, &[]);
    }

    #[test]
    fn large_runs_first_single_pages_last() {
        let mut p = with(1);
        p.place(0, SLAB).unwrap();
        // Free: one run of 256 KiB, and single pages before and after it.
        for (at, n) in [(1, 1), (3, 1), (64, 4), (101, 1), (103, 1)] {
            let back = p.unplace(at * PAGE, n * PAGE);
            back.into_iter().for_each(|(first, n)| p.give(first, n));
        }
        let mut got = p.place(SLAB, 8 * PAGE).unwrap();
        got.sort_by_key(|g| std::cmp::Reverse(g.2));
        assert_eq!(got.iter().map(|g| g.2).collect::<Vec<_>>(), [4, 1, 1, 1, 1]);
        assert_eq!(p.free(), 0);
    }

    #[test]
    fn where_bytes_lie_and_for_how_long() {
        let mut p = with(2);
        p.place(0, SLAB - 2 * PAGE).unwrap();
        p.place(SLAB, 4 * PAGE).unwrap();
        let (slab, offset, n) = p.memory_at(5 * PAGE + 100, 3 * PAGE).unwrap();
        assert_eq!((slab, offset, n), (0, 5 * PAGE + 100, 3 * PAGE));
        assert_eq!(p.memory_at(SLAB + 8, 4).map(|m| m.2), Some(4));
        assert!(p.memory_at(SLAB - PAGE, 4).is_none());
        // Never across two slabs, also where they meet.
        let mut p = with(2);
        p.place(0, 2 * SLAB).unwrap();
        assert_eq!(p.memory_at(SLAB - PAGE, 3 * PAGE), Some((0, SLAB - PAGE, PAGE)));
        assert!(p.unplace(SLAB - PAGE, 2 * PAGE).len() == 2);
    }

    /// Thousands of ranges placed, kept and given back in any order, some of them resting.
    #[test]
    fn nothing_is_lost_or_given_twice() {
        let mut p = with(8);
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut dice = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let (mut live, mut away): (Vec<(u64, u64)>, Vec<(u32, u32)>) = Default::default();
        let mut refused = 0;
        for step in 0..20_000 {
            match dice(10) {
                0..5 => {
                    let most = if dice(8) == 0 { 100 } else { 24 };
                    let (at, len) = (dice(1 << 16) * PAGE, (1 + dice(most)) * PAGE);
                    let free = p.free() * PAGE;
                    let apart = live.iter().all(|&(a, n)| at + len <= a || a + n <= at);
                    match p.place(at, len) {
                        Ok(got) => {
                            assert!(apart && free >= len);
                            assert_eq!(got.iter().map(|g| u64::from(g.2) * PAGE).sum::<u64>(), len);
                            live.push((at, len));
                        }
                        Err(Refused::Room) => {
                            assert!(free < len);
                            refused += 1;
                        }
                        Err(_) => assert!(!apart),
                    }
                }
                5..8 if !live.is_empty() => {
                    let (at, len) = live.swap_remove(dice(live.len() as u64) as usize);
                    away.extend(p.unplace(at, len));
                }
                _ => away.drain(..).for_each(|(first, n)| p.give(first, n)),
            }
            if step % 500 == 0 {
                sound(&p, 8, &away);
            }
        }
        assert!(refused > 100, "{refused} refused");
        live.into_iter().for_each(|(at, len)| away.extend(p.unplace(at, len)));
        away.into_iter().for_each(|(first, n)| p.give(first, n));
        assert_eq!(p.free[5].len(), 64, "whole again");
        sound(&p, 8, &[]);
    }
}
