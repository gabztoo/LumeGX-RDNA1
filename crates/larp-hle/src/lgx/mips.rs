//! lgx's mip memory: the title's mip residency keeps its own logic (which levels, its tables, its views, its storage
//! reads), and every call it makes into the stream pool is lgx's. Replaced (`apps/larp` `stream_pager`, lgx only),
//! read in the title's code:
//!
//! - **Charge** `0x14221C0C0(bytes) -> bool`, one caller `tex_lower_resident_mip` `0x1443C50A0` (a job's net growth,
//!   job+0x7C pages): under the pager lock, `used + bytes > budget` sets `g_mem_stream_starved` and refuses, else the
//!   used count takes the bytes and the peak follows. Kept as the title's, on the title's counters, because the title
//!   reads the same count to size the job: the mip manager `0x1401B2BC0` asks `0x1420CF700(budget - used)` (through
//!   `0x14067E510` / `0x14067E520`) before it charges, and a ledger apart from the used count would make it size jobs
//!   for room the charge then refuses. [`Ledger`] mirrors the mip share for counts.
//! - **Release** `0x14221C130(bytes)`, callers the residency update `0x140122CE0` (at job+0x7C < 0, and job+0x78 pages
//!   less the slab growth at its end), release levels `0x140121C70` and slot free memory `0x14516B5D0`: the title
//!   subtracts from the used count and traps under 0. Here the same, without the trap: a negative amount is taken as a
//!   charge, and going under 0 stops at 0 (both counted and said once).
//! - **Blocks** `0x14221B9E0(bytes) -> window A address` and `0x144F8F330(address, bytes)`, reached under lgx only
//!   from the mip memory: the place call `0x1443C4830` (the update's whole-level blocks and the slab allocator
//!   `0x14034BC70`) and the range free `0x14041DBE0` (release levels, the slab free `0x1403716A0`, `0x14041DB90`, the
//!   slab sweep `0x1443C4FC0`); the map functions that also call them are lgx's (`memory.rs`). A block is GPU pages
//!   of the layer's pager (whole 64 KiB pages, one at least, as the title's buddy pool), its size kept here so its
//!   free gives back what was handed out whatever size the free names; a block a storage read still writes rests
//!   until the read is done. The title's block totals (`0x1471BFAF8`, `0x1471BFB00`, no title reader) are kept as
//!   its block calls keep them.
//! - **Range busy** `0x144FD2870(address, bytes) -> bool`, callers release ready `0x144FD2620` and drop ready
//!   `0x144FD26E0`: the title answers from its pool's per-page counts of storage reads in flight (which lgx's pager
//!   never fills, so the stock code always answered "not busy"). Here: whether a storage read in flight writes the
//!   range (`dstorage::destination_in_flight`), so old levels are kept until the new ones landed.
//!
//! Not replaced: the page mapping on the pager's queue `0x1428CB9B0` (lgx's, `memory.rs`: the arena is backed where
//! a block is handed out); the levels land where the title's own reads put them, and a landed read announces its
//! textures (`memory::storage_landed`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use lgx_gpu::mem::receivers::{PAGE, Pager};

use super::memory::{self, Counters};

/// The title's globals the mip memory keeps, as addresses (its used count, budget, starved byte and peak are the
/// pager's, `memory::PagerTitle`).
#[derive(Debug, Clone, Copy)]
pub struct MipTitle {
    /// The pool's block totals: bytes asked, the buddy rounding's slack.
    pub block_bytes: usize,
    pub block_slack: usize,
}

/// True the first time `flag` is asked: one log line per kind of event.
fn first(flag: &AtomicBool) -> bool {
    !flag.swap(true, Ordering::Relaxed)
}

/// The mip residency's share of the stream pool's used count (charged there as the title charges it), for counts.
#[derive(Debug, Default)]
pub struct Ledger {
    used: AtomicU64,
    peak: AtomicU64,
    pub charges: AtomicU64,
    pub refused: AtomicU64,
    pub releases: AtomicU64,
    /// Releases past the used count (stopped at 0), and negative releases taken as charges.
    pub underflows: AtomicU64,
    pub negatives: AtomicU64,
}

impl Ledger {
    pub const fn new() -> Self {
        Self {
            used: AtomicU64::new(0),
            peak: AtomicU64::new(0),
            charges: AtomicU64::new(0),
            refused: AtomicU64::new(0),
            releases: AtomicU64::new(0),
            underflows: AtomicU64::new(0),
            negatives: AtomicU64::new(0),
        }
    }

    /// The mip share now.
    pub fn used(&self) -> u64 {
        self.used.load(Ordering::Relaxed)
    }

    pub fn peak(&self) -> u64 {
        self.peak.load(Ordering::Relaxed)
    }

    fn mirror_add(&self, bytes: u64) {
        let before = self.used.fetch_add(bytes, Ordering::Relaxed);
        self.peak.fetch_max(before.saturating_add(bytes), Ordering::Relaxed);
    }

    fn mirror_sub(&self, bytes: u64) {
        let _ = self.used.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |cur| Some(cur.saturating_sub(bytes)));
    }

    /// The title's mip charge `0x14221C0C0` on `t` (held under the title's pager lock by the caller): past the budget,
    /// starved and refused; else the used count and the peak take the bytes.
    pub fn charge(&self, t: &mut impl Counters, bytes: u64) -> bool {
        let next = t.used().wrapping_add(bytes);
        if next > t.budget() {
            t.starve();
            self.refused.fetch_add(1, Ordering::Relaxed);
            lgx_gpu::counters::bump(lgx_gpu::counters::Counter::MipRefused);
            return false;
        }
        t.set_used(next);
        t.peak();
        self.charges.fetch_add(1, Ordering::Relaxed);
        self.mirror_add(bytes);
        true
    }

    /// The title's mip release `0x14221C130` on `t`, its argument as the title computes it (signed), without the
    /// title's trap: a negative amount is charged, an amount past the used count stops it at 0.
    pub fn release(&self, t: &mut impl Counters, bytes: i64) {
        self.releases.fetch_add(1, Ordering::Relaxed);
        if bytes < 0 {
            self.negatives.fetch_add(1, Ordering::Relaxed);
            static SAID: AtomicBool = AtomicBool::new(false);
            if first(&SAID) {
                tracing::warn!(bytes, "lgx mips: a negative release (a trap in the title's code), taken as a charge");
            }
            t.set_used(t.used().wrapping_add(bytes.unsigned_abs()));
            t.peak();
            self.mirror_add(bytes.unsigned_abs());
            return;
        }
        let (bytes, used) = (bytes as u64, t.used());
        if used < bytes {
            self.underflows.fetch_add(1, Ordering::Relaxed);
            static SAID: AtomicBool = AtomicBool::new(false);
            if first(&SAID) {
                tracing::warn!(bytes, used, "lgx mips: a release past the used count (a trap in the title's code); stopped at 0");
            }
        }
        t.set_used(used.saturating_sub(bytes));
        self.mirror_sub(bytes);
    }
}

/// The buddy block the title's pool would hand out for `bytes` (its shift: by minus the leading zeros of
/// pages - 1, of a 32-bit value, so modulo 32).
fn buddy_bytes(bytes: u64) -> u64 {
    let pages = (bytes >> 16).wrapping_sub(1);
    let shift = (64 - pages.leading_zeros()) & 31;
    u64::from(0x10000u32.wrapping_shl(shift))
}

/// Bytes the pager hands out for a block of `bytes`: whole pages, one at least.
fn block_len(bytes: u64) -> u64 {
    bytes.max(1).next_multiple_of(PAGE)
}

/// Mip blocks handed out and still out: address -> pager bytes.
#[derive(Default)]
pub struct Blocks {
    out: Mutex<Option<HashMap<u64, u64>>>,
    pub handed: AtomicU64,
    pub refused: AtomicU64,
    pub freed: AtomicU64,
    pub unknown: AtomicU64,
    /// Bytes out now.
    pub bytes: AtomicU64,
}

impl Blocks {
    pub const fn new() -> Self {
        Self {
            out: Mutex::new(None),
            handed: AtomicU64::new(0),
            refused: AtomicU64::new(0),
            freed: AtomicU64::new(0),
            unknown: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
        }
    }

    fn table(&self) -> std::sync::MutexGuard<'_, Option<HashMap<u64, u64>>> {
        self.out.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A block of `bytes` from `pager`'s GPU end: its address, or 0 (the title's answer for a full pool).
    pub fn alloc(&self, pager: &Pager, bytes: u64) -> u64 {
        memory::retry_resting(pager);
        let len = block_len(bytes);
        let Some(at) = pager.alloc(len, true) else {
            self.refused.fetch_add(1, Ordering::Relaxed);
            static SAID: AtomicBool = AtomicBool::new(false);
            if first(&SAID) {
                let u = pager.usage();
                tracing::warn!(
                    bytes,
                    used = u.used,
                    free = u.free,
                    "lgx mips: a block refused by the pager (no room or not backed); the title gets 0"
                );
            }
            return 0;
        };
        self.table().get_or_insert_with(|| HashMap::with_capacity(1 << 14)).insert(at, len);
        self.handed.fetch_add(1, Ordering::Relaxed);
        self.bytes.fetch_add(len, Ordering::Relaxed);
        static SAID: AtomicBool = AtomicBool::new(false);
        if first(&SAID) {
            tracing::info!(at = format_args!("{at:#x}"), bytes, "lgx mips: the first mip block, from the layer's pager");
        }
        at
    }

    /// The block at `at` goes back to `pager` at the size it was handed out with (resting while a storage read
    /// writes it). False for an address that is not a block out.
    pub fn free(&self, pager: &Pager, at: u64) -> bool {
        let len = self.table().as_mut().and_then(|t| t.remove(&at));
        let Some(len) = len else {
            self.unknown.fetch_add(1, Ordering::Relaxed);
            static SAID: AtomicBool = AtomicBool::new(false);
            if first(&SAID) {
                tracing::warn!(at = format_args!("{at:#x}"), "lgx mips: a block freed that is not out; ignored");
            }
            return false;
        };
        self.freed.fetch_add(1, Ordering::Relaxed);
        self.bytes.fetch_sub(len, Ordering::Relaxed);
        memory::give_back(pager, at, len, true);
        true
    }
}

/// The title's block totals, kept as its block calls keep them.
///
/// # Safety
/// `t`'s block totals are the title's eight-byte globals (or a caller's, alive), written only through here.
unsafe fn totals(t: &MipTitle, bytes: u64, alloc: bool) {
    // SAFETY: the caller's contract; eight-byte aligned globals.
    let (asked, slack) = unsafe { (AtomicU64::from_ptr(t.block_bytes as *mut u64), AtomicU64::from_ptr(t.block_slack as *mut u64)) };
    let buddy = buddy_bytes(bytes);
    if alloc {
        asked.fetch_add(bytes, Ordering::Relaxed);
        slack.fetch_add(buddy.wrapping_sub(bytes), Ordering::Relaxed);
    } else {
        asked.fetch_sub(bytes, Ordering::Relaxed);
        slack.fetch_add(bytes.wrapping_sub(buddy), Ordering::Relaxed);
    }
}

static TITLE: OnceLock<MipTitle> = OnceLock::new();
static LEDGER: Ledger = Ledger::new();
static BLOCKS: Blocks = Blocks::new();

/// The title's globals, given before the replacements go in (`apps/larp` `stream_pager`, lgx).
pub fn install(t: MipTitle) {
    if TITLE.set(t).is_ok() {
        tracing::info!("lgx mips: the title's mip residency charges, releases, blocks and busy ranges are lgx's");
    }
}

/// The ledger and the blocks, for counts.
pub fn ledger() -> &'static Ledger {
    &LEDGER
}

pub fn blocks() -> &'static Blocks {
    &BLOCKS
}

/// In place of `0x14221C0C0`: false before [`install`] or before the pager opens.
pub fn charge(bytes: u64) -> bool {
    TITLE.get().is_some() && memory::with_counters(|t| LEDGER.charge(t, bytes)).unwrap_or(false)
}

/// In place of `0x14221C130`.
pub fn release(bytes: u64) {
    let _ = memory::with_counters(|t| {
        LEDGER.release(t, bytes as i64);
        // Every mip job ends in a release, right after the title filled the job from its requests.
        if lgx_gpu::stream::enabled() {
            lgx_gpu::stream::churn::pool(t.used(), t.budget(), t.starved());
        }
    });
}

/// In place of `0x14221B9E0`: 0 when the pager is not open or has no room.
pub fn block_alloc(bytes: u64) -> u64 {
    let Some(p) = memory::pager() else { return 0 };
    let at = BLOCKS.alloc(p, bytes);
    if at != 0
        && let Some(t) = TITLE.get()
    {
        // SAFETY: the title's globals, written by the replaced block calls only.
        unsafe { totals(t, bytes, true) };
    }
    at
}

/// In place of `0x144F8F330`.
pub fn block_free(at: u64, bytes: u64) {
    let Some(p) = memory::pager() else {
        tracing::warn!(at = format_args!("{at:#x}"), bytes, "lgx mips: a block freed with no pager; ignored");
        return;
    };
    if BLOCKS.free(p, at)
        && let Some(t) = TITLE.get()
    {
        // SAFETY: as above.
        unsafe { totals(t, bytes, false) };
    }
}

/// In place of `0x144FD2870`: whether a storage read in flight writes `[at, at + bytes)`.
pub fn range_busy(at: u64, bytes: u64) -> bool {
    if bytes == 0 {
        return false;
    }
    let busy = memory::in_flight(at, bytes);
    if busy {
        static SAID: AtomicBool = AtomicBool::new(false);
        if first(&SAID) {
            tracing::info!(at = format_args!("{at:#x}"), bytes, "lgx mips: a range busy (a storage read in flight); its levels wait");
        }
    }
    busy
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: u64 = 0x20_0000_0000;

    /// The title's stream pool counters in a local block.
    #[derive(Default)]
    struct Fake {
        used: u64,
        budget: u64,
        starved: bool,
        peak: u64,
    }

    impl Counters for Fake {
        fn used(&self) -> u64 {
            self.used
        }
        fn set_used(&mut self, used: u64) {
            self.used = used;
        }
        fn budget(&self) -> u64 {
            self.budget
        }
        fn starve(&mut self) {
            self.starved = true;
        }
        fn peak(&mut self) {
            self.peak = self.peak.max(self.used);
        }
    }

    /// The block totals in a local block.
    #[repr(C)]
    struct Globals {
        asked: u64,
        slack: u64,
    }

    fn title(g: &mut Globals) -> MipTitle {
        MipTitle { block_bytes: &raw mut g.asked as usize, block_slack: &raw mut g.slack as usize }
    }

    /// A job as the title runs it: the charge of its growth, the update's release of the estimate less the slab
    /// growth, the release of its levels later; the used count ends where it began, and the mip share with it.
    #[test]
    fn a_job_charges_and_releases_back_to_zero() {
        let l = Ledger::new();
        let mut t = Fake { used: 100 * PAGE, budget: 1000 * PAGE, ..Fake::default() };
        let (grow, estimate, slabs) = (40i64, 10i64, 3 * PAGE as i64);
        assert!(l.charge(&mut t, (grow as u64) << 16));
        assert_eq!(t.used, 140 * PAGE, "the title's used count takes the charge");
        l.release(&mut t, (estimate << 16) - slabs);
        let kept = (grow - estimate) * PAGE as i64 + slabs;
        assert_eq!(l.used(), kept as u64);
        l.release(&mut t, kept);
        assert_eq!((l.used(), t.used, l.underflows.load(Ordering::Relaxed)), (0, 100 * PAGE, 0));
        assert_eq!((l.peak(), t.peak), (40 * PAGE, 140 * PAGE));
        assert!(!t.starved);
    }

    /// The title's rule: refused past the budget, with starved set and nothing charged; what the mip manager sizes
    /// from `budget - used` fits.
    #[test]
    fn a_charge_past_the_budget_starves_and_is_refused() {
        let l = Ledger::new();
        let mut t = Fake { used: 600 * PAGE, budget: 1000 * PAGE, ..Fake::default() };
        let room = t.budget - t.used;
        assert!(l.charge(&mut t, room), "a job sized to budget - used fits");
        assert!(!t.starved);
        assert!(!l.charge(&mut t, 1));
        assert!(t.starved, "a refusal sets starved, as the title's");
        assert_eq!((t.used, l.used(), l.refused.load(Ordering::Relaxed)), (1000 * PAGE, 400 * PAGE, 1));
        let mut t = Fake { used: PAGE, budget: PAGE, ..Fake::default() };
        assert!(Ledger::new().charge(&mut t, 0), "nothing more fits a full pool, as the title's test (<=)");
    }

    #[test]
    fn releases_past_the_used_count_stop_at_zero_and_negatives_charge() {
        let l = Ledger::new();
        let mut t = Fake { budget: 10 * PAGE, ..Fake::default() };
        l.release(&mut t, PAGE as i64);
        assert_eq!((t.used, l.used(), l.underflows.load(Ordering::Relaxed)), (0, 0, 1));
        l.release(&mut t, -(2 * PAGE as i64));
        assert_eq!((t.used, l.used(), l.negatives.load(Ordering::Relaxed)), (2 * PAGE, 2 * PAGE, 1));
    }

    /// The title's buddy rounding: one page under 64 KiB and at it, the next power of two of pages above.
    #[test]
    fn buddy_rounding_follows_the_title() {
        assert_eq!(buddy_bytes(0x8000), PAGE);
        assert_eq!(buddy_bytes(PAGE), PAGE);
        assert_eq!(buddy_bytes(2 * PAGE), 2 * PAGE);
        assert_eq!(buddy_bytes(3 * PAGE), 4 * PAGE);
        assert_eq!(buddy_bytes(5 * PAGE), 8 * PAGE);
        assert_eq!(block_len(1), PAGE);
        assert_eq!(block_len(PAGE + 1), 2 * PAGE);
    }

    /// Blocks: GPU pages from the arena's high end, 0 when full, each back at its own size whatever the free
    /// names; one not out is ignored; the totals balance.
    #[test]
    fn blocks_round_trip_and_totals_balance() {
        let p = Pager::over(BASE, 64 * PAGE);
        let b = Blocks::new();
        let mut g = Globals { asked: 0, slack: 0 };
        let t = title(&mut g);
        let x = b.alloc(&p, 3 * PAGE);
        let y = b.alloc(&p, 0x8000);
        assert!(x >= BASE + 32 * PAGE && y >= BASE + 32 * PAGE && x != y, "{x:#x} {y:#x}");
        assert_eq!((x % PAGE, y % PAGE), (0, 0), "64 KiB aligned");
        // SAFETY: local globals.
        unsafe {
            totals(&t, 3 * PAGE, true);
            totals(&t, 0x8000, true);
        }
        assert_eq!(b.alloc(&p, 128 * PAGE), 0, "past the arena: 0, as the title's full pool");
        assert_eq!(b.bytes.load(Ordering::Relaxed), 4 * PAGE);
        assert!(b.free(&p, x));
        assert!(b.free(&p, y));
        // SAFETY: as above.
        unsafe {
            totals(&t, 3 * PAGE, false);
            totals(&t, 0x8000, false);
        }
        assert!(!b.free(&p, x), "freed twice: ignored");
        assert!(!b.free(&p, BASE - PAGE));
        assert_eq!((g.asked, g.slack), (0, 0));
        let u = p.usage();
        assert_eq!((u.used, u.free, b.bytes.load(Ordering::Relaxed)), (0, 64 * PAGE, 0), "every block back");
    }

    /// Before the pager opens (and under beta2) the entry points answer as an empty pool and read nothing.
    #[test]
    fn closed_entry_points_answer_empty() {
        assert_eq!(block_alloc(PAGE), 0);
        assert!(!charge(PAGE), "no title globals: refused");
        assert!(!range_busy(BASE, PAGE), "no storage scheduler: nothing in flight");
        assert!(!range_busy(BASE, 0));
    }
}
