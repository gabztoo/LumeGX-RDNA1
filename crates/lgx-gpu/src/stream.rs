//! Streamed textures: the title keeps its mip-streaming logic and holds a handle where it held the address of its
//! memory; the texels live in card images the layer places. The records, the read buffers and the pieces follow
//! PengVIn (`NOTICE`).
//!
//! Everything here sits behind `LGX_STREAM` ([`enabled`]; off by default). With it unset no code of this module
//! runs and the layer behaves as before.
//!
//! Lock order, each lock released before one to its left is taken: handle shard, then kept store, then ops queue;
//! buffer shard, then graves; the unrun list is a leaf. What a handle-shard lock lets go (records, textures) is
//! dropped after the lock, never under it.
//!

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

pub mod buffers;
pub mod churn;
pub mod facade;
pub mod handles;
pub mod holders;
pub mod kept;
pub mod model;
pub mod image;
pub mod pieces;
pub mod record;
pub mod readback;
pub mod recorder;
pub mod stage;
pub mod spare;
pub mod views;

/// A lock taken through poison: a panic under it does not stop the layer.
pub(crate) fn locked<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether `LGX_STREAM` is on (`1`, `true`, `on`); read once.
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("LGX_STREAM")
            .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "on"))
            .unwrap_or(false)
    })
}

/// The most bytes of textures the title gave back that stay on the card (`LGX_KEPT_MB`, in MiB; unset or 0: none).
pub fn kept_cap() -> u64 {
    let asked = std::env::var("LGX_KEPT_MB").ok().and_then(|v| v.trim().parse::<u64>().ok()).map_or(0, |mb| mb << 20);
    crate::mem::heap::plan(crate::mem::heap::card_gib()).map_or(asked, |p| asked.min(p.kept))
}

/// A rule the title or the model broke without harm: counted, and each kind warned once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Premise {
    /// Not a handle's shape, generation 0, or an index nothing was given at.
    Unknown,
    /// A handle of an earlier generation, or of a released record.
    Stale,
    /// Bytes landed outside a buffer.
    Outside,
    /// A handle released with reads still open.
    Unlanded,
    /// A read or issue with no change open.
    NoChange,
    /// A call that does not fit the handle's kind.
    OtherKind,
    /// Levels out of place.
    Place,
}

impl Premise {
    pub const ALL: [Premise; 7] =
        [Premise::Unknown, Premise::Stale, Premise::Outside, Premise::Unlanded, Premise::NoChange, Premise::OtherKind, Premise::Place];

    pub fn name(self) -> &'static str {
        match self {
            Premise::Unknown => "unknown handle",
            Premise::Stale => "stale handle",
            Premise::Outside => "bytes outside a buffer",
            Premise::Unlanded => "reads not landed",
            Premise::NoChange => "no change open",
            Premise::OtherKind => "handle of another kind",
            Premise::Place => "levels out of place",
        }
    }
}

/// Premise counters, one per kind; the first of each kind is warned.
#[derive(Default)]
pub struct Premises {
    counts: [AtomicU64; 7],
}

impl Premises {
    pub fn count(&self, kind: Premise, what: impl FnOnce() -> String) {
        if self.counts[kind as usize].fetch_add(1, Ordering::Relaxed) == 0 {
            tracing::warn!(premise = kind.name(), what = what(), "lgx stream: premise broken (first of its kind)");
        }
    }

    pub fn get(&self, kind: Premise) -> u64 {
        self.counts[kind as usize].load(Ordering::Relaxed)
    }
}
