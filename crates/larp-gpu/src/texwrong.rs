//! For a texture that turns black, noisy or see-through for a moment: what happened to textures
//! that can look so, in one line a minute of the log, so that a player's log tells the causes apart.
//! Each is on a path taken seldom; nothing is asked of a draw.
//!
//! The causes with lines of their own: levels left out (`mip handles: a premise is wrong`), a
//! material's record used again too early (`graphics records: in the last minute`), memory refused
//! (`refused memory: missing now`), and on the frame-rate line constants read as zeros, view heaps
//! ended and textures under what shaders wrote back.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// Some of a texture's memory was not there when its bytes were read: that part is zeros.
pub(crate) const ZEROS: usize = 0;
/// A slot got another texture while lists that may run before its copy were unfinished: to one
/// that reads the slot it holds what lay in its memory before.
pub(crate) const EARLY: usize = 1;
/// The same of a record copied into a table.
pub(crate) const EARLY_COPIED: usize = 2;
/// A slot reads null, as the host has no texture for its view.
pub(crate) const EMPTY: usize = 3;
/// A texture's bytes were not unpacked: it keeps what lay in its memory before.
pub(crate) const OLD: usize = 4;
const KINDS: usize = 5;

const WORDS: [&str; KINDS] = [
    "read with part of their memory not there (zeros: black or see-through)",
    "slots given another texture before its data was in for lists still running (noise)",
    "the same of a copied record (noise)",
    "slots left empty (black or see-through)",
    "not unpacked (what lay there before: noise)",
];

static COUNTS: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];
/// The size in bytes of the last one of [`ZEROS`].
static LAST_BYTES: AtomicU64 = AtomicU64::new(0);

pub(crate) fn note(kind: usize) {
    COUNTS[kind].fetch_add(1, Relaxed);
}

/// [`ZEROS`], of a texture of `bytes`.
pub(crate) fn zeros(bytes: usize) {
    LAST_BYTES.store(bytes as u64, Relaxed);
    note(ZEROS);
}

/// What the line says of the counts `n` since the last one; `None` with nothing to say.
fn words(n: [u64; KINDS], last_bytes: u64) -> Option<String> {
    let said: Vec<String> = (0..KINDS)
        .filter(|&k| n[k] > 0)
        .map(|k| {
            let last = if k == ZEROS { format!(", the last of {} KB", last_bytes.div_ceil(1024)) } else { String::new() };
            format!("{} {}{last}", n[k], WORDS[k])
        })
        .collect();
    (!said.is_empty()).then(|| said.join("; "))
}

/// Once a second (`crate::hostmem::second`): the line, once a minute.
pub(crate) fn second() {
    static SAID: Mutex<Option<Instant>> = Mutex::new(None);
    {
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if now.duration_since(*said.get_or_insert(now)) < Duration::from_secs(60) {
            return;
        }
        *said = Some(now);
    }
    let n = std::array::from_fn(|k| COUNTS[k].swap(0, Relaxed));
    if let Some(words) = words(n, LAST_BYTES.load(Relaxed)) {
        tracing::info!("textures that may have looked wrong, in the last minute: {words}");
    }
}

#[test]
fn the_line_names_only_what_happened() {
    assert_eq!(words([0; KINDS], 9), None);
    assert_eq!(
        words([2, 0, 0, 1, 0], 1500).unwrap(),
        "2 read with part of their memory not there (zeros: black or see-through), the last of 2 KB; \
         1 slots left empty (black or see-through)"
    );
}
