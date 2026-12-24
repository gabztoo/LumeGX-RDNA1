//! The bytes small copies were asked for beside what they take on the card, for the memory line
//! (`crate::hostmem`): D3D12 places a buffer on 64 KiB, so a copy of 3 KB takes 64.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Copies of buffer objects (`crate::uppack`), copies the card writes
/// (`crate::ownedslab`), and the lists' budgets on the card (`crate::budgets`).
#[derive(Clone, Copy)]
pub(crate) enum Of {
    Uploaded = 0,
    Written = 1,
    Budgets = 2,
}

const NAMES: [&str; 3] = ["uploaded, packed", "written by the card, in shared heaps", "indirect budgets"];
/// The classes' ends, in bytes; the last class has none.
const ENDS: [u64; 5] = [256, 4 << 10, 16 << 10, 32 << 10, 64 << 10];

/// Of one kind: by class the copies alive and their bytes, then those made since the start.
struct Row {
    alive: [[AtomicU64; 2]; ENDS.len() + 1],
    made: AtomicU64,
    taken: AtomicU64,
}

static ROWS: [Row; 3] = [const {
    Row { alive: [const { [const { AtomicU64::new(0) }; 2] }; ENDS.len() + 1], made: AtomicU64::new(0), taken: AtomicU64::new(0) }
}; 3];

fn class(bytes: u64) -> usize {
    ENDS.iter().position(|&end| bytes <= end).unwrap_or(ENDS.len())
}

/// A copy's share of the counts, until it is dropped.
pub(crate) struct Counted {
    of: Of,
    bytes: u64,
    taken: u64,
}

/// A copy of `bytes` that takes `taken` on the card.
pub(crate) fn count(of: Of, bytes: u64, taken: u64) -> Counted {
    let row = &ROWS[of as usize];
    let [n, b] = &row.alive[class(bytes)];
    n.fetch_add(1, Relaxed);
    b.fetch_add(bytes, Relaxed);
    row.made.fetch_add(1, Relaxed);
    row.taken.fetch_add(taken, Relaxed);
    Counted { of, bytes, taken }
}

impl Drop for Counted {
    fn drop(&mut self) {
        let row = &ROWS[self.of as usize];
        let [n, b] = &row.alive[class(self.bytes)];
        n.fetch_sub(1, Relaxed);
        b.fetch_sub(self.bytes, Relaxed);
        row.taken.fetch_sub(self.taken, Relaxed);
    }
}

pub(crate) fn line() -> String {
    let kinds = NAMES.iter().zip(&ROWS).map(|(name, row)| {
        let alive: Vec<[u64; 2]> = row.alive.iter().map(|c| c.each_ref().map(|v| v.load(Relaxed))).collect();
        let classes = alive
            .iter()
            .enumerate()
            .filter(|(_, c)| c[0] != 0)
            .map(|(i, c)| match ENDS.get(i) {
                Some(end) => format!("to {end} bytes {} of {} KB", c[0], c[1] >> 10),
                None => format!("larger {} of {} KB", c[0], c[1] >> 10),
            })
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "{name}: {} alive ({} made), asked for {} KB, take {} KB [{classes}]",
            alive.iter().map(|c| c[0]).sum::<u64>(),
            row.made.load(Relaxed),
            alive.iter().map(|c| c[1]).sum::<u64>() >> 10,
            row.taken.load(Relaxed) >> 10,
        )
    });
    kinds.collect::<Vec<_>>().join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_counts_in_its_class_until_it_goes() {
        assert_eq!([class(1), class(256), class(257), class(65536), class(65537)], [0, 0, 1, 4, 5]);
        let row = &ROWS[Of::Budgets as usize];
        let before = row.made.load(Relaxed);
        let one = count(Of::Budgets, 48, 1 << 16);
        assert!(row.taken.load(Relaxed) >= 1 << 16 && line().contains("indirect budgets"));
        drop(one);
        assert_eq!(row.made.load(Relaxed), before + 1);
    }
}
