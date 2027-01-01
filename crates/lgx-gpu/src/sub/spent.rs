//! What the CPU does between two submissions while the card may be waiting for the second (`LGX_BATCH_STATS=1`), told
//! with the memory report.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

#[derive(Debug, Clone, Copy)]
pub(crate) enum Part {
    /// Recording what is due ahead of a submission.
    Prologue,
    /// Page changes sent to the driver.
    Pages,
    /// The driver's submission.
    Submit,
    /// Views of new textures shown at the slots that hold them.
    Shows,
}

const NAMES: [&str; 4] = ["prologue", "pages", "submit", "shows"];
/// Calls, microseconds and the longest, by part.
static SPENT: [[AtomicU64; 3]; 4] = [const { [const { AtomicU64::new(0) }; 3] }; 4];

/// Runs `f` and counts its time under `part`.
pub(crate) fn time<R>(part: Part, f: impl FnOnce() -> R) -> R {
    if !crate::counters::batch_stats() {
        return f();
    }
    let began = Instant::now();
    let r = f();
    let us = began.elapsed().as_micros() as u64;
    let [calls, sum, most] = &SPENT[part as usize];
    calls.fetch_add(1, Relaxed);
    sum.fetch_add(us, Relaxed);
    most.fetch_max(us, Relaxed);
    r
}

/// The report's line: since the last one.
pub(crate) fn report() {
    if !crate::counters::batch_stats() {
        return;
    }
    let text: Vec<String> = NAMES
        .iter()
        .zip(&SPENT)
        .map(|(name, [calls, sum, most])| format!("{name}: {} calls, {} us, longest {}", calls.swap(0, Relaxed), sum.swap(0, Relaxed), most.swap(0, Relaxed)))
        .collect();
    tracing::info!("lgx sub: the CPU between submissions: {}", text.join("; "));
}
