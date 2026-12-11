//! An experiment on how many storage workers (`larp-hle`'s DirectStorage) take reads at once.
//!
//! `larp-hle` starts one worker per logical processor (8 on the test PC's 4-core i3), and in the
//! street that PC's frame is bound by the processors' total throughput while the title records
//! (some 5 threads running and 4 more ready for a processor on average). VODKA runs 4 workers on
//! PCs with 16 GB or less. Fewer workers inflating at once leave more of the processors to the
//! frame's threads, and may make reads wait longer for a worker (streaming falling behind).
//!
//! `LARP_DSTORAGE_WORKERS_ALTERNATE=<n>`: every `n` frame-rate windows (the frame-rate line's,
//! five seconds) the workers past the first `LARP_DSTORAGE_WORKERS_LOW` (default 4) stop taking
//! reads, then all take them again, starting with all. A worker that stops finishes the read it
//! has. The line after the frame-rate line says how many workers could take reads in the window
//! just ended, what they served and how long reads waited for a worker ([`window`]). Without the
//! variable nothing changes and nothing is counted.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::Duration;

/// Whether only the first [`low`] workers take reads now.
static LOW_NOW: AtomicBool = AtomicBool::new(false);

/// Since the last window: reads, destination bytes, microseconds waited for a worker (sum and
/// longest), microseconds the workers spent on reads.
static READS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static WAIT_US: AtomicU64 = AtomicU64::new(0);
static WAIT_MAX_US: AtomicU64 = AtomicU64::new(0);
static BUSY_US: AtomicU64 = AtomicU64::new(0);

/// `LARP_DSTORAGE_WORKERS_ALTERNATE=<n>` (1 or more): the frame-rate windows of each state.
fn alternate() -> Option<u64> {
    static N: OnceLock<Option<u64>> = OnceLock::new();
    *N.get_or_init(|| {
        let n = std::env::var("LARP_DSTORAGE_WORKERS_ALTERNATE").ok().and_then(|v| v.trim().parse::<u64>().ok()).filter(|&n| n >= 1);
        if let Some(n) = n {
            tracing::info!(windows = n, low = low(), "storage workers: all and the first few take reads in turn (LARP_DSTORAGE_WORKERS_ALTERNATE)");
        }
        n
    })
}

/// `LARP_DSTORAGE_WORKERS_LOW=<k>` (default 4, at least 1): the workers that take reads in the
/// low state.
fn low() -> usize {
    static K: OnceLock<usize> = OnceLock::new();
    *K.get_or_init(|| std::env::var("LARP_DSTORAGE_WORKERS_LOW").ok().and_then(|v| v.trim().parse::<usize>().ok()).map_or(4, |k| k.max(1)))
}

/// Whether the worker numbered `index` (from 0) may take a read now.
#[inline]
pub fn may_take(index: usize) -> bool {
    !LOW_NOW.load(Relaxed) || index < low()
}

/// Whether the experiment runs (and [`served`] counts).
#[inline]
pub fn counting() -> bool {
    alternate().is_some()
}

/// A worker served a read of `bytes` (its destination's size) that waited `waited` for a
/// worker and took it `busy`.
pub fn served(bytes: u64, waited: Duration, busy: Duration) {
    let waited = waited.as_micros().min(u128::from(u64::MAX)) as u64;
    READS.fetch_add(1, Relaxed);
    BYTES.fetch_add(bytes, Relaxed);
    WAIT_US.fetch_add(waited, Relaxed);
    WAIT_MAX_US.fetch_max(waited, Relaxed);
    BUSY_US.fetch_add(busy.as_micros().min(u128::from(u64::MAX)) as u64, Relaxed);
}

/// Called by the frame-rate line right after it: says which state the window it ended was in
/// and what the workers served, and changes the state when the alternation says so. Says
/// nothing without `LARP_DSTORAGE_WORKERS_ALTERNATE`.
pub(crate) fn window() {
    static WINDOWS: AtomicU64 = AtomicU64::new(0);
    let Some(n) = alternate() else { return };
    let low_now = LOW_NOW.load(Relaxed);
    let reads = READS.swap(0, Relaxed);
    let bytes = BYTES.swap(0, Relaxed);
    let wait_us = WAIT_US.swap(0, Relaxed);
    let wait_max_us = WAIT_MAX_US.swap(0, Relaxed);
    let busy_us = BUSY_US.swap(0, Relaxed);
    tracing::info!(
        "storage workers window: {}, {reads} reads, {:.1} MB, waited for a worker {:.2} ms on average and {:.1} ms at most, \
         workers busy {:.0} ms",
        if low_now { format!("low {}", low()) } else { "all".to_owned() },
        bytes as f64 / (1 << 20) as f64,
        if reads > 0 { wait_us as f64 / reads as f64 / 1000.0 } else { 0.0 },
        wait_max_us as f64 / 1000.0,
        busy_us as f64 / 1000.0,
    );
    // The window just ended counts; after `n` of them the state changes for the next.
    if WINDOWS.fetch_add(1, Relaxed) + 1 >= n {
        WINDOWS.store(0, Relaxed);
        LOW_NOW.store(!low_now, Relaxed);
    }
}
