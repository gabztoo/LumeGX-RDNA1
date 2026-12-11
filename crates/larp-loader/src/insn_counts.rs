//! `LARP_INSN_COUNTS=1`: how many illegal-instruction exceptions the console's
//! instructions cost, by kind and by address. Each one is about a microsecond
//! at best, and which of them the street still takes decides where native
//! replacements (as `crate::clzero` does for the zeroing loops) pay.
//!
//! The vectored handler may not allocate, lock or log, so it only adds to
//! fixed atomics ([`note`]); a small thread says the totals every
//! [`PERIOD`] (test runs are ended without a hook, so there is no report at
//! exit). With the variable off, [`note`] is one relaxed load.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::Duration;

/// What was emulated, by the layer that did it: `console_insn`'s decoder
/// ([`Kind::Clzero`] to [`Kind::Replaced`]) or the handler's own hand-decoding
/// in `crash` (the rest).
#[derive(Clone, Copy)]
#[repr(usize)]
pub(crate) enum Kind {
    Clzero,
    ZeroLoop,
    Rdpru,
    Rdpid,
    Monitorx,
    Mwaitx,
    Clwb,
    Extrq,
    Insertq,
    /// A `clwb` another thread had already put a jump over.
    Replaced,
    /// A `clwb` this exception put a jump over (it never faults again).
    ClwbPatched,
    /// A `clwb` that stays: the jump could not be written (another thread
    /// was writing one, a page edge); counted when `console_insn` tried.
    ClwbKept,
    /// `crash`: `clzero`.
    AmdClzero,
    /// `crash`: `monitorx`.
    AmdMonitorx,
    /// `crash`: `mwaitx`.
    AmdMwaitx,
    /// `crash`: a whole `clwb` write-back loop in one exception.
    AmdClwbLoop,
    /// `crash`: a single `clwb`.
    AmdClwb,
    /// `crash`: SSE4a `extrq`/`insertq`.
    AmdSse4a,
}

const KINDS: usize = 18;
const NAMES: [&str; KINDS] = [
    "clzero",
    "clzero loop",
    "rdpru",
    "rdpid",
    "monitorx",
    "mwaitx",
    "clwb",
    "extrq",
    "insertq",
    "replaced clwb",
    "clwb patched away",
    "clwb kept",
    "crash clzero",
    "crash monitorx",
    "crash mwaitx",
    "crash clwb loop",
    "crash clwb",
    "crash sse4a",
];

/// The seconds between reports.
const PERIOD: Duration = Duration::from_secs(10);
/// The addresses that fault, counted; more than this are added to [`OTHER`].
const SLOTS: usize = 32;

static ON: AtomicBool = AtomicBool::new(false);
static COUNTS: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];
/// Address (0: free) and exceptions there, by [`note`]'s probing.
static ADDRESSES: [(AtomicU64, AtomicU64); SLOTS] = [const { (AtomicU64::new(0), AtomicU64::new(0)) }; SLOTS];
/// Exceptions at addresses past the table's room.
static OTHER: AtomicU64 = AtomicU64::new(0);

/// Reads the variable once and, if it is `1`, starts the reporting thread.
pub(crate) fn start() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        if !std::env::var("LARP_INSN_COUNTS").is_ok_and(|v| v.trim() == "1") {
            return;
        }
        ON.store(true, Relaxed);
        tracing::info!("insn counts: emulated console instructions by kind and address, every {} s (LARP_INSN_COUNTS)", PERIOD.as_secs());
        let started = std::time::Instant::now();
        let _ = std::thread::Builder::new().name("larp insn counts".into()).spawn(move || {
            loop {
                std::thread::sleep(PERIOD);
                report(started.elapsed().as_secs());
            }
        });
    });
}

/// One exception of this kind at `rip`. For the exception handler: no
/// allocation, no lock, no log.
#[inline]
pub(crate) fn note(kind: Kind, rip: u64) {
    if !ON.load(Relaxed) {
        return;
    }
    COUNTS[kind as usize].fetch_add(1, Relaxed);
    if matches!(kind, Kind::ClwbPatched | Kind::ClwbKept) {
        // Said of a `clwb` counted by its own kind at this address already.
        return;
    }
    // Linear probing from a hash of the address; a slot is claimed by the
    // first to put its address there.
    let first = (rip.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 59) as usize % SLOTS;
    for i in 0..SLOTS {
        let (address, count) = &ADDRESSES[(first + i) % SLOTS];
        let had = address.load(Relaxed);
        if had == rip || (had == 0 && address.compare_exchange(0, rip, Relaxed, Relaxed).map_or_else(|now| now == rip, |_| true)) {
            count.fetch_add(1, Relaxed);
            return;
        }
    }
    OTHER.fetch_add(1, Relaxed);
}

/// The totals since the start, and the addresses by count.
fn report(seconds: u64) {
    let kinds: Vec<String> = COUNTS.iter().zip(NAMES).filter_map(|(c, name)| Some(format!("{name} {}", c.load(Relaxed))).filter(|_| c.load(Relaxed) > 0)).collect();
    tracing::info!("insn counts: after {seconds} s: {}", if kinds.is_empty() { "none".to_owned() } else { kinds.join(", ") });
    let mut addresses: Vec<(u64, u64)> = ADDRESSES.iter().map(|(a, c)| (a.load(Relaxed), c.load(Relaxed))).filter(|&(a, _)| a != 0).collect();
    addresses.sort_by_key(|&(_, c)| std::cmp::Reverse(c));
    let text: Vec<String> = addresses.iter().map(|(a, c)| format!("{a:#x} {c}")).collect();
    tracing::info!("insn counts: after {seconds} s: addresses: {}; other {}", text.join(", "), OTHER.load(Relaxed));
}
