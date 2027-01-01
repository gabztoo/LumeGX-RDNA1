//! What lies under the committed pages of a reservation: records by address, cut where a change ends inside one. No
//! Vulkan calls here.

use ash::vk;
use std::collections::BTreeMap;
use std::sync::Arc;

/// A piece of VRAM handed out from a block, with the block's memory and buffer.
#[derive(Clone, Copy, Debug)]
pub(super) struct VramRange {
    pub block: usize,
    pub mem: vk::DeviceMemory,
    pub buf: vk::Buffer,
    pub offset: u64,
    pub len: u64,
}

/// `len` committed bytes, inside one buffer.
pub(super) struct Commit<M> {
    pub len: u64,
    /// The title's RAM pages under it: the import, and where in it they begin.
    pub ram: Option<(Arc<M>, u64)>,
    /// The card memory the card sees there, if not the RAM.
    pub card: Option<VramRange>,
}

impl<M> Commit<M> {
    /// Cuts it after `n` bytes; the rest.
    fn split_off(&mut self, n: u64) -> Commit<M> {
        let rest = Commit {
            len: self.len - n,
            ram: self.ram.as_ref().map(|(m, at)| (m.clone(), at + n)),
            card: self.card.map(|v| VramRange { offset: v.offset + n, len: v.len - n, ..v }),
        };
        self.len = n;
        if let Some(v) = &mut self.card {
            v.len = n;
        }
        rest
    }
}

/// Records by the title address they begin at, apart from each other.
pub(super) struct Commits<M>(BTreeMap<u64, Commit<M>>);

impl<M> Commits<M> {
    pub fn new() -> Self {
        Commits(BTreeMap::new())
    }

    /// Whether any byte of `[from, to)` is committed.
    pub fn any(&self, from: u64, to: u64) -> bool {
        self.0.range(..to).next_back().is_some_and(|(&s, c)| s + c.len > from)
    }

    /// The records with a byte in `[from, to)`, last first: where they start, and which part of them lies in it.
    pub fn within(&self, from: u64, to: u64) -> impl Iterator<Item = (u64, &Commit<M>, u64, u64)> {
        self.0.range(..to).rev().take_while(move |(s, c)| *s + c.len > from).map(move |(&s, c)| (s, c, s.max(from), (s + c.len).min(to)))
    }

    /// Whether all of `[from, to)` is committed.
    pub fn hold(&self, from: u64, to: u64) -> bool {
        self.within(from, to).map(|(_, _, a, b)| b - a).sum::<u64>() == to - from
    }

    pub fn put(&mut self, records: Vec<(u64, Commit<M>)>) {
        self.0.extend(records);
    }

    /// Takes out what lies in `[from, to)`, and leaves what lies around it.
    pub fn take(&mut self, from: u64, to: u64) -> Vec<(u64, Commit<M>)> {
        self.cut(from);
        self.cut(to);
        let starts: Vec<u64> = self.0.range(from..to).map(|(&s, _)| s).collect();
        starts.into_iter().filter_map(|s| self.0.remove_entry(&s)).collect()
    }

    fn cut(&mut self, at: u64) {
        let Some((&s, c)) = self.0.range_mut(..at).next_back() else { return };
        if s + c.len > at {
            let rest = c.split_off(at - s);
            self.0.insert(at, rest);
        }
    }
}

/// `records`, in order, as runs without a gap (start, length).
pub(super) fn runs<M>(records: &[(u64, Commit<M>)]) -> Vec<(u64, u64)> {
    let mut out: Vec<(u64, u64)> = Vec::new();
    for (s, c) in records {
        match out.last_mut() {
            Some((from, len)) if *from + *len == *s => *len += c.len,
            _ => out.push((*s, c.len)),
        }
    }
    out
}

/// The parts of `ranges` (start, length) outside `held`; both in order and apart from each other.
pub(super) fn without(ranges: &[(u64, u64)], held: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    let mut held = held.iter().peekable();
    for &(mut at, n) in ranges {
        let end = at + n;
        while let Some(&&(s, m)) = held.peek().filter(|(s, _)| *s < end) {
            if s > at {
                out.push((at, s - at));
            }
            at = at.max(s + m);
            if s + m > end {
                break; // it reaches into the next one
            }
            held.next();
        }
        if at < end {
            out.push((at, end - at));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_held_is_left_out() {
        assert_eq!(without(&[(0, 10), (20, 10)], &[]), [(0, 10), (20, 10)]);
        assert_eq!(without(&[(0, 10), (20, 10)], &[(0, 3), (5, 1), (8, 14), (29, 5)]), [(3, 2), (6, 2), (22, 7)]);
        assert_eq!(without(&[(10, 10)], &[(0, 5), (12, 8), (30, 1)]), [(10, 2)]);
        assert!(without(&[(10, 10), (20, 5)], &[(0, 40)]).is_empty() && without(&[], &[(0, 1)]).is_empty());
    }

    fn record(len: u64, card_at: Option<u64>) -> Commit<()> {
        let card = card_at.map(|offset| VramRange { block: 0, mem: vk::DeviceMemory::null(), buf: vk::Buffer::null(), offset, len });
        Commit { len, ram: Some((Arc::new(()), 0)), card }
    }

    fn seen(r: &[(u64, Commit<()>)]) -> Vec<(u64, u64, u64, Option<(u64, u64)>)> {
        r.iter().map(|(s, c)| (*s, c.len, c.ram.as_ref().unwrap().1, c.card.map(|v| (v.offset, v.len)))).collect()
    }

    /// A range out of the middle: both ends stay, each with its own place in the memory they share.
    #[test]
    fn a_range_is_cut_out_and_the_ends_stay() {
        let mut c = Commits::new();
        c.put(vec![(100, record(50, Some(1000))), (150, record(50, None)), (300, record(10, None))]);
        assert_eq!(seen(&c.take(120, 160)), [(120, 30, 20, Some((1020, 30))), (150, 10, 0, None)]);
        assert!(!c.any(120, 160) && c.any(119, 120) && c.any(160, 161) && !c.any(200, 300) && !c.any(310, 400));
        let left = c.take(0, 1000);
        assert_eq!(seen(&left), [(100, 20, 0, Some((1000, 20))), (160, 40, 10, None), (300, 10, 0, None)]);
        assert!(!c.any(0, 1000) && c.take(0, 1000).is_empty());
    }

    #[test]
    fn records_are_found_by_the_part_asked_for() {
        let mut c = Commits::new();
        c.put(vec![(0, record(10, None)), (10, record(10, None)), (30, record(10, None))]);
        let parts = |a, b| c.within(a, b).map(|(s, _, from, to)| (s, from, to)).collect::<Vec<_>>();
        assert_eq!(parts(5, 35), [(30, 30, 35), (10, 10, 20), (0, 5, 10)]);
        assert_eq!(parts(12, 13), [(10, 12, 13)]);
        assert!(parts(20, 30).is_empty());
        assert!(c.hold(0, 20) && c.hold(5, 15) && !c.hold(5, 21) && !c.hold(25, 35) && !c.hold(20, 30));
    }

    /// The memory of a record cut in three goes with the last part of it.
    #[test]
    fn shared_memory_goes_with_the_last_part() {
        let mut c = Commits::new();
        let memory = Arc::new(());
        c.put(vec![(0, Commit { len: 30, ram: Some((memory.clone(), 0)), card: None })]);
        drop(c.take(10, 20));
        assert_eq!(Arc::strong_count(&memory), 3);
        drop(c.take(0, 10));
        drop(c.take(20, 30));
        assert_eq!(Arc::strong_count(&memory), 1);
    }

    #[test]
    fn records_make_runs() {
        let mut c = Commits::new();
        c.put(vec![(0, record(10, None)), (10, record(5, None)), (20, record(1, None))]);
        assert_eq!(runs(&c.take(0, 100)), [(0, 15), (20, 1)]);
    }
}
