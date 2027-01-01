//! `LARP_TABLE_KINDS=1`, of the tables that last: what the entries are that each list resolves for itself
//! ([`super::Parts::exceptions`]), whether a stage reads them, and how many a new list of a table has as the one before had
//! them. Says for how many a published list could own the slot.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::descriptor::{Record, View, stage};

/// Why each list resolves an entry for itself.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(usize)]
pub(crate) enum Kind {
    /// A buffer of placed memory outside the graphics heap and the pieces, kept by its address alone.
    ByAddress,
    /// Constants whose bytes are the card's own, read where they are.
    InPlace,
    /// Constants copied for the list: the card's, off 256 bytes, or only found on it because a flight writes them.
    Copied,
    /// Constants filled from the title's memory at the submission.
    Filled,
    NullConstants,
    /// No staged slot could be made for the view: it has one of the list's own.
    Refused,
    /// A view of per-frame memory whose slot is another's by now, or that was given none.
    Framed,
    /// A view that has an entry, and no slot at the publication.
    NotStaged,
    Other,
}
const KINDS: usize = Kind::Other as usize + 1;
const NAMES: [&str; KINDS] = [
    "placed buffers by address",
    "constants in place",
    "constants copied for the list",
    "constants filled at the submission",
    "null constants",
    "refused",
    "of per-frame memory",
    "not staged yet",
    "others",
];

pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_TABLE_KINDS").is_ok_and(|v| v.trim() == "1"))
}

/// By kind: resolved by a list, of an entry no stage has read so far and of one a stage has.
static RESOLVED: [[AtomicU64; 2]; KINDS] = [const { [const { AtomicU64::new(0) }; 2] }; KINDS];
/// Exceptions of the lists published, and those that were the same record's in the table's list before.
static PUBLISHED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The tables counted (the title has 124) and their slots; what lies past them is counted as read.
const TABLES: usize = 256;
const WORDS: usize = 16;
/// By table, the entries stages have read since the start, a bit each.
static READ: [[AtomicU64; WORDS]; TABLES] = [const { [const { AtomicU64::new(0) }; WORDS] }; TABLES];

/// A published list's: its table, and by the order of its exceptions what each is.
pub(crate) struct Kinds {
    pub(crate) table: u32,
    pub(crate) of: Vec<Kind>,
}

/// What `record` is, that no published word could be given for.
#[cold]
pub(crate) fn of(record: &[u64; 4]) -> Kind {
    match crate::descriptor::staged_of(record) {
        Some(r) => staged(&r),
        None => match crate::descriptor::view_of(record) {
            Some(View::Constant(address, size)) if address == 0 || size == 0 => Kind::NullConstants,
            Some(View::Constant(address, size)) => crate::draw::constants_kind(address, size),
            _ => Kind::Other,
        },
    }
}

fn staged(r: &Record) -> Kind {
    if stage::carried_bytes(r).is_some() {
        return Kind::Other;
    }
    match stage::source_of(r) {
        stage::Source::Resource | stage::Source::Entry => Kind::NotStaged,
        stage::Source::Frame => Kind::Framed,
        stage::Source::Other if stage::of_frame_memory(r) => Kind::Framed,
        stage::Source::Other => Kind::ByAddress,
    }
}

impl Kinds {
    /// A stage reads the entries `bits` and `picks` of the table, or all of them (`every`).
    pub(crate) fn read(&self, bits: &[u64], picks: &[u32], every: bool) {
        let Some(read) = READ.get(self.table as usize) else { return };
        let note = |w: usize, bits: u64| {
            if let Some(w) = read.get(w).filter(|w| w.load(Relaxed) & bits != bits) {
                w.fetch_or(bits, Relaxed);
            }
        };
        if every {
            (0..WORDS).for_each(|w| note(w, !0));
        }
        bits.iter().enumerate().for_each(|(w, &bits)| note(w, bits));
        picks.iter().for_each(|&k| note(k as usize / 64, 1 << (k % 64)));
    }

    fn is_read(&self, k: u32) -> bool {
        let word = READ.get(self.table as usize).and_then(|t| t.get(k as usize / 64));
        word.is_none_or(|w| w.load(Relaxed) & 1 << (k % 64) != 0)
    }

    /// A list resolved exception `i`, the entry `k`; `refused`: its view was given no staged slot.
    pub(crate) fn resolved(&self, i: usize, k: u32, refused: bool) {
        let kind = if refused { Kind::Refused } else { self.of.get(i).copied().unwrap_or(Kind::Other) };
        RESOLVED[kind as usize][usize::from(self.is_read(k))].fetch_add(1, Relaxed);
    }
}

/// How many of `now`'s exceptions `before` had, with the same record.
pub(crate) fn unchanged(before: &super::Pub, now: &super::Pub) -> u64 {
    let index = |e: u32| e & crate::tablefill::INDEX;
    let had = |k: u32| before.parts.exceptions.iter().any(|&e| index(e) == k);
    now.parts.exceptions.iter().map(|&e| index(e)).filter(|&k| had(k) && now.record(k) == before.record(k)).count() as u64
}

/// `now` took the place of `before`.
#[cold]
pub(crate) fn published(before: Option<&super::Pub>, now: &super::Pub) {
    PUBLISHED[0].fetch_add(now.parts.exceptions.len() as u64, Relaxed);
    PUBLISHED[1].fetch_add(before.map_or(0, |b| unchanged(b, now)), Relaxed);
}

/// What a use that stands for no later one was of (`crate::draw`'s `readable`).
#[derive(Clone, Copy)]
pub(crate) enum Again {
    BufferOwned,
    Buffer,
    TextureWritten,
    Texture,
}
static AGAIN: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

#[cold]
pub(crate) fn again(what: Again) {
    AGAIN[what as usize].fetch_add(1, Relaxed);
}

fn line(resolved: [[u64; 2]; KINDS], [published, same]: [u64; 2], frames: f64) -> String {
    let per = |n: u64| n as f64 / frames.max(1.0);
    let by: Vec<String> =
        resolved.iter().zip(NAMES).filter(|(n, _)| n[0] + n[1] != 0).map(|(n, name)| format!("{name} {:.0} and {:.0}", per(n[1]), per(n[0]))).collect();
    let sum = |at: usize| resolved.iter().map(|n| n[at]).sum::<u64>();
    format!(
        "{:.0} of entries a stage reads and {:.0} of others ({}); in the lists published {:.1}, {:.1} of them as in the list before",
        per(sum(1)),
        per(sum(0)),
        by.join(", "),
        per(published),
        per(same)
    )
}

pub(crate) fn report(frames: f64) {
    if !on() {
        return;
    }
    let resolved = RESOLVED.each_ref().map(|k| k.each_ref().map(|n| n.swap(0, Relaxed)));
    let [owned, buffer, written, texture] = AGAIN.each_ref().map(|n| n.swap(0, Relaxed) as f64 / frames.max(1.0));
    tracing::info!(
        "uses asked about at every bind, per frame (LARP_TABLE_KINDS): buffers programs write {owned:.0}, other buffers {buffer:.0}, \
         textures programs write {written:.0}, textures read {texture:.0}"
    );
    let published = PUBLISHED.each_ref().map(|n| n.swap(0, Relaxed));
    tracing::info!(
        "descriptor tables that last, entries each list resolves for itself, per frame (LARP_TABLE_KINDS): {}",
        line(resolved, published, frames)
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tablefill;

    #[test]
    fn a_record_with_no_published_word_is_of_the_kind_it_names() {
        let words = |r: &Record| crate::descriptor::test_words(r);
        assert_eq!(of(&words(&Record { i: 5, generation: 7, carried: [0; 5] })), Kind::NotStaged);
        assert_eq!(of(&words(&stage::tests::placed_record(0x0b44, 0x7a44_0000_0000))), Kind::NotStaged);
        assert_eq!(of(&crate::descriptor::placed_for_test(0x7a44_0000_0000)), Kind::ByAddress);
        assert_eq!(of(&[0; 4]), Kind::Other);
    }

    #[test]
    fn an_exception_counts_as_read_once_a_stage_has_read_it() {
        let kinds = Kinds { table: 250, of: vec![Kind::Filled, Kind::NotStaged] };
        assert!(!kinds.is_read(3) && !kinds.is_read(70));
        kinds.read(&[1 << 3], &[70], false);
        assert!(kinds.is_read(3) && kinds.is_read(70) && !kinds.is_read(4));
        kinds.read(&[], &[], true);
        assert!(kinds.is_read(4) && kinds.is_read(1023));
        // (Past what is kept: never said to be read by nobody.)
        assert!(kinds.is_read(1024) && Kinds { table: 256, of: Vec::new() }.is_read(0));
        let was = || [Kind::Filled, Kind::Refused, Kind::NotStaged].map(|k| RESOLVED[k as usize][1].load(Relaxed));
        let before = was();
        kinds.resolved(0, 3, false);
        kinds.resolved(1, 4, true);
        kinds.resolved(1, 4, false);
        assert_eq!(was(), before.map(|n| n + 1));
    }

    #[test]
    fn an_exception_is_unchanged_with_the_same_record_alone() {
        let spans = super::super::test_spans(2, 64);
        let mut w = crate::tablespans::Writer::default();
        let mut list = |exceptions: &[u32], records: &[(u32, [u64; 4])]| {
            let parts = super::super::Parts { exceptions: exceptions.to_vec(), ..Default::default() };
            let mut p = super::super::test_pub(spans, &mut w, &[0; 8], parts).unwrap();
            p.records = records.into();
            p
        };
        let cbv = |k: u32| k | tablefill::CBV << tablefill::CLASS_SHIFT;
        let before = list(&[1, cbv(2)], &[(1, [1; 4]), (2, [2; 4]), (4, [4; 4])]);
        // (1 as it was, 2 another record's, 4 no exception before.)
        let now = list(&[1, cbv(2), 4], &[(1, [1; 4]), (2, [3; 4]), (4, [4; 4])]);
        assert_eq!(unchanged(&before, &now), 1);
    }

    #[test]
    fn the_line_names_the_kinds_that_were_there() {
        let mut resolved = [[0; 2]; KINDS];
        (resolved[Kind::Filled as usize], resolved[Kind::Refused as usize]) = ([4, 20], [6, 0]);
        assert_eq!(
            line(resolved, [30, 24], 2.0),
            "10 of entries a stage reads and 5 of others (constants filled at the submission 10 and 2, refused 0 and 3); in the lists \
             published 15.0, 12.0 of them as in the list before"
        );
    }
}
