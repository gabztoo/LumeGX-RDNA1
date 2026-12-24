//! What changed the card's address space last, for the report of a lost card.
//!
//! A page fault in command memory that is still alive names neither a cause nor a culprit: the
//! report says then what was mapped, made and let go in the moments before. A ring for each kind,
//! so that no frequent one pushes a rare one out. A note takes no lock, builds no text and
//! allocates nothing: it may be taken with any lock held and in any drop. The report ([`lines`])
//! waits for nobody either.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering, fence};

/// The kinds, with what the report calls each and what its number counts.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(usize)]
pub(crate) enum Kind {
    HeapMade,
    HeapGone,
    TextureHeapMade,
    TextureHeapBegun,
    TextureHeapGone,
    CopyHeapMade,
    AllocatorMade,
    AllocatorGone,
    BufferMade,
    TextureMade,
    TilesNew,
    TilesMapped,
    TilesTaken,
    Evicted,
    Resident,
}

const KINDS: usize = Kind::Resident as usize + 1;
const NAMES: [(&str, &str); KINDS] = [
    ("heap of buffers made", "KB"),
    ("heap of buffers let go", "KB"),
    ("heap of textures made ahead", "KB"),
    ("heap of textures begun", "KB in it"),
    ("heap of textures let go", ""),
    ("heap of uploaded copies made", "KB"),
    ("command allocator made", ""),
    ("command allocator let go", ""),
    ("buffer made on its own", "KB"),
    ("texture made on its own", "KB"),
    ("tiles of new buffers set", "ranges"),
    ("tiles mapped", "ranges"),
    ("tiles taken away", "ranges"),
    ("evicted", "KB"),
    ("made resident", "KB"),
];

/// The notes kept of each kind.
const KEPT: usize = 32;
/// The most characters of a line: the record of a crash cuts longer ones (`crate::lastword`).
const LINE: usize = 1_400;

struct Slot {
    /// The note's number, from 1; 0 while it is written.
    number: AtomicU64,
    at: AtomicU64,
    thread: AtomicU32,
    amount: AtomicU64,
}

struct Ring {
    noted: AtomicU64,
    slots: [Slot; KEPT],
}

impl Ring {
    const fn new() -> Self {
        Self {
            noted: AtomicU64::new(0),
            slots: [const {
                Slot { number: AtomicU64::new(0), at: AtomicU64::new(0), thread: AtomicU32::new(0), amount: AtomicU64::new(0) }
            }; KEPT],
        }
    }

    fn note(&self, at: u64, thread: u32, amount: u64) {
        let n = self.noted.fetch_add(1, Ordering::Relaxed);
        let slot = &self.slots[n as usize % KEPT];
        slot.number.store(0, Ordering::Relaxed);
        fence(Ordering::Release);
        slot.at.store(at, Ordering::Relaxed);
        slot.thread.store(thread, Ordering::Relaxed);
        slot.amount.store(amount, Ordering::Relaxed);
        slot.number.store(n + 1, Ordering::Release);
    }

    /// The notes that stand whole: when, by which thread, how much. One being written is left out.
    fn read(&self) -> impl Iterator<Item = (u64, u32, u64)> + '_ {
        self.slots.iter().filter_map(|s| {
            let number = s.number.load(Ordering::Acquire);
            let note = (s.at.load(Ordering::Relaxed), s.thread.load(Ordering::Relaxed), s.amount.load(Ordering::Relaxed));
            fence(Ordering::Acquire);
            (number != 0 && s.number.load(Ordering::Relaxed) == number).then_some(note)
        })
    }
}

struct Changes([Ring; KINDS]);

static CHANGES: Changes = Changes([const { Ring::new() }; KINDS]);

/// `kind` was done now; `amount`: how much, in the unit of [`NAMES`]. Once a call to the system,
/// not once a tile or heap in it.
pub(crate) fn note(kind: Kind, amount: u64) {
    CHANGES.0[kind as usize].note(crate::host::now_us(), crate::host::thread_id(), amount);
}

/// The notes for the report of a lost card, each with its time before now, newest last, several to
/// a line; then how many of each kind there were in the run.
pub(crate) fn lines() -> Vec<String> {
    CHANGES.lines(crate::host::now_us())
}

impl Changes {
    fn lines(&self, now: u64) -> Vec<String> {
        let mut notes: Vec<_> = (0..KINDS).flat_map(|k| self.0[k].read().map(move |n| (n, k))).collect();
        notes.sort_unstable();
        let mut lines = Vec::new();
        let mut line = String::new();
        for ((at, thread, amount), k) in notes {
            let (name, unit) = NAMES[k];
            let ms = now.saturating_sub(at) as f64 / 1000.0;
            let much = if unit.is_empty() { String::new() } else { format!(", {amount} {unit}") };
            let said = format!("{ms:.1} ms before: {name}{much} (thread {thread})");
            if line.len() + said.len() + 2 > LINE {
                lines.push(std::mem::take(&mut line));
            }
            line.push_str(if line.is_empty() { "changes of the card's memory, newest last: " } else { "; " });
            line.push_str(&said);
        }
        if !line.is_empty() {
            lines.push(line);
        }
        let all: Vec<_> = (0..KINDS)
            .map(|k| (NAMES[k].0, self.0[k].noted.load(Ordering::Relaxed)))
            .filter(|&(_, n)| n > 0)
            .map(|(name, n)| format!("{name} {n}"))
            .collect();
        lines.push(format!("changes of the card's memory since the start: {}", all.join(", ")));
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frequent_kind_pushes_no_rare_one_out_and_the_newest_is_last() {
        let changes = Changes([const { Ring::new() }; KINDS]);
        changes.0[Kind::HeapGone as usize].note(1_000, 7, 32_768);
        for at in 0..5_000 {
            changes.0[Kind::TilesMapped as usize].note(2_000 + at, 8, 3);
        }
        let lines = changes.lines(10_000);
        assert!(lines[0].contains("newest last: 9.0 ms before: heap of buffers let go, 32768 KB (thread 7); "), "{}", lines[0]);
        let last = &lines[lines.len() - 2];
        assert!(last.ends_with("3.0 ms before: tiles mapped, 3 ranges (thread 8)"), "{last}");
        assert_eq!(lines.iter().map(|l| l.matches("ms before").count()).sum::<usize>(), 1 + KEPT);
        assert!(lines[lines.len() - 1].ends_with("heap of buffers let go 1, tiles mapped 5000"));
    }

    /// With every ring full the report stays a few lines that the record of a crash takes whole.
    #[test]
    fn the_longest_report_is_short() {
        let changes = Changes([const { Ring::new() }; KINDS]);
        for ring in &changes.0 {
            for _ in 0..KEPT + 1 {
                ring.note(0, u32::MAX, u64::from(u32::MAX));
            }
        }
        let lines = changes.lines(3_600_000_000);
        assert!(lines.len() <= 40, "{}", lines.len());
        assert!(lines.iter().all(|l| l.len() <= 1_500));
    }

    /// Notes of many threads at once: what is read is a note as it was taken.
    #[test]
    fn a_note_is_read_whole_or_not_at_all() {
        let ring = Ring::new();
        std::thread::scope(|s| {
            for t in 1..=4u32 {
                let ring = &ring;
                s.spawn(move || (0..20_000).for_each(|_| ring.note(u64::from(t), t, u64::from(t))));
            }
            for _ in 0..2_000 {
                assert!(ring.read().count() <= KEPT);
            }
        });
        assert_eq!(ring.noted.load(Ordering::Relaxed), 80_000);
        assert!(ring.read().all(|(at, thread, amount)| at == u64::from(thread) && amount == at));
    }
}
