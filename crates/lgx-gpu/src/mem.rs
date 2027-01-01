//! Title memory: title addresses are GPU addresses. The title's CPU pages stay where the title expects
//! them; the card's view of each reservation is made by `lgx_vk::mem` by class ([`TitleMemory`]): imported RAM pages
//! for G and C, optionally split views for hot G ranges, ReBAR for W, none for X.
//! No windows and no address rewriting.

pub mod apart;
pub mod by_class;
mod class;
mod gpool;
pub mod heap;
pub mod held;
pub mod moved;
pub mod proof;
pub mod receivers;
pub mod report;
pub mod retire;
pub mod ring;
pub mod seat;
mod sys;
pub mod target_pool;
mod title;
pub mod touch;
pub(crate) mod wc;

pub use class::Class;
pub use gpool::GPool;
pub use sys::{Placeholder, free_placeholder, reserve_placeholder, split_placeholder, system_commit, unclaimed_commit};
pub use wc::{CARD_HEAP, is_mixed as in_mixed_heap};
pub(crate) use title::buffers_share;
pub use title::{G_SLOT, MemCounts, TitleMemory, WINDOW, fewer_queries, in_window, page_state, peek, placement, readable, title};

/// Whether the card has memory of its own at `at` beside the title's RAM, fed with what is written there: neither side
/// sees the other's writes by itself.
pub fn fed(at: u64) -> bool {
    ring::fed(at) || apart::holds(at)
}

/// Who has to know when a list first names some of its memory: the card's own memory there gets the title's bytes then.
static USES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
const RING_WAITS: u32 = 1;

/// Whether [`used`] is to be told.
pub(crate) fn uses_wanted() -> bool {
    USES.load(std::sync::atomic::Ordering::Acquire) != 0
}

/// A list being recorded names `[at, at + len)`, for programs, indices, indirect arguments or copies.
pub(crate) fn used(at: u64, len: u64) {
    let waits = USES.load(std::sync::atomic::Ordering::Acquire);
    if waits & RING_WAITS != 0 && ring::used(at, len) {
        USES.fetch_and(!RING_WAITS, std::sync::atomic::Ordering::Release);
    }
}

/// Whether `[at, at + len)` is of the title's heap in mapped card memory. The processor writes there at the bus's speed,
/// front to back, and reads a few MB a second: what has to look at its own output is made in RAM first.
pub fn slow_to_read(at: u64, len: u64) -> bool {
    wc::covers(at, len) || wc::in_card_part(at) || ring::on_card(at)
}

/// The title's CPU wrote `[va, va + len)` through one of our writers (descriptor writes, constant fills): what the
/// card has memory of its own for is written there too.
pub fn written(va: u64, len: u64) {
    ring::written(va, len);
    apart::written(va, len);
    moved::written(va, len);
}

/// Why a memory call failed.
#[derive(Debug, thiserror::Error)]
pub enum MemError {
    #[error("lgx mem: {what}: {source}")]
    Os { what: &'static str, source: windows::core::Error },
    #[error("lgx mem: no served reservation at {0:#x}")]
    NotServed(u64),
    #[error("lgx mem: the G slot is not reserved")]
    NoG,
    #[error("lgx mem: incomplete card commit at {0:#x}")]
    CardCommit(u64),
    #[error("lgx mem: no {0:#x} bytes free in the G slot")]
    GFull(u64),
}

impl MemError {
    #[allow(dead_code)]
    fn os(what: &'static str) -> impl FnOnce(windows::core::Error) -> MemError {
        move |source| MemError::Os { what, source }
    }

    /// The thread's last OS error, for calls that answer with a null.
    fn last(what: &'static str) -> MemError {
        MemError::Os { what, source: windows::core::Error::from_thread() }
    }
}
