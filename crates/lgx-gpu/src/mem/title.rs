//! Title memory on the card: title addresses are GPU addresses. The title's CPU pages are where
//! the title expects them (our XMem commits them, or maps its physical pages there); the card's view of the same
//! addresses is made by `lgx_vk::mem` by class:
//!
//! | class | card view | how |
//! |---|---|---|
//! | G (32-bit graphics), C (cached) | the title's RAM pages, imported | `Placement::Host`, committed as the pages are |
//! | G hot ranges (descriptor heaps) | imported RAM | `Placement::Host` |
//! | W heap | one coherent VRAM mapping, or imported RAM | [`TitleMemory::take_mapped_heap`] |
//! | X (CPU only) | none | |
//!
//! The card's view follows the CPU pages: a reservation is reserved on the card when the title makes it
//! ([`TitleMemory::reserved`]); memory committed by us is committed on the card at once; a change of the title's
//! physical-page mapping commits again what is mapped in its range ([`TitleMemory::remapped`]). One process-wide
//! instance ([`title`]).
//!
//! Lock order: `buffers`, then `card`, then `remaps`; the others stand alone. Recording threads take `card`, so no
//! memory is made, bound or taken away under it, and nothing is waited for but its own condition: a range being worked
//! on is noted in `Card::pending` (new to the card) or `Card::refreshing` (made again), and another change of it waits
//! until the note is gone. One who has noted a range waits for nobody else's. (A submission holds its queue's locks
//! around [`TitleMemory::flush_remaps`]; nothing here takes those. `lgx_vk::mem` has its own below these.)

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, TryLockError};

use lgx_vk::mem::{PAGE, Placement, bit_words};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_MAPPED, MEM_RELEASE, MEM_REPLACE_PLACEHOLDER, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_GUARD, PAGE_NOACCESS,
    PAGE_READWRITE, VirtualAlloc, VirtualAlloc2, VirtualFree, VirtualQuery,
};

use super::MemError;
use super::class::Class;
use super::gpool::GPool;
use super::sys::{free_placeholder, reserve_placeholder};

/// The G slot by default: `[2 GiB, 4 GiB)`, the upper half of the 32-bit range. The title names no range: the layer
/// reserves this slot before the title runs and places 32-bit reservations in it ([`TitleMemory::reserve_g`]).
pub const G_SLOT: u16 = 1;
const SLOT_SHIFT: u32 = 31;

/// The title window: every title placement the card sees above 4 GiB is made here, and the host claims the window's
/// GPU addresses before the title runs (`lgx_vk::mem::TitleMemory::claim`), so the driver's own allocations (which
/// climb from 0x2_0000_0000 as images are made) never take a title address. 256 GiB, below 2^40.
pub const WINDOW: Range<u64> = 0x40_0000_0000..0x80_0000_0000;

/// `[lowest, highest]` (inclusive) narrowed to the title window, for a placement above 4 GiB; a range wholly below the
/// window (the G slot) is kept.
pub fn in_window(lowest: u64, highest: u64) -> (u64, u64) {
    if highest < WINDOW.start {
        return (lowest, highest);
    }
    (lowest.max(WINDOW.start), highest.min(WINDOW.end - 1))
}

/// The zeros in the gaps of the title's window ([`crate::host::FILL_GAPS`]) go up to its highest reservation, and this far
/// past it for reads beyond an end.
const PAST: u64 = 256 << 20;
/// But never higher than this above the window's start: they take 4 MiB of card memory a GiB. (The title uses 67 GiB.)
const HIGHEST_GAP: u64 = 96 << 30;

/// Where the gaps to fill end, for a title range that ends at `end`; `None` outside the window.
fn gaps_end(end: u64) -> Option<u64> {
    (WINDOW.start < end && end <= WINDOW.end).then(|| (end + PAST).min(WINDOW.start + HIGHEST_GAP))
}

/// The pager's lazily backed arena is committed in steps of this size.
const LAZY_STEP: u64 = 2 << 20;
/// The title's write-combined heap (`LGX_HEAP_ON_DEMAND`) in these: its allocations are large and few, and each step is
/// an import of its own on the card.
pub(super) const HEAP_STEP: u64 = 16 << 20;

/// A lazily backed arena: its length, the steps it is committed in, and how far past a step more are committed ahead.
#[derive(Clone, Copy, Debug)]
struct Lazy {
    len: u64,
    step: u64,
    ahead: u64,
}

/// What the layer has counted of title memory.
#[derive(Debug, Default)]
pub struct MemCounts {
    /// Bytes the runtime wrote into title memory (file reads, storage): in place, nothing to do.
    pub kernel_writes: AtomicU64,
    /// Reservations made on the card, and those the card refused (its own GPU addresses there).
    pub reservations: AtomicU64,
    pub collisions: AtomicU64,
    /// Ranges committed on the card, and commits refused (pages not importable).
    pub commits: AtomicU64,
    pub refused: AtomicU64,
    /// Memory committed by us for the title (served), and write-combined allocations in ReBAR.
    pub served: AtomicU64,
    pub combined: AtomicU64,
    /// Mapping changes that committed again.
    pub remaps: AtomicU64,
    /// Refreshes of the card's view after them: how many, the parts committed again, their microseconds, and the
    /// longest since the last report.
    pub refreshes: AtomicU64,
    pub refreshed: AtomicU64,
    pub refresh_us: AtomicU64,
    pub longest_refresh_us: AtomicU64,
    /// Allocations of the title's heap the system had no memory for.
    pub unbacked: AtomicU64,
    /// Times a thread found the card's ranges locked.
    pub card_waits: AtomicU64,
    /// Kept for the remap hook: physical pages the card cannot see where they are mapped (none in this form).
    pub nonlinear_pages: AtomicU64,
}

/// A title reservation, as the title labelled it.
#[derive(Clone, Copy, Debug)]
struct Labelled {
    len: u64,
    class: Class,
}

#[derive(Debug, Default)]
struct Labels {
    by_base: BTreeMap<u64, Labelled>,
    /// CPU-only placeholder base: its length and its GPU twin's base (the title's paired reservation, 0x141E1CF60).
    mirrors: BTreeMap<u64, (u64, u64)>,
    last_placeholder: Option<(u64, u64, Class)>,
}

/// What the card holds: reservations (base -> length, placement) and the commits made in them (base -> length).
#[derive(Debug, Default)]
struct Card {
    res: BTreeMap<u64, (u64, Placement)>,
    commits: BTreeMap<u64, u64>,
    /// Ranges being committed outside the lock ([`TitleMemory::card_fill`]): start -> length.
    pending: BTreeMap<u64, u64>,
    /// Ranges whose commits are being made again outside the lock ([`TitleMemory::refresh`]): there again before the
    /// next submission.
    refreshing: Vec<Range<u64>>,
    /// Memory we committed for the title: base -> (length, G pool).
    served: BTreeMap<u64, (u64, bool)>,
}

impl Card {
    fn reservation(&self, at: u64) -> Option<(u64, u64, Placement)> {
        let (&b, &(len, p)) = self.res.range(..=at).next_back()?;
        (at < b + len).then_some((b, len, p))
    }

    /// Whether another thread is changing commits in `r`.
    fn busy(&self, r: &Range<u64>) -> bool {
        self.pending.range(..r.end).next_back().is_some_and(|(&s, &n)| s + n > r.start) || self.refreshing.iter().any(|b| b.start < r.end && r.start < b.end)
    }

    /// What to commit again after changes in `changed`, in whole `step`s ([`redo_step`]), reservation by reservation,
    /// apart from each other. Blocks go with every commit they touch, whole; of a commit of more than the pages asked
    /// for, the rest stays. Card memory is nothing of the OS's.
    fn to_refresh(&self, changed: &[Range<u64>], step: u64) -> Vec<Range<u64>> {
        let mut parts = Vec::new();
        for r in changed {
            let first = self.res.range(..=r.start).next_back().map_or(r.start, |(&b, _)| b);
            for (&base, &(len, placement)) in self.res.range(first..r.end) {
                let (from, to) = (r.start.max(base), r.end.min(base + len));
                if placement == Placement::Vram || from >= to {
                    continue;
                }
                let (mut lo, mut hi) = ((from / step * step).max(base), to.next_multiple_of(step).min(base + len));
                if step == BLOCK {
                    for (s, n) in self.commits_in(&(lo..hi)) {
                        (lo, hi) = (lo.min(s), hi.max(s + n));
                    }
                }
                parts.push((base, lo..hi));
            }
        }
        parts.sort_by_key(|(_, r)| r.start);
        let mut out: Vec<(u64, Range<u64>)> = Vec::new();
        for (base, r) in parts {
            match out.last_mut() {
                Some((b, m)) if *b == base && r.start <= m.end => m.end = m.end.max(r.end),
                _ => out.push((base, r)),
            }
        }
        out.into_iter().map(|(_, r)| r).collect()
    }

    /// The commits with a page in `r`.
    fn commits_in(&self, r: &Range<u64>) -> Vec<(u64, u64)> {
        self.commits.range(..r.end).rev().map(|(&s, &n)| (s, n)).take_while(|(s, n)| s + n > r.start).collect()
    }

    /// Takes the commits in `r` out, and leaves what of them lies around it.
    fn take_commits(&mut self, r: &Range<u64>) -> Vec<(u64, u64)> {
        let mut taken = Vec::new();
        for (s, n) in self.commits_in(r) {
            self.commits.remove(&s);
            let (from, to) = (s.max(r.start), (s + n).min(r.end));
            if s < from {
                self.commits.insert(s, from - s);
            }
            if to < s + n {
                self.commits.insert(to, s + n - to);
            }
            taken.push((from, to - from));
        }
        taken
    }
}

/// `1`: where the title maps other pages, the card gets those pages and no more, over the ones it had, and nothing
/// waits: not the title, and no work whose memory lies beside them. Without it the 64 MiB blocks around them are taken
/// away and put back.
const QUIET: &str = "LGX_QUIET_REMAPS";

fn quiet_remaps() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(QUIET))
}

/// What a change of the title's pages is redone in.
fn redo_step() -> u64 {
    if quiet_remaps() { PAGE } else { BLOCK }
}

/// Console page bits of `XMemVirtualAlloc` kinds: 64 KiB pages.
const PAGES_64K: u32 = 0x2040_0000;

/// The title memory the layer places on the card.
pub struct TitleMemory {
    labels: Mutex<Labels>,
    card: Mutex<Card>,
    committed: Committed,
    /// Lazy-arena ranges committed on the CPU and the card: start -> length, merged.
    backed: Mutex<BTreeMap<u64, u64>>,
    /// Signalled when pending card commits land.
    card_done: std::sync::Condvar,
    /// Arenas committed piece by piece at first use: base -> length.
    lazy: Mutex<BTreeMap<u64, Lazy>>,
    g: Mutex<Option<GPool>>,
    g_slot: u16,
    counts: MemCounts,
    /// Ranges whose physical pages changed since the card last saw them, refreshed at the next submission
    /// ([`TitleMemory::flush_remaps`]): the title maps its pools one 8 KiB page per call (0x142473E20).
    remaps: Mutex<Vec<Range<u64>>>,
    /// Where the title's buffers lie, start -> end, merged: pages it maps there later get memory too
    /// ([`TitleMemory::back_buffer`]).
    buffers: Mutex<BTreeMap<u64, u64>>,
    /// Addresses of the render-target pool that show card memory by the title's page ([`BUFFERS_SHARED`]), and that page.
    by_page: Mutex<BTreeMap<u64, [usize; 2]>>,
    /// Where the title has mapped pages of that pool since: looked at before the next submission.
    pool_mapped: Mutex<Vec<Range<u64>>>,
}

/// Card commits never cross these boundaries: a refresh redoes at most the blocks it touches, never a whole pool.
const BLOCK: u64 = 64 << 20;

/// `runs` split at [`BLOCK`] boundaries.
fn in_blocks(runs: impl IntoIterator<Item = (u64, u64)>) -> impl Iterator<Item = (u64, u64)> {
    runs.into_iter().flat_map(|(s, n)| {
        let mut at = s;
        std::iter::from_fn(move || {
            (at < s + n).then(|| {
                let e = (at / BLOCK + 1).saturating_mul(BLOCK).min(s + n);
                let r = (at, e - at);
                at = e;
                r
            })
        })
    })
}

/// Which addresses of `had` show another page `now`.
fn moved_pages(had: &[(u64, [usize; 2])], now: &BTreeMap<u64, [usize; 2]>) -> Vec<u64> {
    had.iter().filter(|(at, page)| now.get(at).is_some_and(|p| p != page)).map(|&(at, _)| at).collect()
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

static TITLE: OnceLock<TitleMemory> = OnceLock::new();

/// The process's title memory, made at the first ask (the title's first reservation comes before its device).
pub fn title() -> &'static TitleMemory {
    TITLE.get_or_init(TitleMemory::new)
}

/// The card's title memory, if there is a card.
fn card() -> Option<&'static lgx_vk::mem::TitleMemory> {
    crate::host::vk().map(|v| &*v.memory)
}

/// The placement a reservation of `class` takes on the card; `None`: the card never sees it.
pub fn placement(class: Class) -> Option<Placement> {
    match class {
        Class::CpuOnly => None,
        Class::Graphics32 | Class::Cached | Class::Combined => Some(Placement::Host),
    }
}

/// `1`: buffers in the title's render-target pool are in card memory, not in the title's.
const POOL_ON_CARD: &str = "LGX_POOL_ON_CARD";

/// `1`, with [`POOL_ON_CARD`]: buffers of the pool that the title puts on the same physical pages show the same card memory.
const BUFFERS_SHARED: &str = "LGX_POOL_BUFFERS_SHARED";

/// Whether buffers of the title's render-target pool share card memory (read once).
pub(crate) fn buffers_share() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(BUFFERS_SHARED) && larp_core::switch::on(POOL_ON_CARD))
}

/// Whether a reservation with these labels is the title's render-target pool (0x145EB1FA0, their only user), and is to
/// lie in card memory. The title gives each target and buffer of a group addresses of its own there and shares only the
/// physical pages, among those that never live at once (0x142473E20): what lies at one address is never read at
/// another. Its CPU has no business there: the pages stay without memory, and an access is told of (`larp_hle` `xmem`).
fn pool_on_card(kind: u32, flags: u64, protect: u32) -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    super::target_pool::is_pool(kind, flags, protect) && *ON.get_or_init(|| larp_core::switch::on(POOL_ON_CARD))
}

/// The `N` words at `at`, if they can be read. The system copies them, which costs the same wherever they lie;
/// [`readable`] walks the pages of the whole region around them, near a millisecond in half a GiB.
pub fn peek<const N: usize>(at: u64) -> Option<[u32; N]> {
    use windows_sys::Win32::System::{Diagnostics::Debug::ReadProcessMemory, Threading::GetCurrentProcess};
    let (mut words, mut got) = ([0u32; N], 0usize);
    // SAFETY: copies at most `N` words into `words`; a source that is not there fails the call.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const c_void, words.as_mut_ptr().cast(), 4 * N, &mut got) };
    (ok != 0 && got == 4 * N).then_some(words)
}

/// Whether every page of `[from, to)` is committed and readable now. Slow in large regions: see [`peek`].
pub fn readable(from: u64, to: u64) -> bool {
    let mut at = from;
    while at < to {
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: queries our own address space into `info`.
        let got = unsafe { VirtualQuery(at as *const c_void, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
        if got == 0 || info.RegionSize == 0 || info.State != MEM_COMMIT || info.Protect & (PAGE_NOACCESS | PAGE_GUARD) != 0 || info.Protect == 0 {
            return false;
        }
        at = info.BaseAddress as u64 + info.RegionSize as u64;
    }
    true
}

/// The committed, accessible runs of `[from, to)` as the OS has them, cut at allocation (view) boundaries, in whole
/// 64 KiB pages.
fn committed_runs(from: u64, to: u64) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    let mut at = from;
    while at < to {
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: queries our own address space into `info`.
        let got = unsafe { VirtualQuery(at as *const c_void, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
        if got == 0 || info.RegionSize == 0 {
            break;
        }
        let end = (info.BaseAddress as u64 + info.RegionSize as u64).min(to);
        let usable = info.State == MEM_COMMIT && info.Protect & (PAGE_NOACCESS | PAGE_GUARD) == 0 && info.Protect != 0;
        if usable {
            let (s, e) = (at.next_multiple_of(PAGE), end & !(PAGE - 1));
            if e > s {
                out.push((s, e - s));
            }
        }
        at = end;
    }
    out
}

impl TitleMemory {
    fn new() -> Self {
        Self {
            labels: Mutex::default(),
            card: Mutex::default(),
            committed: Committed::new(),
            card_done: std::sync::Condvar::new(),
            backed: Mutex::default(),
            lazy: Mutex::default(),
            g: Mutex::new(None),
            g_slot: G_SLOT,
            counts: MemCounts::default(),
            remaps: Mutex::default(),
            buffers: Mutex::default(),
            by_page: Mutex::default(),
            pool_mapped: Mutex::default(),
        }
    }

    pub fn counts(&self) -> &MemCounts {
        &self.counts
    }

    // --- The card's view -----------------------------------------------------------------------------------------

    /// Reserves `[base, base + len)` on the card (64 KiB pages; a range inside a card reservation is one already).
    fn card_reserve(&self, base: u64, len: u64, placement: Placement) -> bool {
        let Some(vk) = card() else { return false };
        let (base, end) = (base & !(PAGE - 1), (base + len).next_multiple_of(PAGE));
        // (Before the lock: a bind may send work first, which takes it. A refusal shows again below.)
        let _ = vk.back_reserved(base, end - base);
        // (Those lie under all of a wide reservation too: a scalar load may go anywhere in it.)
        if let Some(to) = gaps_end(end).filter(|_| crate::host::fills_gaps()) {
            static DONE: AtomicU64 = AtomicU64::new(0);
            if DONE.load(Ordering::Acquire) < to {
                match vk.back_below(WINDOW.start, to) {
                    Ok(()) => drop(DONE.fetch_max(to, Ordering::AcqRel)),
                    Err(e) => crate::obj::once!(error, "lgx mem: no zeros in the gaps of the title's window: {e}"),
                }
            }
        }
        let mut c = self.ranges();
        match c.reservation(base) {
            // Left from memory that went without a word, shorter than what lies here now.
            Some((at, held, _)) if at == base && at + held < end => {
                drop(c);
                crate::obj::once!(warn, base = format_args!("{base:#x}"), held, len = end - base, "lgx mem: an old view of a title range is replaced");
                self.card_release(base);
                c = self.ranges();
            }
            Some(_) => return true,
            None => {}
        }
        match vk.reserve(base, end - base, placement) {
            Ok(()) => {
                c.res.insert(base, (end - base, placement));
                self.counts.reservations.fetch_add(1, Ordering::Relaxed);
                true
            }
            Err(e) => {
                let n = self.counts.collisions.fetch_add(1, Ordering::Relaxed) + 1;
                crate::counters::bump(crate::counters::Counter::MemRefused);
                if n.is_power_of_two() {
                    tracing::warn!(base = format_args!("{base:#x}"), len = end - base, n, "lgx mem: the card refused a title range: {e}");
                }
                false
            }
        }
    }

    /// The card's view of `[from, to)` is made again from what the OS has committed there.
    fn card_refresh(&self, from: u64, to: u64) {
        self.refresh(Some(from..to));
    }

    /// Commits on the card what the OS has committed in `given`, or in the remaps waiting, after dropping the card
    /// commits there. The driver's work and the waits for the card run outside the card lock, which recording threads
    /// take: what is being redone stands in `refreshing` meanwhile.
    fn refresh(&self, given: Option<Range<u64>>) {
        let Some(vk) = card() else { return };
        let quiet = quiet_remaps();
        let started = std::time::Instant::now();
        let mut c = self.ranges();
        let work = loop {
            let mut waiting = lock(&self.remaps);
            let work = c.to_refresh(given.as_ref().map_or(&waiting[..], std::slice::from_ref), redo_step());
            if !work.iter().any(|w| c.busy(w)) {
                if given.is_none() {
                    waiting.clear();
                }
                break work;
            }
            drop(waiting);
            c = self.card_done.wait(c).unwrap_or_else(|e| e.into_inner());
        };
        let work: Vec<(Range<u64>, Vec<(u64, u64)>)> = work.into_iter().map(|w| (w.clone(), self.withdraw(&mut c, &w))).collect();
        c.refreshing.extend(work.iter().map(|(w, _)| w.clone()));
        drop(c);
        let mut now = Vec::new();
        for (w, before) in &work {
            now.extend(if quiet { self.replace_commits(vk, w, before) } else { self.redo_commits(vk, w, before) });
        }
        let parts = now.len() as u64;
        let mut c = self.ranges();
        self.publish_commits(&mut c, now);
        c.refreshing.retain(|r| !work.iter().any(|(w, _)| w == r));
        drop(c);
        self.card_done.notify_all();
        let us = started.elapsed().as_micros() as u64;
        self.counts.refreshes.fetch_add(1, Ordering::Relaxed);
        self.counts.refreshed.fetch_add(parts, Ordering::Relaxed);
        self.counts.refresh_us.fetch_add(us, Ordering::Relaxed);
        self.counts.longest_refresh_us.fetch_max(us, Ordering::Relaxed);
    }

    // Writers hold the card lock. Clear before taking a mapping away and publish
    // only the ranges the driver accepted. Pending work always uses the slow path.
    fn withdraw(&self, c: &mut Card, r: &Range<u64>) -> Vec<(u64, u64)> {
        self.committed.update(r.start, r.end, false);
        c.take_commits(r)
    }

    fn publish_commits(&self, c: &mut Card, runs: Vec<(u64, u64)>) {
        for (s, n) in runs {
            c.commits.insert(s, n);
            self.committed.update(s, s + n, true);
        }
    }

    /// The card's ranges. (Counted where they are waited for: recording threads come here.)
    fn ranges(&self) -> MutexGuard<'_, Card> {
        match self.card.try_lock() {
            Ok(c) => c,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) => {
                self.counts.card_waits.fetch_add(1, Ordering::Relaxed);
                lock(&self.card)
            }
        }
    }

    /// Drops the commits `before` in `range` and commits what is there now; the commits there after it.
    fn redo_commits(&self, vk: &lgx_vk::mem::TitleMemory, range: &Range<u64>, before: &[(u64, u64)]) -> Vec<(u64, u64)> {
        let mut now = Vec::new();
        for &(s, n) in before {
            if let Err(e) = vk.decommit(s, n) {
                // (Committed still, on both sides: what is mapped there now is refused below.)
                tracing::error!(at = format_args!("{s:#x}"), "lgx mem: card decommit: {e}");
                now.push((s, n));
            }
        }
        for (s, n) in in_blocks(committed_runs(range.start, range.end)) {
            match vk.commit(s, n) {
                Ok(()) => now.push((s, n)),
                Err(e) => self.refused(s, n, e),
            }
        }
        self.counts.commits.fetch_add(now.len() as u64, Ordering::Relaxed);
        now
    }

    /// As [`TitleMemory::redo_commits`], with what is there now bound over what was, and nothing waited for.
    fn replace_commits(&self, vk: &lgx_vk::mem::TitleMemory, range: &Range<u64>, before: &[(u64, u64)]) -> Vec<(u64, u64)> {
        let mapped: Vec<(u64, u64)> = in_blocks(committed_runs(range.start, range.end)).collect();
        match vk.replace(range.start, range.end - range.start, &mapped, |s, n, e| self.refused(s, n, e)) {
            Ok(now) => {
                self.counts.commits.fetch_add(now.len() as u64, Ordering::Relaxed);
                now
            }
            Err(e) => {
                tracing::error!(at = format_args!("{:#x}", range.start), "lgx mem: title pages not replaced on the card: {e}");
                before.to_vec()
            }
        }
    }

    fn refused(&self, at: u64, len: u64, e: lgx_vk::Error) {
        let k = self.counts.refused.fetch_add(1, Ordering::Relaxed) + 1;
        if k.is_power_of_two() {
            tracing::warn!(at = format_args!("{at:#x}"), len, k, "lgx mem: title pages not committed on the card: {e}");
        }
    }

    /// Commits on the card the gaps of `[from, to)` it does not hold yet (memory the OS has committed there). The
    /// imports and binds run outside the card lock: a range another thread is committing is waited for, the rest is
    /// committed here.
    fn card_fill(&self, from: u64, to: u64) -> bool {
        let Some(vk) = card() else { return true };
        if self.committed.covers(from, to - from) {
            return true;
        }
        let started = std::time::Instant::now();
        let mut c = self.ranges();
        let gaps = loop {
            let gaps = gaps_of(&c.commits, from, to);
            if gaps.is_empty() {
                return true; // commits already hold the whole range
            }
            if !gaps.iter().any(|&(s, n)| c.busy(&(s..s + n))) {
                break gaps;
            }
            c = self.card_done.wait(c).unwrap_or_else(|e| e.into_inner());
        };
        for &(s, n) in &gaps {
            c.pending.insert(s, n);
        }
        drop(c);
        let mut done = Vec::new();
        let mut complete = true;
        let shown = self.pages_to_share(from, to);
        for (s, n) in in_blocks(gaps.iter().copied()) {
            match vk.commit_for(s, n, &|at| shown.get(&at).copied()) {
                Ok(()) => {
                    done.push((s, n));
                    if !shown.is_empty() {
                        lock(&self.by_page).extend(shown.range(s..s + n));
                    }
                    self.counts.commits.fetch_add(1, Ordering::Relaxed);
                }
                Err(e) => {
                    self.counts.refused.fetch_add(1, Ordering::Relaxed);
                    complete = false;
                    tracing::warn!(at = format_args!("{s:#x}"), len = n, "lgx mem: arena pages not committed on the card: {e}");
                }
            }
        }
        let mut c = self.ranges();
        self.publish_commits(&mut c, done);
        for (s, _) in gaps {
            c.pending.remove(&s);
        }
        drop(c);
        self.card_done.notify_all();
        let took = started.elapsed();
        if took.as_millis() >= 50 {
            static SLOW: AtomicU64 = AtomicU64::new(0);
            let k = SLOW.fetch_add(1, Ordering::Relaxed) + 1;
            if k.is_power_of_two() {
                tracing::warn!(ms = took.as_millis() as u64, mib = (to - from) >> 20, k, "lgx mem: a card fill took long (imports and binds of new title pages)");
            }
        }
        // A failed range stays eligible for the next attempt.
        complete
    }

    /// Records `[from, to)` of a lazy arena as backed, merged with its neighbours.
    fn mark_backed(&self, from: u64, to: u64) {
        let mut b = lock(&self.backed);
        let (mut s, mut e) = (from, to);
        if let Some((&ps, &pn)) = b.range(..=s).next_back()
            && ps + pn >= s
        {
            s = ps;
            e = e.max(ps + pn);
        }
        let inside: Vec<u64> = b.range(s..=e).map(|(&k, _)| k).collect();
        for k in inside {
            if let Some(n) = b.remove(&k) {
                e = e.max(k + n);
            }
        }
        b.insert(s, e - s);
    }

    /// Drops the card's view of `[base, base + len)` (its commits and the reservation starting at `base`).
    fn card_release(&self, base: u64) {
        let Some(vk) = card() else { return };
        let mut c = self.ranges();
        let Some((rb, rlen, _)) = c.reservation(base) else { return };
        while c.busy(&(rb..rb + rlen)) {
            c = self.card_done.wait(c).unwrap_or_else(|e| e.into_inner());
        }
        self.withdraw(&mut c, &(rb..rb + rlen));
        c.res.remove(&rb);
        drop(c);
        if let Err(e) = vk.release(rb) {
            tracing::error!(at = format_args!("{rb:#x}"), "lgx mem: card release: {e}");
        }
        // What lies here next has buffers of its own, which must not find their memory seen to.
        cut(&mut lock(&self.buffers), rb, rb + rlen);
        SERVED.clear(rb, rb + rlen);
    }

    /// The card's placement at `va`: `Some(None)` for ReBAR memory, `None` where the card has no view.
    pub fn resolve(&self, va: u64) -> Option<Option<Placement>> {
        crate::host::vk_made()?.memory.resolve(va).map(|(_, p)| p)
    }

    /// Whether the card can read `[at, at + len)` in work recorded now: committed on the card, or in a remap the next
    /// submission commits first ([`TitleMemory::flush_remaps`]), or is committing now. An address the card holds no
    /// memory for faults and loses the device.
    pub fn card_holds(&self, at: u64, len: u64) -> bool {
        if super::wc::covers(at, len) {
            return true;
        }
        let Some(end) = at.checked_add(len) else { return false };
        if self.committed.covers(at, len) {
            return true;
        }
        match self.resolve(at) {
            None => return false,
            Some(None) => return card().is_some_and(|m| m.rebar_holds(at, len)),
            Some(Some(_)) => {}
        }
        if lock(&self.remaps).iter().any(|r| r.start <= at && end <= r.end) && readable(at, end) {
            return true;
        }
        // (A remap goes from the one list to the other under the card lock: not in the first, it is in the second.)
        let c = self.ranges();
        let gaps = gaps_of(&c.commits, at, end);
        if gaps.is_empty() {
            return true;
        }
        let coming = gaps.iter().all(|&(s, n)| c.refreshing.iter().any(|r| r.start <= s && s + n <= r.end));
        drop(c);
        coming && readable(at, end)
    }

    // --- The title's calls ---------------------------------------------------------------------------------------

    /// The title reserved `[base, base + len)` with these labels: recorded, and reserved on the card for the classes
    /// the card reads. Returns its class. A GPU placeholder right after a CPU-only one of the same size is its twin.
    pub fn reserved(&self, base: u64, len: u64, kind: u32, flags: u64, protect: u32) -> Class {
        let class = Class::of(flags, protect);
        super::target_pool::reserved(base, len, kind, flags, protect);
        {
            let mut r = lock(&self.labels);
            r.by_base.insert(base, Labelled { len, class });
            let placeholder = kind & PAGES_64K == PAGES_64K && kind & MEM_COMMIT == 0;
            if placeholder {
                if let Some((cpu, n, Class::CpuOnly)) = r.last_placeholder
                    && n == len
                    && class.windowed()
                {
                    tracing::info!(cpu = format_args!("{cpu:#x}"), gpu = format_args!("{base:#x}"), len, "lgx mem: CPU/GPU mirror pair");
                    r.mirrors.insert(cpu, (len, base));
                }
                r.last_placeholder = Some((base, len, class));
            }
        }
        if super::wc::owns(base) {
            return class;
        }
        let on_card = pool_on_card(kind, flags, protect);
        if on_card {
            tracing::info!(at = format_args!("{base:#x}"), mib = len >> 20, "lgx mem: the title's render-target pool is in card memory");
        }
        if let Some(p) = if on_card { Some(Placement::Vram) } else { placement(class) }
            && self.card_reserve(base, len, p)
            && kind & MEM_COMMIT != 0
            // (What title memory serves was shown to the card when it was made.)
            && !self.serves(base)
        {
            self.card_refresh(base, base + len);
        }
        class
    }

    /// A buffer was placed on `[at, at + len)`: pages of a mapped view that hold no memory get some, and the card sees
    /// them from the next submission. The views of the title's alias pool are such pages (`larp_hle` `xmem`: made for
    /// textures, whose bytes are in card images), and its buffers live in them. A scalar load from pages with nothing
    /// bound loses the card, where a vector load reads zeros. Returns the bytes given memory.
    ///
    /// The title maps the pool's pages when it likes, also under a buffer it has named already, and maps others there
    /// later: the range is kept, and what is mapped into it gets memory as it is ([`TitleMemory::remapped`]).
    ///
    /// Called for every buffer and every buffer's descriptor: pages it has served already cost a load a page, or a
    /// load for 64 of them, and no lock.
    pub fn back_buffer(&self, at: u64, len: u64) -> u64 {
        let Some((from, to)) = pages(at, len) else { return 0 };
        if SERVED.holds(from, to) {
            return 0;
        }
        let given = self.back_pages(from, to);
        // (Only now: another thread that finds them set goes on at once.)
        if let Some(given) = given {
            SERVED.set(from, to);
            return given;
        }
        0
    }

    /// [`TitleMemory::back_buffer`] for whole pages; `None` where the card has no reservation, or the range is known.
    fn back_pages(&self, from: u64, to: u64) -> Option<u64> {
        {
            let mut b = lock(&self.buffers);
            let known = b.range(..=from).next_back().is_some_and(|(_, &end)| end >= to);
            let (_, _, placement) = self.ranges().reservation(from)?;
            if !known {
                merge(&mut b, from, to);
            }
            if placement == Placement::Vram {
                // (Known: another thread may be at it still, and is waited for.)
                drop(b);
                return self.card_fill(from, to).then_some(0);
            }
            if known {
                return None;
            }
        }
        if fewer_queries() && self.whole(from, to) {
            return Some(0);
        }
        let given = commit_reserved(from, to);
        // (The title shows a page at two addresses: memory it was given at the other one is here already, and the card
        // was not told.)
        if given > 0 || !gaps_of(&self.ranges().commits, from, to).is_empty() {
            self.changed(from..to);
        }
        Some(given)
    }

    /// Whether the card holds every page of `[from, to)` and no change of the title's waits there: the system has given
    /// them memory then, as the card is shown no page without. (A page the title has just given up stands among the
    /// card's until the next refresh.)
    fn whole(&self, from: u64, to: u64) -> bool {
        let c = self.ranges();
        let apart = |r: &Range<u64>| r.end <= from || to <= r.start;
        gaps_of(&c.commits, from, to).is_empty() && c.refreshing.iter().all(apart) && lock(&self.remaps).iter().all(apart)
    }

    /// Whether the title named the buffer `[at, at + len)`, or one around it ([`TitleMemory::back_buffer`]).
    pub fn named(&self, at: u64, len: u64) -> bool {
        lock(&self.buffers).range(..=at).next_back().is_some_and(|(_, &end)| end >= at.saturating_add(len))
    }

    /// Pages were mapped in `range`: those under the title's buffers get memory.
    fn back_mapped(&self, range: &Range<u64>) {
        let under: Vec<(u64, u64)> = {
            let b = lock(&self.buffers);
            let first = b.range(..=range.start).next_back().map_or(range.start, |(&s, _)| s);
            b.range(first..range.end).map(|(&s, &e)| (s.max(range.start), e.min(range.end))).filter(|(s, e)| s < e).collect()
        };
        for (s, e) in under {
            commit_reserved(s, e);
        }
    }
}

/// The whole pages under `[at, at + len)`; `None` for none, and past the end of the address space.
fn pages(at: u64, len: u64) -> Option<(u64, u64)> {
    let to = at.checked_add(len)?.checked_next_multiple_of(PAGE)?;
    (len != 0).then_some((at & !(PAGE - 1), to))
}

/// Pages of the 32-bit range, and the words of a [`PageBits`].
const LOW_PAGES: u64 = (1 << 32) / PAGE;
const BIT_WORDS: usize = ((LOW_PAGES + (WINDOW.end - WINDOW.start) / PAGE) / 64) as usize;

/// One bit for each page of the 32-bit range and of the title window.
struct PageBits([AtomicU64; BIT_WORDS]);

/// The pages whose buffers have had their memory seen to ([`TitleMemory::back_buffer`]), until their reservation goes.
static SERVED: PageBits = PageBits([const { AtomicU64::new(0) }; BIT_WORDS]);

/// Successful card commits only. SERVED records a different event and can
/// remain set across a remap. One word is an indivisible snapshot of 4 MiB.
struct Committed(Box<[AtomicU64]>);

impl Committed {
    fn new() -> Self {
        Self((0..BIT_WORDS).map(|_| AtomicU64::new(0)).collect())
    }

    fn update(&self, from: u64, to: u64, present: bool) {
        debug_assert!(from.is_multiple_of(PAGE) && to.is_multiple_of(PAGE));
        for region in [0..1 << 32, WINDOW] {
            let (lo, hi) = (from.max(region.start), to.min(region.end));
            if lo < hi {
                self.update_region(lo, hi, present);
            }
        }
    }

    // Writers are serialized by the card lock.
    fn update_region(&self, from: u64, to: u64, present: bool) {
        let Some(bits) = PageBits::bits(from, to) else { return };
        for (w, mask) in bit_words(bits.start, bits.end) {
            let word = &self.0[w];
            let old = word.load(Ordering::Relaxed);
            word.store(if present { old | mask } else { old & !mask }, Ordering::Release);
        }
    }

    fn covers(&self, at: u64, len: u64) -> bool {
        let Some((from, to)) = pages(at, len) else { return false };
        let Some(b) = PageBits::bits(from, to) else { return false };
        // A range spanning words could mix two versions during a remap.
        if b.start / 64 != (b.end - 1) / 64 {
            return false;
        }
        let mask = (u64::MAX << (b.start % 64)) & (u64::MAX >> (63 - (b.end - 1) % 64));
        self.0[(b.start / 64) as usize].load(Ordering::Acquire) & mask == mask
    }
}

impl PageBits {
    /// The bit of each page of `[from, to)` is among these; `None` for a range outside both parts.
    fn bits(from: u64, to: u64) -> Option<Range<u64>> {
        if to <= 1 << 32 {
            return Some(from / PAGE..to / PAGE);
        }
        (from >= WINDOW.start && to <= WINDOW.end).then(|| LOW_PAGES + (from - WINDOW.start) / PAGE..LOW_PAGES + (to - WINDOW.start) / PAGE)
    }

    fn holds(&self, from: u64, to: u64) -> bool {
        Self::bits(from, to).is_some_and(|b| bit_words(b.start, b.end).all(|(w, m)| self.0[w].load(Ordering::Acquire) & m == m))
    }

    fn set(&self, from: u64, to: u64) {
        for (w, m) in Self::bits(from, to).into_iter().flat_map(|b| bit_words(b.start, b.end)) {
            self.0[w].fetch_or(m, Ordering::AcqRel);
        }
    }

    fn clear(&self, from: u64, to: u64) {
        for (w, m) in Self::bits(from, to).into_iter().flat_map(|b| bit_words(b.start, b.end)) {
            self.0[w].fetch_and(!m, Ordering::AcqRel);
        }
    }
}

/// `[from, to)` joins `ranges` (start -> end, apart from each other).
fn merge(ranges: &mut BTreeMap<u64, u64>, mut from: u64, mut to: u64) {
    while let Some((&s, &e)) = ranges.range(..=to).next_back().filter(|(_, e)| **e >= from) {
        ranges.remove(&s);
        (from, to) = (from.min(s), to.max(e));
    }
    ranges.insert(from, to);
}

/// Takes `[from, to)` out of `ranges`.
fn cut(ranges: &mut BTreeMap<u64, u64>, from: u64, to: u64) {
    while let Some((&s, &e)) = ranges.range(..to).next_back().filter(|(_, e)| **e > from) {
        ranges.remove(&s);
        if e > to {
            ranges.insert(to, e);
        }
        if s < from {
            ranges.insert(s, from);
        }
    }
}

/// Whether the system is asked about the title's memory only where nothing else tells (`LGX_FEWER_QUERIES`): such a
/// question walks the pages around the address, and one is put for every buffer and every ray tracing tree.
pub fn fewer_queries() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on_or("LGX_FEWER_QUERIES", true))
}

/// What the system says of the page at `va`, for a log: its state and kind.
pub fn page_state(va: u64) -> (&'static str, &'static str) {
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: queries our own address space into `info`.
    if unsafe { VirtualQuery(va as *const c_void, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) } == 0 {
        return ("unknown", "unknown");
    }
    let state = if info.State == MEM_COMMIT { "memory" } else if info.State == MEM_RESERVE { "reserved" } else { "free" };
    (state, if info.Type == MEM_MAPPED { "mapped" } else { "not mapped" })
}

/// Gives the pages of mapped views in `[from, to)` that hold no memory some; the bytes given.
fn commit_reserved(from: u64, to: u64) -> u64 {
    let (mut cur, mut given) = (from, 0);
    while cur < to {
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: queries our own address space into `info`.
        let got = unsafe { VirtualQuery(cur as *const c_void, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
        if got == 0 || info.RegionSize == 0 {
            break;
        }
        let end = (info.BaseAddress as u64 + info.RegionSize as u64).min(to);
        if info.State == MEM_RESERVE && info.Type == MEM_MAPPED {
            // SAFETY: commits reserved pages of a mapped view.
            if unsafe { VirtualAlloc(cur as *const c_void, (end - cur) as usize, MEM_COMMIT, PAGE_READWRITE) }.is_null() {
                let error = std::io::Error::last_os_error();
                tracing::warn!(at = format_args!("{cur:#x}"), len = end - cur, %error, "lgx mem: a placed buffer's pages got no memory");
            } else {
                given += end - cur;
            }
        }
        cur = end;
    }
    given
}

impl TitleMemory {

    /// The first part of `[at, at + len)`, inside a reservation, where the card has no memory and will have none at the
    /// next submission. `None` for memory that is all there, and for addresses the layer did not reserve.
    pub fn missing_on_card(&self, at: u64, len: u64) -> Option<(u64, u64)> {
        if super::wc::covers(at, len) || self.committed.covers(at, len) {
            return None;
        }
        let from = at & !(PAGE - 1);
        let (gaps, changed) = {
            let c = self.ranges();
            let (base, n, _) = c.reservation(from)?;
            let to = at.saturating_add(len.max(1)).min(base + n).next_multiple_of(PAGE);
            let mut gaps = gaps_of(&c.commits, from, to);
            gaps.retain(|&(s, l)| !c.pending.iter().any(|(&p, &k)| p <= s && s + l <= p + k));
            // (Every draw asks this of each of its buffers, and next to all are whole: nothing more under the lock.)
            if gaps.is_empty() {
                return None;
            }
            // (pages changed since the last submission are committed before the next one)
            let step = redo_step();
            let mut changed = c.refreshing.clone();
            changed.extend(lock(&self.remaps).iter().map(|r| r.start / step * step..r.end.next_multiple_of(step)));
            (gaps, changed)
        };
        gaps.into_iter().find(|&(s, l)| !readable(s, s + l) || !changed.iter().any(|r| r.start <= s && s + l <= r.end))
    }

    /// The physical pages shown in `[from, to)`, by address, where card memory is shared by them; else nothing.
    fn pages_to_share(&self, from: u64, to: u64) -> BTreeMap<u64, [usize; 2]> {
        if !buffers_share() || self.ranges().reservation(from).is_none_or(|r| r.2 != Placement::Vram) {
            return BTreeMap::new();
        }
        let shown = super::target_pool::pages_shown(from, to).unwrap_or_default();
        shown.into_iter().map(|(at, page)| (at as u64, page)).collect()
    }

    /// Addresses that share card memory by a physical page the title no longer shows there get memory of their own: what
    /// shares no memory is never wrong. Those it shows nothing at now are left: nobody uses them.
    fn part_moved(&self) {
        let ranges = std::mem::take(&mut *lock(&self.pool_mapped));
        let Some(vk) = card().filter(|_| !ranges.is_empty()) else { return };
        for r in ranges {
            let had: Vec<(u64, [usize; 2])> = lock(&self.by_page).range(r.clone()).map(|(&at, &page)| (at, page)).collect();
            if had.is_empty() {
                continue;
            }
            let Some(now) = super::target_pool::pages_shown(r.start, r.end) else {
                // (Asked again before the next submission.)
                lock(&self.pool_mapped).push(r);
                continue;
            };
            let now: BTreeMap<u64, [usize; 2]> = now.into_iter().map(|(at, page)| (at as u64, page)).collect();
            for at in moved_pages(&had, &now) {
                crate::obj::once!(warn, at = format_args!("{at:#x}"), "lgx mem: the title put another page under a buffer of its render-target pool; it gets memory of its own");
                match vk.replace(at, PAGE, &[(at, PAGE)], |at, _, e| tracing::error!(at = format_args!("{at:#x}"), "lgx mem: no memory of its own for a page of a shared buffer: {e}")) {
                    Ok(_) => _ = lock(&self.by_page).remove(&at),
                    Err(e) => tracing::error!(at = format_args!("{at:#x}"), "lgx mem: a page of a shared buffer stays shared: {e}"),
                }
            }
        }
    }

    /// The title's physical-page mapping changed over `range`: the card commits again what is mapped there.
    pub fn remapped(&self, range: Range<u64>) {
        let placement = self.ranges().reservation(range.start).map(|r| r.2);
        if placement == Some(Placement::Vram) && buffers_share() && lock(&self.by_page).range(range.clone()).next().is_some() {
            lock(&self.pool_mapped).push(range);
            return;
        }
        if placement.is_none_or(|p| p == Placement::Vram) {
            return;
        }
        self.back_mapped(&range);
        self.changed(range);
    }

    /// The card commits `range` again before the next submission.
    fn changed(&self, range: Range<u64>) {
        self.counts.remaps.fetch_add(1, Ordering::Relaxed);
        let mut p = lock(&self.remaps);
        match p.last_mut() {
            Some(last) if last.end == range.start => last.end = range.end,
            Some(last) if last.start == range.end => last.start = range.start,
            _ => p.push(range),
        }
    }

    /// Whether [`TitleMemory::flush_remaps`] has anything to do.
    pub fn remaps_wait(&self) -> bool {
        !lock(&self.remaps).is_empty() || !lock(&self.pool_mapped).is_empty()
    }

    /// Brings the card's view up to date with the remaps since the last call: merged, one refresh per run. Called
    /// before every submission (the card reads title memory only through submitted work).
    pub fn flush_remaps(&self) {
        self.part_moved();
        if !lock(&self.remaps).is_empty() {
            self.refresh(None);
        }
    }

    /// The class of the reservation holding `va`, if one is known.
    pub fn class_at(&self, va: u64) -> Option<Class> {
        lock(&self.labels).by_base.range(..=va).rev().find(|(b, r)| va - **b < r.len).map(|(_, r)| r.class)
    }

    /// `va`'s address in the GPU twin, if `va` is in the CPU-only half of a mirror pair.
    pub fn twin_of(&self, va: u64) -> Option<u64> {
        let r = lock(&self.labels);
        let (&cpu, &(len, gpu)) = r.mirrors.range(..=va).next_back()?;
        (va - cpu < len).then(|| gpu + (va - cpu))
    }

    /// Committed title memory of `len` bytes for `class`, placed by us: in the G pool for class G, else at an
    /// `align`-aligned address in `[lowest, highest]`; reserved and committed on the card. Returns its address.
    pub fn reserve_served(&self, len: u64, class: Class, lowest: u64, highest: u64, align: u64) -> Result<u64, MemError> {
        self.serve(len, class, lowest, highest, align)
    }

    /// [`TitleMemory::reserve_served`] for a shader-visible heap.
    pub fn reserve_hot(&self, len: u64) -> Result<u64, MemError> {
        self.serve(len, Class::Graphics32, 0, 0, 0)
    }

    fn serve(&self, len: u64, class: Class, lowest: u64, highest: u64, align: u64) -> Result<u64, MemError> {
        let (lowest, highest) = in_window(lowest, highest);
        let len = len.next_multiple_of(PAGE);
        let g = class == Class::Graphics32;
        let at = if g {
            let at = self.take_g(len, align)?;
            // SAFETY: replaces our own placeholder of exactly this range with committed pages.
            let p = unsafe {
                VirtualAlloc2(std::ptr::null_mut(), at as *const c_void, len as usize, MEM_RESERVE | MEM_COMMIT | MEM_REPLACE_PLACEHOLDER, PAGE_READWRITE, std::ptr::null_mut(), 0)
            };
            if p as u64 != at {
                let e = MemError::last("VirtualAlloc2 (commit a G placeholder)");
                lock(&self.g).as_mut().map(|g| g.give(at));
                return Err(e);
            }
            at
        } else {
            let at = reserve_placeholder(len, lowest, highest, align)?;
            // SAFETY: as above.
            let p = unsafe {
                VirtualAlloc2(std::ptr::null_mut(), at as *const c_void, len as usize, MEM_RESERVE | MEM_COMMIT | MEM_REPLACE_PLACEHOLDER, PAGE_READWRITE, std::ptr::null_mut(), 0)
            };
            if p as u64 != at {
                let e = MemError::last("VirtualAlloc2 (commit a placeholder)");
                free_placeholder(at);
                return Err(e);
            }
            at
        };
        self.ranges().served.insert(at, (len, g));
        self.counts.served.fetch_add(len, Ordering::Relaxed);
        if self.card_reserve(at, len, placement(class).unwrap_or(Placement::Host)) {
            self.card_refresh(at, at + len);
        }
        Ok(at)
    }

    /// Releases what [`TitleMemory::reserve_served`] gave at `at`: the card's view, then the pages (a G range goes
    /// back to the G pool as a placeholder).
    pub fn release_served(&self, at: u64) -> Result<(), MemError> {
        if super::wc::owns(at) {
            // The driver owns this mapping. Never pass it to VirtualFree or reuse it while lists can refer to it.
            lock(&self.labels).by_base.remove(&at);
            return Ok(());
        }
        let Some((len, g)) = self.ranges().served.remove(&at) else { return Err(MemError::NotServed(at)) };
        self.card_release(at);
        self.counts.served.fetch_sub(len, Ordering::Relaxed);
        if g {
            // SAFETY: our committed range, turned back into a placeholder of the same extent.
            let ok = unsafe { VirtualFree(at as *mut c_void, len as usize, MEM_RELEASE | 0x2 /* MEM_PRESERVE_PLACEHOLDER */) } != 0;
            if !ok {
                return Err(MemError::last("VirtualFree (back to a G placeholder)"));
            }
            lock(&self.g).as_mut().map(|g| g.give(at));
        } else {
            // SAFETY: our own allocation, released whole.
            unsafe { VirtualFree(at as *mut c_void, 0, MEM_RELEASE) };
        }
        Ok(())
    }

    /// Whether [`TitleMemory::release_served`] is how the memory at `at` goes.
    pub fn serves(&self, at: u64) -> bool {
        super::wc::owns(at) || self.ranges().served.contains_key(&at)
    }

    /// The title is about to release the reservation it made at `base`: the card's view of it goes first.
    pub fn let_go(&self, base: u64) {
        if self.ranges().res.contains_key(&base) {
            self.card_release(base);
        }
        lock(&self.labels).by_base.remove(&base);
        if super::target_pool::freed(base) {
            crate::obj::resource::let_go_released();
        }
    }

    /// The title gave up the pages of `[at, at + len)`, all of the reservation at `at` for 0.
    pub fn uncommitted(&self, at: u64, len: u64) {
        let Some((base, held, placement)) = self.ranges().reservation(at) else { return };
        if placement != Placement::Vram {
            self.changed(at..if len == 0 { base + held } else { (at + len).min(base + held) });
        }
    }

    /// The G-range form of [`TitleMemory::release_served`].
    pub fn release_g(&self, at: u64) -> Result<(), MemError> {
        self.release_served(at)
    }

    /// Memory for an arena committed as it is used (the pager): reserved, reserved on the card, nothing committed.
    /// [`TitleMemory::back`] commits what a range touches. Returns its address.
    pub fn reserve_lazy(&self, len: u64, lowest: u64, highest: u64, align: u64) -> Result<u64, MemError> {
        self.reserve_steps(len, lowest, highest, align, LAZY_STEP, AHEAD)
    }

    /// Consume the single coherent mapping only for the exact heap requested by the title.
    pub fn take_mapped_heap(&self, len: u64, lowest: u64, highest: u64, align: u64) -> Option<u64> {
        let wc = crate::host::vk_made()?.wc.as_ref()?;
        let at = wc.take(len, lowest, highest, align)?;
        // SAFETY: sole owner of a fresh mapping. No title command can yet reference it.
        unsafe { std::ptr::write_bytes(at as *mut u8, 0, len as usize) };
        self.counts.combined.fetch_add(len, Ordering::Relaxed);
        Some(at)
    }

    /// Memory for the title's write-combined heap, committed as its allocator hands it out
    /// ([`TitleMemory::handed_out`]). What was committed stays: the heap's use hardly moves, a range the title has freed
    /// can still be read by the card, and on the console it stays readable too.
    pub fn reserve_heap(&self, len: u64, lowest: u64, highest: u64, align: u64) -> Result<u64, MemError> {
        if let Some(at) = self.take_mapped_heap(len, lowest, highest, align) {
            return Ok(at);
        }
        if let Some(at) = crate::host::vk_made().and_then(|h| h.wc_parts.as_ref()).and_then(|m| m.take(len, lowest, highest, align)) {
            lock(&self.lazy).insert(at, Lazy { len, step: HEAP_STEP, ahead: 0 });
            self.card_reserve(at, len, Placement::Host);
            return Ok(at);
        }
        self.reserve_steps(len, lowest, highest, align, HEAP_STEP, 0)
    }

    fn reserve_steps(&self, len: u64, lowest: u64, highest: u64, align: u64, step: u64, ahead: u64) -> Result<u64, MemError> {
        let (lowest, highest) = in_window(lowest, highest);
        let len = len.next_multiple_of(PAGE);
        let at = reserve_placeholder(len, lowest, highest, align)?;
        // A placeholder cannot be committed in part: a plain reservation in its place.
        free_placeholder(at);
        // SAFETY: reserves address space only, at the address just freed.
        let p = unsafe { VirtualAlloc(at as *const c_void, len as usize, MEM_RESERVE, PAGE_READWRITE) };
        if p as u64 != at {
            return Err(MemError::last("VirtualAlloc (arena reservation)"));
        }
        lock(&self.lazy).insert(at, Lazy { len, step, ahead });
        self.card_reserve(at, len, Placement::Host);
        Ok(at)
    }

    /// Commits (CPU, then card) the steps of a [`TitleMemory::reserve_lazy`] arena that `[va, va + len)` touches.
    pub fn back(&self, va: u64, len: u64) -> Result<(), MemError> {
        let (base, Lazy { len: total, step, ahead: more }) = lock(&self.lazy)
            .range(..=va)
            .next_back()
            .map(|(&b, &l)| (b, l))
            .filter(|&(b, l)| va.saturating_add(len) <= b + l.len)
            .ok_or(MemError::NotServed(va))?;
        let lo = base + ((va - base) & !(step - 1));
        let hi = (base + (va + len.max(1) - base).next_multiple_of(step)).min(base + total);
        // Steps once backed stay backed (lazy arenas are never decommitted): most hand-outs land in such steps, and
        // a commit of committed pages still walks them in the kernel.
        if gaps_of(&lock(&self.backed), lo, hi).is_empty() {
            return Ok(());
        }
        let ram = super::wc::ram_from(lo, hi);
        // SAFETY: commits pages of our own reservation (committing committed pages is allowed).
        if ram < hi && unsafe { VirtualAlloc(ram as *const c_void, (hi - ram) as usize, MEM_COMMIT, PAGE_READWRITE) }.is_null() {
            return Err(MemError::last("VirtualAlloc (arena commit)"));
        }
        if !self.card_fill(lo, hi) {
            return Err(MemError::CardCommit(lo));
        }
        self.mark_backed(lo, hi);
        if more != 0 {
            ahead(base, total, lo, hi);
        }
        Ok(())
    }

    /// The areas committed in steps, and how much of each is committed: (length, committed) by address, for the log.
    pub fn stepped(&self) -> Vec<(u64, u64)> {
        let areas: Vec<(u64, u64)> = lock(&self.lazy).iter().map(|(&at, l)| (at, l.len)).collect();
        let backed = lock(&self.backed);
        areas
            .into_iter()
            .map(|(at, len)| (len, len - gaps_of(&backed, at, at + len).iter().map(|g| g.1).sum::<u64>()))
            .collect()
    }

    /// Whether the card holds `[at, at + len)` from now to the end of the run, whatever the title frees: the title's
    /// write-combined heap, mapped card memory or RAM committed step by step.
    pub fn permanent(&self, at: u64, len: u64) -> bool {
        super::wc::covers(at, len) || at.checked_add(len).is_some_and(|end| gaps_of(&lock(&self.backed), at, end).is_empty())
    }

    /// Whether nothing of `[at, at + len)` has memory yet, on either side.
    pub(super) fn untouched(&self, at: u64, len: u64) -> bool {
        let backed = gaps_of(&lock(&self.backed), at, at + len);
        let shown = gaps_of(&self.ranges().commits, at, at + len);
        backed == [(at, len)] && shown == [(at, len)]
    }

    /// The title's allocator handed out `[at, at + len)`: committed before its caller has the address, if it lies in
    /// memory made by [`TitleMemory::reserve_heap`]. False if the system has no memory for it.
    pub fn handed_out(&self, at: u64, len: u64) -> bool {
        if super::wc::covers(at, len) {
            return true;
        }
        match self.back(at, len) {
            Ok(()) | Err(MemError::NotServed(_)) => true,
            Err(e) => {
                let k = self.counts.unbacked.fetch_add(1, Ordering::Relaxed) + 1;
                if k.is_power_of_two() {
                    tracing::error!(at = format_args!("{at:#x}"), len, k, "lgx mem: an allocation of the title's heap has no memory: {e}");
                }
                false
            }
        }
    }

    // --- The G slot ----------------------------------------------------------------------------------------------

    /// Reserves the G slot as the layer's pool for 32-bit reservations, once (before the title runs). Returns the free
    /// bytes held.
    pub fn reserve_g(&self) -> Result<u64, MemError> {
        let mut g = lock(&self.g);
        if let Some(pool) = g.as_ref() {
            return Ok(pool.free_bytes());
        }
        let pool = GPool::reserve(self.g_slot)?;
        let free = pool.free_bytes();
        tracing::info!(slot = self.g_slot, free_mb = free >> 20, "lgx mem: G slot reserved for 32-bit title memory");
        *g = Some(pool);
        Ok(free)
    }

    /// A placeholder of `len` bytes in the G slot, now the title's.
    pub fn take_g(&self, len: u64, align: u64) -> Result<u64, MemError> {
        if let Some(at) = super::ring::take(len, align) {
            return Ok(at);
        }
        let mut g = lock(&self.g);
        let pool = g.as_mut().ok_or(MemError::NoG)?;
        pool.take(len, align).ok_or(MemError::GFull(len))
    }

    /// Reserves and commits `[at, at + len)`, card memory mapped there already, on the card.
    pub(super) fn show_card_memory(&self, at: u64, len: u64) -> bool {
        self.card_reserve(at, len, Placement::Host) && {
            self.card_refresh(at, at + len);
            self.card_holds(at, len)
        }
    }

    /// The G slot's title addresses.
    pub fn g_range(&self) -> Range<u64> {
        let g = u64::from(self.g_slot) << SLOT_SHIFT;
        g..g + (1 << SLOT_SHIFT)
    }

    pub fn g_slot(&self) -> u16 {
        self.g_slot
    }

    pub fn has_g(&self) -> bool {
        lock(&self.g).is_some()
    }

    /// Card reservations and commits (base, length), for tests and the log.
    pub fn card_ranges(&self) -> (Vec<(u64, u64)>, Vec<(u64, u64)>) {
        let c = self.ranges();
        (c.res.iter().map(|(&b, &(n, _))| (b, n)).collect(), c.commits.iter().map(|(&b, &n)| (b, n)).collect())
    }
}

/// The gaps of `[from, to)` that `commits` (start -> length, not overlapping) do not hold.
fn gaps_of(commits: &BTreeMap<u64, u64>, from: u64, to: u64) -> Vec<(u64, u64)> {
    let mut gaps = Vec::new();
    let mut at = from;
    if let Some((&s, &n)) = commits.range(..=at).next_back()
        && s + n > at
    {
        at = s + n;
    }
    if at >= to {
        return gaps;
    }
    for (&s, &n) in commits.range(at..to) {
        if s > at {
            gaps.push((at, s - at));
        }
        at = at.max(s + n);
    }
    if at < to {
        gaps.push((at, to - at));
    }
    gaps
}

/// Bytes of a lazy arena committed ahead of each end the pager grows from (CPU chunks up from the low end, GPU
/// chunks down from the high end).
const AHEAD: u64 = 32 << 20;

/// After `[lo, hi)` of the lazy arena `[base, base + total)` was backed: the steps past either end are committed
/// by a worker, off the title's allocation path, so its next hand-outs find their pages on the card.
fn ahead(base: u64, total: u64, lo: u64, hi: u64) {
    static WORK: OnceLock<std::sync::mpsc::Sender<(u64, u64)>> = OnceLock::new();
    let tx = WORK.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<(u64, u64)>();
        let spawned = std::thread::Builder::new().name("lgx mem ahead".into()).spawn(move || {
            while let Ok((from, to)) = rx.recv() {
                // SAFETY: commits pages of our own lazy reservation (committing committed pages is allowed).
                if unsafe { VirtualAlloc(from as *const c_void, (to - from) as usize, MEM_COMMIT, PAGE_READWRITE) }.is_null() {
                    continue;
                }
                let t = super::title();
                if t.card_fill(from, to) {
                    t.mark_backed(from, to);
                }
            }
        });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "lgx mem: the commit-ahead worker did not start");
        }
        tx
    });
    let end = base + total;
    if hi < end {
        let _ = tx.send((hi, (hi + AHEAD).min(end)));
    }
    if lo > base {
        let _ = tx.send((lo.saturating_sub(AHEAD).max(base), lo));
    }
}

#[cfg(test)]
mod fill {
    use std::collections::BTreeMap;

    /// Buffers in the title's render-target pool (`LGX_POOL_ON_CARD`) get card memory of zeros where they lie, which
    /// keeps what the card writes; the title's pages stay without memory.
    #[test]
    fn gaps_are_filled_up_to_the_highest_reservation_only() {
        use super::{HIGHEST_GAP, WINDOW, gaps_end};
        // (The title's highest, its pool of render targets: 67 GiB up, 270 MiB of page tables.)
        assert_eq!(gaps_end(0x50_cc30_0000), Some(0x50_dc30_0000));
        assert_eq!(gaps_end(WINDOW.end), Some(WINDOW.start + HIGHEST_GAP));
        // The 32-bit slot has its zeros whole.
        assert_eq!(gaps_end(0x1_0000_0000), None);
    }

    #[test]
    fn only_an_address_with_another_page_parts() {
        let had = [(0x1_0000, [1, 5]), (0x2_0000, [1, 6]), (0x3_0000, [1, 7])];
        let now = BTreeMap::from([(0x1_0000, [1, 5]), (0x2_0000, [1, 9])]);
        assert_eq!(super::moved_pages(&had, &now), [0x2_0000]);
    }

    #[test]
    fn the_pool_is_in_card_memory() {
        use ash::vk;
        if !larp_core::switch::on(super::POOL_ON_CARD) {
            return println!("skipped: LGX_POOL_ON_CARD is not set");
        }
        let Some(card) = crate::tex::on_card::Card::get() else { return };
        let host = card.host;
        const AT: u64 = 0x7D_4000_0000;
        let t = super::title();
        t.reserved(AT, 1 << 30, 0x2040_2000, 0x23, 0x2404);
        assert_eq!(t.resolve(AT), Some(Some(super::Placement::Vram)));
        assert_eq!(t.missing_on_card(AT + 0x2_0100, 0x100), Some((AT + 0x2_0000, 0x1_0000)));
        assert_eq!(t.back_buffer(AT + 0x2_0100, 0x1_0000), 0, "no memory of the title's");
        assert!(t.card_holds(AT + 0x2_0000, 0x2_0000) && !t.card_holds(AT + 0x4_0000, 4));
        // A second one; a change of the title's pages takes nothing away.
        assert_eq!(t.back_buffer(AT + 0x9_0000, 0x1_0000), 0);
        t.remapped(AT..AT + (1 << 20));
        t.flush_remaps();
        assert!(t.card_holds(AT + 0x9_0000, 0x1_0000) && t.card_holds(AT + 0x2_0000, 0x2_0000));
        assert_eq!(super::peek::<1>(AT + 0x2_0000), None);
        let back = lgx_vk::HostBuffer::new(&host.dev, 1 << 16, vk::BufferUsageFlags::TRANSFER_DST, false).unwrap();
        let read = |at: u64| {
            let (buffer, offset, room) = host.memory.buffer_at(at).unwrap();
            assert!(room >= 1 << 16);
            // SAFETY: a recording command buffer; both ranges are bound.
            card.run(|cb| unsafe { host.dev.raw.cmd_copy_buffer(cb, buffer, back.buffer, &[vk::BufferCopy { src_offset: offset, dst_offset: 0, size: 1 << 16 }]) });
            // SAFETY: the card is done with the buffer.
            unsafe { std::slice::from_raw_parts(back.ptr.cast::<u32>(), 1 << 14) }.to_vec()
        };
        assert!(read(AT + 0x3_0000).iter().all(|&w| w == 0) && read(AT + 0x9_0000).iter().all(|&w| w == 0));
        let (buffer, offset, _) = host.memory.buffer_at(AT + 0x3_0000).unwrap();
        // SAFETY: as above.
        card.run(|cb| unsafe { host.dev.raw.cmd_fill_buffer(cb, buffer, offset, 1 << 16, 7) });
        assert!(read(AT + 0x3_0000).iter().all(|&w| w == 7) && read(AT + 0x9_0000).iter().all(|&w| w == 0));
    }

    /// The title's heap has no memory until its allocator hands some out: whole steps then, on both sides, which stay.
    #[test]
    fn the_heap_is_committed_as_it_is_handed_out() {
        use super::{HEAP_STEP as STEP, WINDOW, title};
        let t = title();
        let Ok(at) = t.reserve_heap(8 * STEP, WINDOW.start, WINDOW.end - 1, 2 << 20) else { panic!("no room in the window") };
        let steps = || (0..8).map(|k| super::readable(at + k * STEP, at + (k + 1) * STEP)).collect::<Vec<_>>();
        assert_eq!(steps(), [false; 8]);
        // What the title's call names is no commit of all of it.
        t.reserved(at, 8 * STEP, 0x2000_3000, 0x283, 0x2404);
        assert_eq!(steps(), [false; 8]);
        // From one step into the next, and at the very end.
        assert!(t.handed_out(at + 2 * STEP - 0x100, 0x200) && t.handed_out(at + 8 * STEP - 0x40, 0x40));
        let now = [false, true, true, false, false, false, false, true];
        assert_eq!(steps(), now);
        assert!(t.stepped().contains(&(8 * STEP, 3 * STEP)), "what the log says of it");
        // Handed out again, nothing at all, and memory of others: no change.
        assert!(t.handed_out(at + STEP, STEP) && t.handed_out(at + STEP, 0) && t.handed_out(0x1000, 0x1000));
        assert_eq!(steps(), now);
        // SAFETY: memory just committed for this test.
        unsafe { ((at + 2 * STEP) as *mut u32).write_volatile(0x5EED) };
        let Some(card) = crate::tex::on_card::Card::get() else { return };
        use ash::vk;
        let host = card.host;
        assert!(t.card_holds(at + STEP, 2 * STEP) && t.card_holds(at + 7 * STEP, STEP) && !t.card_holds(at + 3 * STEP, 4));
        // A submission's look at what changed takes nothing away.
        t.flush_remaps();
        assert!(t.card_holds(at + STEP, 2 * STEP));
        let back = lgx_vk::HostBuffer::new(&host.dev, 4, vk::BufferUsageFlags::TRANSFER_DST, false).unwrap();
        let (from, offset, _) = host.memory.buffer_at(at + 2 * STEP).unwrap();
        // SAFETY: a recording command buffer; both ranges are bound.
        card.run(|cb| unsafe { host.dev.raw.cmd_copy_buffer(cb, from, back.buffer, &[vk::BufferCopy { src_offset: offset, dst_offset: 0, size: 4 }]) });
        // SAFETY: the card is done with the buffer.
        assert_eq!(unsafe { back.ptr.cast::<u32>().read_volatile() }, 0x5EED);
    }

    /// A change is redone block by block and reservation by reservation (also one that runs from one into the next),
    /// each block once, and never in card memory.
    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn a_change_is_redone_in_whole_blocks_once() {
        use super::{BLOCK as B, Card, Placement};
        let mut c = Card::default();
        c.res.insert(B, (3 * B, Placement::Host));
        c.res.insert(4 * B, (B, Placement::Host));
        c.res.insert(5 * B, (B, Placement::Vram));
        assert_eq!(c.to_refresh(&[B + 5..B + 6, B + 9..B + 10], B), [B..2 * B]);
        assert_eq!(c.to_refresh(&[3 * B + 1..5 * B + 1], B), [3 * B..4 * B, 4 * B..5 * B]);
        assert_eq!(c.to_refresh(&[0..7 * B], B), [B..4 * B, 4 * B..5 * B]);
        assert!(c.to_refresh(&[0..B, 5 * B..9 * B], B).is_empty());
        // A commit across a boundary goes whole.
        c.commits.insert(2 * B - 10, 20);
        assert_eq!(c.to_refresh(&[2 * B + 100..2 * B + 101], B), [2 * B - 10..3 * B]);
        assert_eq!((c.take_commits(&(2 * B - 10..3 * B)), c.commits.len()), (vec![(2 * B - 10, 20)], 0));
        // Page by page: the pages changed and no more, and the commit they lay in keeps its ends.
        use super::PAGE as P;
        c.commits.insert(B, B);
        let pages = c.to_refresh(&[B + 3 * P + 1..B + 4 * P, B + 4 * P..B + 5 * P, B + 9 * P..B + 9 * P + 1], P);
        assert_eq!(pages, [B + 3 * P..B + 5 * P, B + 9 * P..B + 10 * P]);
        assert_eq!(c.take_commits(&pages[0]), [(B + 3 * P, 2 * P)]);
        assert_eq!(c.commits, BTreeMap::from([(B, 3 * P), (B + 5 * P, B - 5 * P)]));
        c.commits.clear();
        // Work of others' on the way.
        c.pending.insert(B, 10);
        c.refreshing.push(3 * B..4 * B);
        let busy = |c: &Card, r: std::ops::Range<u64>| c.busy(&r);
        assert!(busy(&c, B + 9..B + 20) && !busy(&c, B + 10..B + 20) && busy(&c, 0..B + 1) && busy(&c, 4 * B - 1..5 * B) && !busy(&c, 2 * B..3 * B));
    }

    /// The gaps of a range are what its commits leave, whether a commit starts before it, inside it or not at all.
    #[test]
    fn gaps_are_what_commits_leave() {
        let mut c = BTreeMap::new();
        assert_eq!(super::gaps_of(&c, 0, 100), vec![(0, 100)]);
        c.insert(0, 10);
        c.insert(40, 20);
        assert_eq!(super::gaps_of(&c, 5, 100), vec![(10, 30), (60, 40)]);
        assert_eq!(super::gaps_of(&c, 40, 60), vec![]);
        assert_eq!(super::gaps_of(&c, 45, 70), vec![(60, 10)]);
    }

    /// The page bits hold a range only once all of it was set, across words and at both ends, and know nothing of
    /// addresses outside the title's two parts.
    #[test]
    fn page_bits_hold_what_was_set() {
        use super::{BIT_WORDS, PAGE, PageBits, WINDOW, pages};
        static B: PageBits = PageBits([const { std::sync::atomic::AtomicU64::new(0) }; BIT_WORDS]);
        let b = &B;
        let at = WINDOW.start + 60 * PAGE;
        b.set(at, at + 70 * PAGE);
        assert!(b.holds(at, at + 70 * PAGE) && b.holds(at + 5 * PAGE, at + 6 * PAGE));
        assert!(!b.holds(at - PAGE, at + PAGE) && !b.holds(at + 69 * PAGE, at + 71 * PAGE));
        b.set((1 << 32) - PAGE, 1 << 32);
        assert!(b.holds((1 << 32) - PAGE, 1 << 32) && !b.holds(WINDOW.start, WINDOW.start + PAGE));
        b.set(WINDOW.end - PAGE, WINDOW.end);
        assert!(b.holds(WINDOW.end - PAGE, WINDOW.end));
        b.set(WINDOW.end, WINDOW.end + PAGE);
        assert!(!b.holds(WINDOW.end, WINDOW.end + PAGE) && !b.holds(1 << 33, (1 << 33) + PAGE));
        b.clear(at + 10 * PAGE, at + 11 * PAGE);
        assert!(b.holds(at, at + 10 * PAGE) && !b.holds(at + 9 * PAGE, at + 11 * PAGE) && b.holds(at + 11 * PAGE, at + 70 * PAGE));
        assert_eq!(pages(0x1_0001, 1), Some((0x1_0000, 0x2_0000)));
        assert_eq!((pages(5, 0), pages(u64::MAX - 5, 3)), (None, None));
    }

    #[test]
    fn a_range_is_cut_out() {
        let mut b = BTreeMap::from([(0, 10), (20, 30), (40, 50), (60, 70)]);
        super::cut(&mut b, 25, 45);
        assert_eq!(b, BTreeMap::from([(0, 10), (20, 25), (45, 50), (60, 70)]));
        super::cut(&mut b, 62, 65);
        super::cut(&mut b, 0, 10);
        super::cut(&mut b, 10, 20);
        assert_eq!(b, BTreeMap::from([(20, 25), (45, 50), (60, 62), (65, 70)]));
    }

    #[test]
    fn buffer_ranges_merge() {
        let mut b = BTreeMap::new();
        for (s, e) in [(10, 20), (40, 50), (30, 35), (20, 25), (24, 42)] {
            super::merge(&mut b, s, e);
        }
        assert_eq!(b, BTreeMap::from([(10, 50)]));
        super::merge(&mut b, 60, 70);
        super::merge(&mut b, 0, 5);
        assert_eq!(b, BTreeMap::from([(0, 5), (10, 50), (60, 70)]));
    }

    /// A buffer placed on a view with no memory behind it gets some, seen by the card; the rest of the view gets none.
    #[test]
    fn a_placed_buffer_gets_memory() {
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::System::Memory::{CreateFileMappingW, FILE_MAP_ALL_ACCESS, MapViewOfFileEx, PAGE_READWRITE, SEC_RESERVE};
        if crate::host::vk().is_none() {
            eprintln!("skipped: no Vulkan card");
            return;
        }
        const AT: u64 = 0x7E_0000_0000;
        const LEN: u64 = 1 << 20;
        // SAFETY: a section of this test's, viewed at a free address of the title window.
        unsafe {
            let section = CreateFileMappingW(INVALID_HANDLE_VALUE, std::ptr::null(), PAGE_READWRITE | SEC_RESERVE, 0, LEN as u32, std::ptr::null());
            assert!(!section.is_null());
            let view = MapViewOfFileEx(section, FILE_MAP_ALL_ACCESS, 0, 0, LEN as usize, AT as *const _);
            assert_eq!(view.Value as u64, AT, "{}", std::io::Error::last_os_error());
        }
        let t = super::title();
        t.reserved(AT, LEN, 0x2040_2000, 0x23, 0x2004);
        t.remapped(AT..AT + LEN);
        t.flush_remaps();
        assert!(!t.card_holds(AT + 0x20000, 0x100), "nothing is there yet");
        assert_eq!(super::peek::<4>(AT + 0x20000), None);
        assert_eq!(super::peek::<2>([7u32, 9].as_ptr() as u64), Some([7, 9]));
        assert_eq!(t.missing_on_card(AT + 0x20100, 0x10000), Some((AT + 0x20000, 0x20000)));
        assert_eq!(t.back_buffer(AT + 0x20100, 0x10000), 0x20000);
        assert_eq!(t.missing_on_card(AT + 0x20100, 0x10000), None, "there at the next submission");
        t.flush_remaps();
        assert_eq!(t.missing_on_card(AT + 0x20100, 0x10000), None);
        assert_eq!(t.missing_on_card(AT + 0x20100, 0x20000), Some((AT + 0x40000, 0x10000)), "its end is not");
        assert_eq!(t.missing_on_card(0x7D_0000_0000, 0x100), None, "not reserved here");
        assert!(t.card_holds(AT + 0x20000, 0x20000));
        assert!(!t.card_holds(AT + 0x10000, 0x100) && !t.card_holds(AT + 0x40000, 0x100));
        assert_eq!(t.back_buffer(AT + 0x20100, 0x10000), 0, "once");
        // A buffer the title only names by address in a view gets memory with the view, as far as the view goes.
        use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::DXGI_FORMAT_R32_TYPELESS};
        let r = D3D12_RESOURCE_DESC { Dimension: D3D12_RESOURCE_DIMENSION_BUFFER, Width: 0x28000, Height: 1, DepthOrArraySize: 1, MipLevels: 1, ..Default::default() };
        #[repr(C)]
        struct Placed(D3D12_SHADER_RESOURCE_VIEW_DESC, u64);
        let buffer = D3D12_BUFFER_SRV { FirstElement: 0, NumElements: 0x18000 / 4, StructureByteStride: 0, Flags: D3D12_BUFFER_SRV_FLAG_RAW };
        let view = Placed(D3D12_SHADER_RESOURCE_VIEW_DESC { Format: DXGI_FORMAT_R32_TYPELESS, ViewDimension: D3D12_SRV_DIMENSION_BUFFER, Shader4ComponentMapping: 0x1688, Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Buffer: buffer } }, AT + 0x60000);
        let mut slot = [0u32; 8];
        crate::obj::placed_view::create_srv(std::ptr::null(), &r, &view.0, slot.as_mut_ptr() as u64);
        t.flush_remaps();
        assert_ne!(slot, [0; 8]);
        assert_eq!(t.missing_on_card(AT + 0x60000, 0x18000), None);
        assert_eq!(t.missing_on_card(AT + 0x60000, 0x30000), Some((AT + 0x80000, 0x10000)));
        // So does one viewed whole, through a view that says nothing of its elements. Looking for what is missing
        // gives nothing.
        assert!(t.missing_on_card(AT + 0xE0000, 0x10000).is_some() && t.missing_on_card(AT + 0xE0000, 0x10000).is_some());
        crate::desc::create::whole_buffer(AT + 0xE0000, 0x10000);
        assert_eq!((t.missing_on_card(AT + 0xE0000, 0x10000), super::peek::<1>(AT + 0xE0000)), (None, Some([0])));
        assert!(t.named(AT + 0x20100, 0x10000) && !t.named(AT + 0xA0000, 0x10000));
        // The title maps other pages under it: they get memory as the first did, and only there.
        // SAFETY: a second section of this test's in the first view's place.
        let section = unsafe {
            use windows_sys::Win32::System::Memory::{MEMORY_MAPPED_VIEW_ADDRESS, UnmapViewOfFile};
            assert_ne!(UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: AT as *mut _ }), 0);
            let section = CreateFileMappingW(INVALID_HANDLE_VALUE, std::ptr::null(), PAGE_READWRITE | SEC_RESERVE, 0, LEN as u32, std::ptr::null());
            assert_eq!(MapViewOfFileEx(section, FILE_MAP_ALL_ACCESS, 0, 0, LEN as usize, AT as *const _).Value as u64, AT);
            section
        };
        t.remapped(AT..AT + LEN);
        assert_eq!(t.missing_on_card(AT + 0x60000, 0x18000), None, "before the next submission too");
        t.flush_remaps();
        assert!(t.card_holds(AT + 0x60000, 0x20000) && t.card_holds(AT + 0x20000, 0x20000));
        assert!(!t.card_holds(AT + 0x80000, 0x100) && !t.card_holds(AT + 0x10000, 0x100));
        // The title shows a page at two addresses. Memory given at the other one is here at once, and nobody said so:
        // the card must still see it once a buffer is named here.
        // SAFETY: a second view of the same section, a page of it given memory.
        unsafe {
            use windows_sys::Win32::System::Memory::{MEM_COMMIT, VirtualAlloc};
            let other = MapViewOfFileEx(section, FILE_MAP_ALL_ACCESS, 0, 0, LEN as usize, std::ptr::null()).Value as u64;
            assert_ne!(other, 0);
            assert!(!VirtualAlloc((other + 0xC0000) as *const _, 0x10000, MEM_COMMIT, PAGE_READWRITE).is_null());
        }
        assert!(super::readable(AT + 0xC0000, AT + 0xD0000) && !t.card_holds(AT + 0xC0000, 0x100));
        t.back_buffer(AT + 0xC0000, 0x10000);
        t.flush_remaps();
        assert!(t.card_holds(AT + 0xC0000, 0x10000), "given memory at its other address");
        // Pages the card holds are whole, until the title gives one of them up.
        assert!(t.whole(AT + 0x20000, AT + 0x40000) && !t.whole(AT + 0x20000, AT + 0x50000));
        t.uncommitted(AT + 0x30000, 0x10000);
        assert!(!t.whole(AT + 0x20000, AT + 0x40000), "a change waits there");
        assert!(t.whole(AT + 0x20000, AT + 0x30000), "none here");
        t.flush_remaps();
        assert!(t.whole(AT + 0x20000, AT + 0x40000), "(the system had kept the page)");
        let counted = [&t.counts().refreshes, &t.counts().refreshed, &t.counts().refresh_us].map(|c| c.load(std::sync::atomic::Ordering::Relaxed));
        assert!(counted.iter().all(|&n| n > 0), "{counted:?}");
    }
}

#[cfg(test)]
mod committed_tests {
    use super::*;

    #[test]
    fn committed_pages_follow_partial_remaps_and_release() {
        let t = TitleMemory::new();
        let index = &t.committed;
        let mut c = t.ranges();
        for base in [0x8000_0000, WINDOW.start, WINDOW.end - 64 * PAGE] {
            t.publish_commits(&mut c, vec![(base, 64 * PAGE)]);
            assert!(index.covers(base, 64 * PAGE));
            t.withdraw(&mut c, &(base + PAGE..base + 3 * PAGE));
            assert!(!index.covers(base + PAGE - 1, 2));
            assert!(index.covers(base + 3 * PAGE, 61 * PAGE));
            t.publish_commits(&mut c, vec![(base + PAGE, PAGE)]);
            assert!(index.covers(base, 2 * PAGE));
            assert!(!index.covers(base, 3 * PAGE));
            t.withdraw(&mut c, &(base..base + 64 * PAGE));
            assert!(!index.covers(base, 1));
        }
        index.update(WINDOW.end - PAGE, WINDOW.end, true);
        index.update(WINDOW.end - PAGE, WINDOW.end + PAGE, false);
        assert!(!index.covers(WINDOW.end - 1, 1));
        assert!(!index.covers(u64::MAX, 5));
        assert!(!index.covers(0, 0));
        let base = WINDOW.start;
        t.publish_commits(&mut c, vec![(base, 128 * PAGE)]);
        assert!(!index.covers(base + 64 * PAGE - 1, 2));
    }

    #[test]
    fn concurrent_buffer_checks_agree() {
        let t = TitleMemory::new();
        let base = WINDOW.start;
        {
            let mut c = t.ranges();
            c.res.insert(base, (1024 * PAGE, Placement::Host));
            t.publish_commits(&mut c, (0..1024).map(|i| (base + i * PAGE, PAGE)).collect());
        }
        std::thread::scope(|scope| {
            for lane in 0..4 {
                let t = &t;
                scope.spawn(move || {
                    for i in 0..50_000 {
                        let at = base + ((i * 31 + lane) % 1024) * PAGE + 12;
                        assert_eq!(t.missing_on_card(at, 256), None);
                    }
                });
            }
        });
        assert_eq!(t.counts.card_waits.load(Ordering::Relaxed), 0, "asked without the lock");
    }
}
