//! With the check (`LARP_HEAP_CHECK=1`, diagnostics builds only): the records of the title's pools
//! whose bytes differ when a list that binds them is submitted, each followed on its own.
//!
//! With `LARP_FED_POOL_NARROW` a record that was in use at a write-back and is given back before the
//! next is not sent again. Title memory then holds the free-list link over its first dword, the card
//! the record's own bytes: a difference no later send covers, and no fault. A record that differs
//! otherwise and is never covered is what the check looks for. So at a submission each differing
//! record is one of:
//! - **by its link alone**: free now, all differing bytes in the first dword, and that dword a link
//!   (17 bits) in title memory. Counted.
//! - **another**: followed until one announcement covers all its differing bytes, or
//!   [`super::FOLLOW_FLIPS`] flips have passed. Those never covered are counted by whether the record
//!   is free by then, and the first few are said with the list that read them.
//!
//! In doubt a record is another: a link the bind spans only in part is not taken for one.
//! Records left out and still free are in `super::IN_FREE` and do not come here. The pool of 48-byte
//! records is not in the title's table of pools, so its bytes are in no record here.

use std::collections::BTreeMap;

use super::poolnarrow::Pool;
use super::{Asker, FOLLOW_FLIPS, Sent, program_words, queue_words};

/// A free record's link is an index of this many bits, the rest 0.
const LINK_BITS: u32 = 17;
const LINK: usize = 4;
/// Records followed at once, at most; more are counted.
const MOST: usize = 4096;
/// Never covered records said in full: between two reports, and since the start.
const SAID_BETWEEN: usize = 8;
const SAID_MOST: usize = 64;
const SAMPLE: usize = 16;

/// A record that holds an address: its pool's place in the title's table, its number, its bytes
/// `[from, to)` and the address of its byte in the pool's map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Record {
    pool: usize,
    index: usize,
    from: usize,
    to: usize,
    used: usize,
}

impl Record {
    fn in_use(&self) -> bool {
        // SAFETY: a byte of a title pool's map, kept for the run (`Records::pools`).
        unsafe { (self.used as *const u8).read_volatile() & 1 != 0 }
    }
}

/// A record's differing bytes in one bind: the first, one past the last, how many.
#[derive(Clone, Copy, Debug)]
pub(super) struct Differs {
    record: Record,
    first: usize,
    end: usize,
    bytes: u32,
    in_use: bool,
    link: bool,
}

struct Followed {
    d: Differs,
    /// The first list that read it, and the binds that spanned it since.
    asker: Asker,
    sent: Sent,
    late: u64,
    frame: u64,
    binds: u32,
    flip: u64,
    went: Vec<u8>,
    now: Vec<u8>,
}

/// Since the last report: binds of records differing by their link alone; other records followed;
/// covered; never covered and free by then; never covered and in use; not followed.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) struct Counts {
    pub link: u64,
    pub others: u64,
    pub covered: u64,
    pub freed: u64,
    pub in_use: u64,
    pub unfollowed: u64,
}

pub(super) struct Records {
    /// The title's pools by address: place in its table, the pool, its map.
    pools: Vec<(usize, Pool, usize)>,
    /// By the first differing byte.
    followed: BTreeMap<usize, Followed>,
    counts: Counts,
    said: (usize, usize),
}

impl Records {
    pub(super) const fn new() -> Records {
        Records {
            pools: Vec::new(),
            followed: BTreeMap::new(),
            counts: Counts { link: 0, others: 0, covered: 0, freed: 0, in_use: 0, unfollowed: 0 },
            said: (0, 0),
        }
    }

    /// The title's pools with the address of each one's map (a byte a record, kept for the run).
    pub(super) fn pools(&mut self, pools: &[(Pool, usize)]) {
        self.pools = pools.iter().enumerate().filter(|(_, (p, _))| p.stride > 0).map(|(i, &(p, map))| (i, p, map)).collect();
        self.pools.sort_unstable_by_key(|(_, p, _)| p.records);
    }

    fn record(&self, at: usize) -> Option<Record> {
        let i = self.pools.partition_point(|(_, p, _)| p.records <= at).checked_sub(1)?;
        let (pool, p, map) = self.pools[i];
        let index = (at - p.records) / p.stride;
        let from = p.records + index * p.stride;
        (index < p.count).then_some(Record { pool, index, from, to: from + p.stride, used: map + index })
    }

    /// The byte at `at` differs: put to its record's in `found`. Addresses come in rising order.
    pub(super) fn differs(&self, at: usize, found: &mut Vec<Differs>) {
        if let Some(d) = found.last_mut()
            && (d.record.from..d.record.to).contains(&at)
        {
            d.end = at + 1;
            d.bytes += 1;
        } else if let Some(record) = self.record(at) {
            found.push(Differs { record, first: at, end: at + 1, bytes: 1, in_use: true, link: false });
        }
    }

    /// The bind's differing records are all in `found`: which differ by their link alone. `now` is
    /// title memory from `a`, as it was compared.
    pub(super) fn tell(found: &mut [Differs], a: usize, now: &[u8]) {
        for d in found {
            d.in_use = d.record.in_use();
            let link = d.record.from.checked_sub(a).and_then(|i| now.get(i..i + LINK)).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
            d.link = !d.in_use && d.end <= d.record.from + LINK && link.is_some_and(|l| l >> LINK_BITS == 0);
        }
    }

    /// Whether the byte at `at` is of a record in `found` that differs by its link alone.
    pub(super) fn by_link(found: &[Differs], at: usize) -> bool {
        found.iter().any(|d| d.link && (d.record.from..d.record.to).contains(&at))
    }

    /// The bind's differing records, told ([`Records::tell`]), at the submission `sent` of its list.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn submitted(&mut self, found: &[Differs], a: usize, now: &[u8], went: &[u8], asker: Asker, sent: Sent, late: u64, frame: u64, flip: u64) {
        for &d in found {
            if d.link {
                self.counts.link += 1;
                continue;
            }
            if let Some(f) = self.followed.get_mut(&d.first) {
                f.binds += 1;
                continue;
            }
            if self.followed.len() >= MOST {
                self.counts.unfollowed += 1;
                continue;
            }
            self.counts.others += 1;
            let part = d.first - a..(d.first - a + SAMPLE).min(now.len()).min(d.record.to - a);
            let (went, now) = (went[part.clone()].to_vec(), now[part].to_vec());
            self.followed.insert(d.first, Followed { d, asker, sent, late, frame, binds: 1, flip, went, now });
        }
    }

    /// An announcement of `[from, to)` was queued.
    pub(super) fn covered(&mut self, from: usize, to: usize) {
        if self.followed.is_empty() || from >= to {
            return;
        }
        let done: Vec<usize> = self.followed.range(from..to).filter(|(_, f)| f.d.end <= to).map(|(&at, _)| at).collect();
        self.counts.covered += done.len() as u64;
        for at in done {
            self.followed.remove(&at);
        }
    }

    /// Flip `flips`: the records followed far enough are settled; the lines of the first few.
    pub(super) fn flipped(&mut self, flips: u64) -> Vec<String> {
        let mut lines = Vec::new();
        let Records { followed, counts, said, .. } = self;
        followed.retain(|_, f| {
            if flips < f.flip + FOLLOW_FLIPS {
                return true;
            }
            let in_use = f.d.record.in_use();
            *(if in_use { &mut counts.in_use } else { &mut counts.freed }) += 1;
            if said.0 < SAID_BETWEEN && said.1 < SAID_MOST {
                *said = (said.0 + 1, said.1 + 1);
                lines.push(f.line(in_use));
            }
            false
        });
        lines
    }

    /// The counts since the last report.
    pub(super) fn report(&mut self) -> Counts {
        self.said.0 = 0;
        std::mem::take(&mut self.counts)
    }
}

impl Followed {
    fn line(&self, in_use: bool) -> String {
        let (d, r) = (&self.d, &self.d.record);
        let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let word = |used| if used { "in use" } else { "free" };
        format!(
            "the fed graphics heap: a list read a title record that differs by more than a free record's link, and no send \
             covered it in {FOLLOW_FLIPS} flips: record {} of the title's pool {} ({:#x} bytes at {:#x}), {} bytes from +{:#x} to \
             +{:#x}; at +{:#x}: went up {}, there at the submission {}; first read by a {} of {}, submission {} to the {} \
             queue{} (frame {}, {} flips after its binds were recorded), {} binds span it; the record was {} at the \
             submission and is {} now",
            r.index,
            r.pool,
            r.to - r.from,
            r.from,
            d.bytes,
            d.first - r.from,
            d.end - r.from,
            d.first - r.from,
            hex(&self.went),
            hex(&self.now),
            self.asker.0,
            program_words(self.asker.1),
            self.sent.number,
            queue_words(self.sent.queue),
            if self.sent.held { ", a part held behind a wait and released" } else { "" },
            self.frame,
            self.late,
            self.binds,
            word(d.in_use),
            word(in_use),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: usize = 0x1000;
    const STRIDE: usize = 32;

    /// One pool of four records at [`BASE`], and its map.
    fn pool(map: &[u8; 4]) -> Records {
        let mut r = Records::new();
        r.pools(&[(Pool { records: BASE, stride: STRIDE, count: 4 }, map.as_ptr() as usize)]);
        r
    }

    /// A bind of the whole pool at flip `flip`.
    fn submit(r: &mut Records, went: &[u8], now: &[u8], flip: u64) -> Vec<Differs> {
        let mut found = Vec::new();
        for i in (0..now.len()).filter(|&i| now[i] != went[i]) {
            r.differs(BASE + i, &mut found);
        }
        Records::tell(&mut found, BASE, now);
        let sent = Sent { queue: usize::MAX, held: false, number: 7, recorded: 0 };
        r.submitted(&found, BASE, now, went, ("table SRV", None), sent, 0, 1, flip);
        found
    }

    #[test]
    fn a_freed_record_that_differs_by_its_link_alone_is_told_apart() {
        let map = [1u8, 0, 1, 1];
        let mut r = pool(&map);
        let went = [9u8; 4 * STRIDE];
        let mut now = went;
        now[STRIDE..STRIDE + 4].copy_from_slice(&0x1_0010u32.to_le_bytes());
        let found = submit(&mut r, &went, &now, 0);
        assert!(Records::by_link(&found, BASE + STRIDE) && !Records::by_link(&found, BASE));
        assert!(r.flipped(FOLLOW_FLIPS).is_empty());
        assert_eq!(r.report(), Counts { link: 1, ..Default::default() });
    }

    #[test]
    fn what_only_looks_like_a_link_is_another() {
        // The same bytes in a record in use; a free one with a byte more; a free one whose first
        // dword is no index.
        for (used, more, link) in [(1u8, false, 0x10u32), (0, true, 0x10), (0, false, 0x3F80_0000)] {
            let map = [1, used, 1, 1];
            let mut r = pool(&map);
            let went = [9u8; 4 * STRIDE];
            let mut now = went;
            now[STRIDE..STRIDE + 4].copy_from_slice(&link.to_le_bytes());
            now[STRIDE + 20] = if more { 1 } else { 9 };
            submit(&mut r, &went, &now, 0);
            assert_eq!(r.flipped(FOLLOW_FLIPS).len(), 1, "{used} {more} {link:#x}");
            let c = r.report();
            assert_eq!((c.link, c.others, c.freed, c.in_use), (0, 1, u64::from(used == 0), u64::from(used == 1)));
        }
    }

    #[test]
    fn a_link_the_bind_spans_in_part_is_another() {
        let map = [0u8; 4];
        let r = pool(&map);
        let mut found = Vec::new();
        r.differs(BASE + 2, &mut found);
        Records::tell(&mut found, BASE + 2, &[0; 8]);
        assert!(!found[0].link);
    }

    #[test]
    fn a_later_send_covers_a_record_only_with_all_its_differing_bytes() {
        let map = [1u8; 4];
        let mut r = pool(&map);
        let went = [0u8; 4 * STRIDE];
        let mut now = went;
        (now[STRIDE + 8], now[STRIDE + 24], now[3 * STRIDE]) = (1, 1, 1);
        submit(&mut r, &went, &now, 5);
        r.covered(BASE, BASE + STRIDE + 24);
        assert!(r.flipped(5 + FOLLOW_FLIPS - 1).is_empty(), "too early to settle");
        r.covered(BASE + STRIDE, BASE + 2 * STRIDE);
        let lines = r.flipped(5 + FOLLOW_FLIPS);
        assert_eq!(r.report(), Counts { others: 2, covered: 1, in_use: 1, ..Default::default() });
        assert!(lines.len() == 1 && lines[0].contains("record 3 of the title's pool 0") && lines[0].contains("submission 7"), "{lines:?}");
    }

    #[test]
    fn a_record_many_binds_span_is_one_and_only_the_first_few_are_said() {
        let map = [1u8; 4];
        let mut r = pool(&map);
        let went = [0u8; 4 * STRIDE];
        let now = [1u8; 4 * STRIDE];
        let mut said = 0;
        for n in 0..40 {
            submit(&mut r, &went, &now, 10 * n);
            submit(&mut r, &went, &now, 10 * n);
            let lines = r.flipped(10 * n + FOLLOW_FLIPS);
            assert!(lines.iter().all(|l| l.contains("2 binds span it")));
            said += lines.len();
            if n == 9 {
                assert_eq!(said, SAID_BETWEEN);
            }
            if n >= 9 {
                assert_eq!(r.report().others % 4, 0);
            }
        }
        assert_eq!(said, SAID_MOST);
    }

    #[test]
    fn bytes_outside_the_pools_are_in_no_record() {
        let map = [1u8; 4];
        let r = pool(&map);
        let mut found = Vec::new();
        for at in [BASE - 1, BASE + 4 * STRIDE] {
            r.differs(at, &mut found);
        }
        assert!(found.is_empty());
        r.differs(BASE + 4 * STRIDE - 1, &mut found);
        assert_eq!(found[0].record.index, 3);
    }
}
