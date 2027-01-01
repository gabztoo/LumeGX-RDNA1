//! `LARP_TABLE_KINDS=1`: what the tables filled for one draw hold, counted at each one's pass.

use super::*;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Tables, slots, entries, entries the stage reads; then the entries by what the record names.
const FIXED: usize = 4;
#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Null,
    /// Bytes and constants of the fed heap, constants elsewhere.
    Bytes,
    Constants,
    ConstantsElsewhere,
    /// A resource's view; one of placed memory that has a table entry; one with a slot of its frame; any other.
    Resource,
    Placed,
    Framed,
    Other,
}
static COUNTS: [AtomicU64; FIXED + 8] = [const { AtomicU64::new(0) }; FIXED + 8];

#[inline]
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_TABLE_KINDS").is_ok_and(|v| v.trim() == "1"))
}

fn kind(record: &[u64; 4]) -> Kind {
    match crate::descriptor::staged_of(record) {
        Some(r) if stage::carried_bytes(&r).is_some() => Kind::Bytes,
        Some(r) => match stage::source_of(&r) {
            stage::Source::Resource => Kind::Resource,
            stage::Source::Entry => Kind::Placed,
            stage::Source::Frame => Kind::Framed,
            stage::Source::Other => Kind::Other,
        },
        None => match crate::descriptor::view_of(record) {
            Some(View::Constant(at, size)) if at != 0 && size != 0 => {
                if crate::heapfeed::copy_holding(at, u64::from(size)).is_some() {
                    Kind::Constants
                } else {
                    Kind::ConstantsElsewhere
                }
            }
            _ => Kind::Null,
        },
    }
}

#[cold]
pub(super) fn count(of: &Of<'_>, entries: &[u32], len: usize, reads: &Reads<'_>) {
    let mut n = [0u64; FIXED + 8];
    (n[0], n[1]) = (1, len as u64);
    let in_heap = entries_in(of.heap, of.table);
    for k in entries.iter().map(|e| e & tablefill::INDEX).filter(|&k| k < in_heap && (k as usize) < len) {
        n[2] += 1;
        n[3] += u64::from(reads.has(k));
        // SAFETY: an entry of the table, as the pass has just read it.
        let record = unsafe { (of.handle(k) as *const [u64; 4]).read_unaligned() };
        n[FIXED + kind(&record) as usize] += 1;
    }
    for (sum, n) in COUNTS.iter().zip(n).filter(|c| c.1 != 0) {
        sum.fetch_add(n, Relaxed);
    }
}

pub(crate) fn report(frames: f64) {
    if !on() {
        return;
    }
    let [tables, slots, entries, read, null, bytes, constants, constants_elsewhere, resource, placed, framed, other] =
        COUNTS.each_ref().map(|c| c.swap(0, Relaxed));
    if tables > 0 {
        tracing::info!(
            frames, tables, slots, entries, read, null, bytes, constants, constants_elsewhere, resource, placed, framed, other,
            "descriptor tables filled for one draw (LARP_TABLE_KINDS)"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_is_of_the_kind_it_names() {
        assert_eq!(kind(&[0; 4]), Kind::Null);
        let r = crate::descriptor::Record { i: 5, generation: 7, carried: [0; 5] };
        assert_eq!(kind(&crate::descriptor::test_words(&r)), Kind::Resource);
        let placed = stage::tests::placed_record(0x0b22, 0x7a22_0000_0000);
        assert_eq!(kind(&crate::descriptor::test_words(&placed)), Kind::Placed);
        assert_eq!(kind(&crate::descriptor::placed_for_test(0x7a22_0000_0000)), Kind::Other);
    }
}
