//! Pages Windows refused to commit again, for the crash record: the access
//! that needs one ends the game with an address that says nothing of memory.
//! Written inside an exception handler, so plain numbers without a lock.

use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};

static TIMES: AtomicU64 = AtomicU64::new(0);
static AT: AtomicUsize = AtomicUsize::new(0);
static ERROR: AtomicU32 = AtomicU32::new(0);
static LEFT_MB: AtomicU64 = AtomicU64::new(0);

/// The page at `at` stays uncommitted: Windows' `error`, with `left` bytes of
/// commit left. How many there were with it.
pub fn note(at: usize, error: u32, left: u64) -> u64 {
    AT.store(at, Relaxed);
    ERROR.store(error, Relaxed);
    LEFT_MB.store(left >> 20, Relaxed);
    TIMES.fetch_add(1, Relaxed) + 1
}

/// The line of a crash record; nothing where none was refused.
pub fn line() -> String {
    said(TIMES.load(Relaxed), AT.load(Relaxed), ERROR.load(Relaxed), LEFT_MB.load(Relaxed))
}

fn said(times: u64, at: usize, error: u32, left_mb: u64) -> String {
    if times == 0 {
        return String::new();
    }
    format!(
        "  out of memory: Windows refused {times} times to commit a page of emptied texture memory again \
         (LARP_ARENA_DECOMMIT), the last at {at:#x} (error {error}, {left_mb} MB of commit left)\n"
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_record_names_the_page_and_the_error() {
        assert_eq!(super::said(0, 0, 0, 0), "");
        let line = super::said(2, 0x1234000, 1455, 12);
        assert!(line.contains("2 times") && line.contains("0x1234000 (error 1455, 12 MB"), "{line}");
        assert!(line.starts_with("  ") && line.ends_with(")\n"));
    }
}
