//! Windows' commit charge as the layer goes by it: when what is left under
//! the commit limit runs low, the layer lets go of memory it keeps only for
//! speed, so that a commit of the title's or the driver's is not refused
//! (error 1455, the commit limit) and the run does not end there. Mostly on
//! PCs of 16 GB or less, whose page file is small or grows only after a
//! refusal.
//!
//! **The reading.** Once a second ([`second`], from `crate::hostmem`'s), the
//! commit left under today's limit (`GlobalMemoryStatusEx`,
//! `ullAvailPageFile`): one call, no lock. A page file Windows manages grows
//! after a refusal, not before it, so today's limit is the one read.
//!
//! **The levels** ([`step`]), with room between entering and leaving each so
//! that a reading near a threshold does not flap:
//! - [`Pressure::Tight`] under [`TIGHT_UNDER`] left, until over
//!   [`TIGHT_LEFT`]: the kept mip textures at most [`TIGHT_KEPT`]
//!   (`crate::mips`); the empty heaps of placed buffers released once a
//!   second, the spare of each kind too (`crate::heaps::let_go_empty`); host
//!   copies of title memory let go after the shortest idle time, as on a PC
//!   short of physical memory (`crate::shadow`); upload arenas and kept
//!   upload buffers let go as with the card past its target
//!   (`crate::staging`).
//! - [`Pressure::Critical`] under [`CRITICAL_UNDER`] left, until over
//!   [`CRITICAL_LEFT`] (then tight): as tight, and no mip texture kept.
//!
//! Under either threshold the page file is had to grow too
//! (`crate::shortmem::page_file_ahead`, `page_file`): from tight to critical
//! takes a load a few seconds, so the file is asked for before it is needed.
//!
//! Each cut is read where its cache is looked at anyway (one relaxed load),
//! and lifts by itself once the level falls: the caches fill again as the
//! frames ask. Nothing the title or a frame needs is let go.
//!
//! A refusal of something large does not wait for the look: it asks for the
//! critical cuts at once (`crate::shortmem`).

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed};

/// How short the commit left is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub(crate) enum Pressure {
    None = 0,
    Tight = 1,
    Critical = 2,
}

impl Pressure {
    fn from_u8(v: u8) -> Pressure {
        match v {
            1 => Pressure::Tight,
            2 => Pressure::Critical,
            _ => Pressure::None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Pressure::None => "none",
            Pressure::Tight => "tight",
            Pressure::Critical => "critical",
        }
    }
}

const GIB: u64 = 1 << 30;
/// Tight under this much commit left: about what a load commits in a few
/// seconds (the streamed pool's growth, a burst of host copies and uploads),
/// so the caches are let go before the title's own commits are refused.
pub(crate) const TIGHT_UNDER: u64 = 2 * GIB;
/// Back to none over this: a gigabyte over the threshold, more than the
/// caches the cuts let go, so letting them go does not by itself end the
/// level and bring them back at once.
pub(crate) const TIGHT_LEFT: u64 = 3 * GIB;
/// Critical under this: within one burst of the limit.
pub(crate) const CRITICAL_UNDER: u64 = GIB;
/// Back to tight over this.
const CRITICAL_LEFT: u64 = 3 * GIB / 2;

/// The most kept mip textures hold while tight: half of a small card's
/// default ceiling (`crate::mips`, 512 MB at a budget of 8.5 GB or less).
pub(crate) const TIGHT_KEPT: u64 = 256 << 20;

/// The level after one more reading of `left` bytes of commit left, the
/// level having been `level`.
pub(crate) fn step(level: Pressure, left: u64) -> Pressure {
    match level {
        _ if left < CRITICAL_UNDER => Pressure::Critical,
        Pressure::Critical if left <= CRITICAL_LEFT => Pressure::Critical,
        Pressure::Critical if left <= TIGHT_LEFT => Pressure::Tight,
        Pressure::Tight if left <= TIGHT_LEFT => Pressure::Tight,
        Pressure::None if left < TIGHT_UNDER => Pressure::Tight,
        _ => Pressure::None,
    }
}

/// The level now ([`second`]); none with the watch off.
static LEVEL: AtomicU8 = AtomicU8::new(Pressure::None as u8);

/// The level now: one relaxed load, for the caches' looks.
pub(crate) fn level() -> Pressure {
    Pressure::from_u8(LEVEL.load(Relaxed))
}

/// Whether the level is tight or critical.
pub(crate) fn tight() -> bool {
    #[cfg(test)]
    if LEFT.get().is_some() {
        return true;
    }
    level() >= Pressure::Tight
}

/// The ceiling of the kept mip textures at `level`: none at none, [`TIGHT_KEPT`] when tight, 0
/// when critical.
pub(crate) fn kept_cap_at(level: Pressure) -> Option<u64> {
    match level {
        Pressure::None => None,
        Pressure::Tight => Some(TIGHT_KEPT),
        Pressure::Critical => Some(0),
    }
}

/// The idle time after which host copies of title memory go, `normal` being the time by the
/// PC's free physical memory (`crate::host::ram_idle_ms`): the shortest of those while tight.
pub(crate) fn idle_ms_at(level: Pressure, normal: u64) -> u64 {
    if level >= Pressure::Tight { normal.min(SHORTEST_IDLE_MS) } else { normal }
}

/// `crate::host::ram_idle_ms`'s shortest idle time, on a PC short of physical memory.
const SHORTEST_IDLE_MS: u64 = 2_000;

/// Whether the watch is on with `LARP_COMMIT_PRESSURE` `switch`, under Wine (`wine`) or not:
/// `auto` on Windows (Wine's commit figures are not Windows'), `1` anywhere, `0` never.
fn on_for(switch: crate::caps::Switch, wine: bool) -> bool {
    use crate::caps::Switch;
    match switch {
        Switch::Off => false,
        Switch::On => true,
        Switch::Auto => !wine,
    }
}

/// Whether the watch is on ([`second`]); and whether the caches may be cut at
/// all (all but `LARP_COMMIT_PRESSURE=0`).
static WATCHED: AtomicBool = AtomicBool::new(false);
static MAY_CUT: AtomicBool = AtomicBool::new(true);

/// The host refused memory: critical from now until the next reading says
/// otherwise, where there are readings. Whether the caches may be let go for
/// it (`crate::shortmem`).
pub(crate) fn refused() -> bool {
    let may = MAY_CUT.load(Relaxed);
    if may && WATCHED.load(Relaxed) {
        LEVEL.fetch_max(Pressure::Critical as u8, Relaxed);
    }
    may
}

/// Times the commit was found too short ([`note_short`]), and the commit left and the limit in
/// MB at the last: for the notice in play (`crate::pipeline::notice`).
static SHORT: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Memory of `size` bytes was refused: noted where it was for want of commit, and not of the
/// card's memory; for a crash record too. Allocates nothing.
pub(crate) fn note_short(size: u64) {
    note_ask(size, true);
}

/// [`note_short`]; not `refused`: the ask was not made, to leave the driver its part, and no crash
/// record says that Windows refused it.
pub(crate) fn note_ask(size: u64, refused: bool) {
    if let Some([left, limit, _]) = read_system()
        && crate::shortmem::lacks_commit(size, left)
    {
        noted_short(left, limit);
        if refused {
            larp_core::refused::memory(size, left);
        }
    }
}

fn noted_short(left: u64, limit: u64) {
    SHORT[1].store(left >> 20, Relaxed);
    SHORT[2].store(limit >> 20, Relaxed);
    SHORT[0].fetch_add(1, Relaxed);
}

/// [`SHORT`] now.
pub(crate) fn short() -> [u64; 3] {
    SHORT.each_ref().map(|s| s.load(Relaxed))
}

/// The commit left at the first look of the run ([`second`]) and the limit then, in bytes; 0
/// before it, and where the commit is not watched.
static AT_START: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

pub(crate) fn at_start() -> [u64; 2] {
    AT_START.each_ref().map(|s| s.load(Relaxed))
}

/// The commit left, the limit as the run is to take it, and what is held for a test, in bytes.
pub(crate) fn budget() -> Option<[u64; 3]> {
    read().map(|[left, limit, _]| [left, limit, HELD.bytes.load(Relaxed)])
}

/// The commit left now, in bytes; 0 where it cannot be read.
pub(crate) fn left() -> u64 {
    #[cfg(test)]
    if let Some(left) = LEFT.get() {
        return left;
    }
    read().map_or(0, |r| r[0])
}

/// The commit left and the limit, in bytes; 0 where they cannot be read.
pub(crate) fn left_of() -> [u64; 2] {
    read().map_or([0; 2], |[left, limit, _]| [left, limit])
}

#[cfg(test)]
thread_local! {
    /// The commit left as this thread's test has it.
    static LEFT: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// This thread finds `left` bytes of commit left, on a PC that is watched; `None`: as it is.
#[cfg(test)]
pub(crate) fn left_for_test(left: Option<u64>) {
    LEFT.set(left);
    crate::shortmem::forget_streamed();
}

/// [`left_for_test`] with what was refused before kept.
#[cfg(test)]
pub(crate) fn set_left_for_test(left: u64) {
    LEFT.set(Some(left));
}

/// Whether the commit is watched ([`second`]).
pub(crate) fn watched() -> bool {
    #[cfg(test)]
    if LEFT.get().is_some() {
        return true;
    }
    WATCHED.load(Relaxed)
}

/// For tests on a PC with more memory: commit held by the process and never
/// touched, so that the rest of the run meets the limits of a smaller PC,
/// refusals and all. `LARP_TEST_COMMIT_LIMIT` (MB): what is held is the
/// system's limit less this, more when a page file grows (as a fixed one). The
/// layer then never has the page file grown itself ([`page_file_is_fixed`]),
/// and what is held never has either;
/// `LARP_TEST_COMMIT_HELD` (MB): held once at the start, and a page file
/// grows as it does.
struct Held {
    limit: Option<u64>,
    bytes: AtomicU64,
}

/// [`page_file_is_fixed`]: a flag, as it is read where an allocation failed.
static FIXED: AtomicBool = AtomicBool::new(false);

/// Whether the run is to find a page file of a fixed size
/// (`LARP_TEST_COMMIT_LIMIT`): the layer does nothing that has it grow.
pub(crate) fn page_file_is_fixed() -> bool {
    FIXED.load(Relaxed)
}

static HELD: std::sync::LazyLock<Held> = std::sync::LazyLock::new(|| {
    let mb = |name| std::env::var(name).ok().and_then(|v| v.trim().parse::<u64>().ok()).map(|mb| mb << 20);
    let held = Held { limit: mb("LARP_TEST_COMMIT_LIMIT"), bytes: 0.into() };
    if let Some(bytes) = mb("LARP_TEST_COMMIT_HELD") {
        held.hold(bytes);
    }
    if let (Some(limit), Some([left, now, _])) = (held.limit, read_system()) {
        FIXED.store(true, Relaxed);
        tracing::warn!("test: a commit limit of {} MB; the layer has no page file grown", limit >> 20);
        held.hold(held_more(now.saturating_sub(limit), left));
    }
    held
});

/// How much of `wanted` bytes is held with `left` of commit: all but 1 GB of what is left at most.
/// (More at once is refused, and the run then met no limit; or it has the page file grow.)
fn held_more(wanted: u64, left: u64) -> u64 {
    let more = wanted.min(left.saturating_sub(1 << 30));
    if more < 64 << 20 { 0 } else { more }
}

impl Held {
    /// Holds `bytes` more, for the rest of the run.
    fn hold(&self, bytes: u64) {
        if bytes == 0 {
            return;
        }
        let done = crate::shortmem::commit(bytes as usize).is_some();
        if done {
            self.bytes.fetch_add(bytes, Relaxed);
        }
        tracing::warn!("test: {} MB of commit held{}", bytes >> 20, if done { "" } else { ": refused" });
    }
}

/// The physical memory and the commit free now, in bytes; `None` where it cannot be read.
pub(crate) fn free() -> Option<[u64; 2]> {
    Some([crate::host::available_physical_ram()?, read()?[0]])
}

/// [`read_system`] as the run is to take it ([`Held`]).
fn read() -> Option<[u64; 3]> {
    let held = HELD.bytes.load(Relaxed);
    read_system().map(|[left, limit, ram]| [left, limit.saturating_sub(held), ram])
}

/// The commit left under today's limit, the limit and the PC's physical memory, in bytes.
fn read_system() -> Option<[u64; 3]> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: plain data the call fills in.
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: a sized structure.
    (unsafe { GlobalMemoryStatusEx(&mut m) } != 0).then_some([m.ullAvailPageFile, m.ullTotalPageFile, m.ullTotalPhys])
}

/// Once a second: the reading, the level, and while tight the empty heaps of placed buffers let
/// go. A change of level is said (a rise as a warning, with what is cut).
pub(crate) fn second() {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let on = *ON.get_or_init(|| {
        let switch = crate::caps::Switch::from_env_or("LARP_COMMIT_PRESSURE", crate::caps::Switch::Auto);
        let wine = crate::host::on_wine();
        let on = on_for(switch, wine);
        let figures = read().map_or_else(
            || "no reading".to_owned(),
            |[left, limit, ram]| {
                format!("{} MB of commit left of a limit of {} MB, {} MB of physical memory", left >> 20, limit >> 20, ram >> 20)
            },
        );
        crate::caps::said(
            "caches let go when the commit left is low (LARP_COMMIT_PRESSURE)",
            "LARP_COMMIT_PRESSURE",
            on,
            &format!("{}; {figures}", if wine { "Wine's commit figures are not Windows'" } else { "Windows" }),
        );
        WATCHED.store(on, Relaxed);
        MAY_CUT.store(switch != crate::caps::Switch::Off, Relaxed);
        if switch != crate::caps::Switch::Off {
            crate::shortmem::start();
        }
        on
    });
    if !on {
        return;
    }
    let Some([left, limit, _]) = read() else { return };
    if AT_START[1].load(Relaxed) == 0 {
        AT_START[0].store(left, Relaxed);
        AT_START[1].store(limit, Relaxed);
    }
    if let Some(most) = HELD.limit {
        HELD.hold(held_more(limit.saturating_sub(most), left));
    }
    if left < CRITICAL_UNDER {
        noted_short(left, limit);
        crate::shortmem::page_file(0);
    } else {
        if left < TIGHT_UNDER {
            crate::shortmem::page_file_ahead();
        }
        if left > CRITICAL_LEFT {
            crate::shortmem::take_reserve();
        }
    }
    let was = level();
    let now = step(was, left);
    if now != was {
        LEVEL.store(now as u8, Relaxed);
        let mb = |b: u64| b >> 20;
        let cuts = match now {
            Pressure::None => "the caches fill again as before".to_owned(),
            Pressure::Tight => format!(
                "kept mip textures at most {} MB, empty heaps of placed buffers let go, host copies of title memory let go \
                 after {} s idle, idle upload memory let go",
                mb(TIGHT_KEPT),
                SHORTEST_IDLE_MS / 1000
            ),
            Pressure::Critical => "no kept mip textures, and the tight cuts".to_owned(),
        };
        let line = format!(
            "commit pressure: {} (was {}): {} MB of commit left of a limit of {} MB; {cuts} (LARP_COMMIT_PRESSURE=0 leaves \
             the caches as they are)",
            now.name(),
            was.name(),
            mb(left),
            mb(limit)
        );
        if now > was {
            tracing::warn!("{line}");
        } else {
            tracing::info!("{line}");
        }
    }
    if now >= Pressure::Tight {
        let [heaps, bytes] = crate::heaps::let_go_empty();
        if heaps > 0 {
            tracing::debug!("commit pressure: {heaps} empty heaps of placed buffers let go ({} MB)", bytes >> 20);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::caps::Switch;

    const MB: u64 = 1 << 20;

    /// The levels after each reading of `left` MB, from none.
    fn walk(left: &[u64]) -> Vec<Pressure> {
        let mut level = Pressure::None;
        left.iter()
            .map(|&l| {
                level = step(level, l * MB);
                level
            })
            .collect()
    }

    #[test]
    fn a_page_file_that_grew_past_what_is_left_is_held_but_for_a_gigabyte() {
        const GB: u64 = 1 << 30;
        assert_eq!(super::held_more(2 * GB, 10 * GB), 2 * GB);
        assert_eq!(super::held_more(13 * GB, 12 * GB), 11 * GB);
        assert_eq!(super::held_more(13 * GB, GB / 2), 0);
        assert_eq!(super::held_more(0, 12 * GB), 0);
    }

    #[test]
    fn plenty_of_commit_left_is_no_pressure() {
        assert_eq!(walk(&[16_000, 8_000, 3_000, 2_048]), [Pressure::None; 4]);
    }

    #[test]
    fn tight_under_2_gib_and_left_only_over_3() {
        use Pressure::{None, Tight};
        assert_eq!(walk(&[4_000, 2_047, 2_500, 3_072, 3_073]), [None, Tight, Tight, Tight, None]);
        // Back near the threshold after leaving: none until under 2 GiB again.
        assert_eq!(walk(&[2_047, 3_100, 2_100, 2_047]), [Tight, None, None, Tight]);
    }

    #[test]
    fn critical_under_1_gib_and_left_only_over_1_5() {
        use Pressure::{Critical, None, Tight};
        assert_eq!(walk(&[1_023, 1_400, 1_536, 1_537, 2_000, 3_073]), [Critical, Critical, Critical, Tight, Tight, None]);
        // Straight from critical to none when much is freed at once.
        assert_eq!(walk(&[500, 8_000]), [Critical, None]);
        // Tight to critical and back.
        assert_eq!(walk(&[1_900, 900, 1_600, 1_100, 999]), [Tight, Critical, Tight, Tight, Critical]);
    }

    #[test]
    fn a_reading_that_hovers_at_a_threshold_does_not_flap() {
        let hover = [2_040, 2_060, 2_040, 2_060, 2_040, 2_060];
        assert_eq!(walk(&hover), [Pressure::Tight; 6]);
        let hover = [1_020, 1_030, 1_020, 1_030];
        assert_eq!(walk(&hover), [Pressure::Critical; 4]);
    }

    #[test]
    fn each_level_says_what_the_caches_keep() {
        assert_eq!(kept_cap_at(Pressure::None), Option::None);
        assert_eq!(kept_cap_at(Pressure::Tight), Some(256 * MB));
        assert_eq!(kept_cap_at(Pressure::Critical), Some(0));
        assert_eq!(idle_ms_at(Pressure::None, 10_000), 10_000);
        assert_eq!(idle_ms_at(Pressure::Tight, 10_000), 2_000);
        assert_eq!(idle_ms_at(Pressure::Critical, 5_000), 2_000);
        // Never longer than the time the PC's physical memory already asks for.
        assert_eq!(idle_ms_at(Pressure::Tight, 2_000), 2_000);
    }

    #[test]
    fn on_by_default_on_windows_and_the_switch_says_it() {
        assert!(on_for(Switch::Auto, false));
        assert!(!on_for(Switch::Auto, true));
        assert!(!on_for(Switch::Off, false));
        assert!(on_for(Switch::On, true));
    }
}

#[cfg(test)]
mod card {
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::*;
    use windows::core::Interface;

    /// The system's commit charge and this process's, in MB.
    fn charge() -> [i64; 2] {
        use windows_sys::Win32::System::ProcessStatus::*;
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        // SAFETY: plain structures the calls fill in.
        unsafe {
            let mut p: PERFORMANCE_INFORMATION = std::mem::zeroed();
            GetPerformanceInfo(&mut p, size_of_val(&p) as u32);
            let mut m: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
            GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut m).cast(), size_of_val(&m) as u32);
            [(p.CommitTotal * p.PageSize >> 20) as i64, (m.PrivateUsage >> 20) as i64]
        }
    }

    /// What the driver commits as lists are recorded, in how large steps: printed. (With 26 lists at
    /// once, as many allocators as the layer has alive in play.)
    #[test]
    #[ignore = "makes a device; run alone with --nocapture"]
    fn what_recording_commits() {
        let host = crate::host::host().unwrap();
        let d = &host.device;
        let private = || {
            use windows_sys::Win32::System::ProcessStatus::*;
            // SAFETY: a plain structure the call fills in.
            unsafe {
                let mut m: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
                let me = windows_sys::Win32::System::Threading::GetCurrentProcess();
                GetProcessMemoryInfo(me, (&raw mut m).cast(), size_of_val(&m) as u32);
                (m.PrivateUsage >> 10) as i64
            }
        };
        // SAFETY: plain creation, and lists that are never sent.
        unsafe {
            let desc = crate::poolheap::buffer_desc(1 << 20);
            let card = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            let mut b: [Option<ID3D12Resource>; 2] = [None, None];
            for b in &mut b {
                d.CreateCommittedResource(&card, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, b).unwrap();
            }
            let (from, to) = (b[0].clone().unwrap(), b[1].clone().unwrap());
            let start = private();
            let lists: Vec<(ID3D12CommandAllocator, ID3D12GraphicsCommandList)> = (0..26)
                .map(|_| {
                    let a: ID3D12CommandAllocator = d.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
                    let l = d.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &a, None).unwrap();
                    (a, l)
                })
                .collect();
            println!("26 allocators and lists: {} KB", private() - start);
            for round in ["first", "again, allocators reset"] {
                let (before, mut last, mut most, mut steps) = (private(), private(), 0, 0);
                for n in 0..20_000u64 {
                    for (_, l) in &lists {
                        l.CopyBufferRegion(&to, n * 16 % 65536, &from, n * 16 % 65536, 16);
                    }
                    let now = private();
                    if now > last {
                        (most, steps) = (most.max(now - last), steps + 1);
                    }
                    last = now;
                }
                println!("520,000 copies, {round}: {} KB in {steps} steps, the largest {most} KB", last - before);
                let before = private();
                for (_, l) in &lists {
                    l.Close().unwrap();
                }
                println!("their closes: {} KB", private() - before);
                for (a, l) in &lists {
                    a.Reset().unwrap();
                    l.Reset(a, None).unwrap();
                }
            }
        }
    }

    /// What each kind of the card's memory takes of the commit limit: printed.
    #[test]
    #[ignore = "makes a device; run alone with --nocapture"]
    fn what_card_memory_commits() {
        let host = crate::host::host().unwrap();
        let d = &host.device;
        let mut last = charge();
        let mut said = |what: &str| {
            std::thread::sleep(std::time::Duration::from_millis(1500));
            let now = charge();
            println!("{what:<58} system {:+6} MB, process {:+6} MB", now[0] - last[0], now[1] - last[1]);
            last = now;
        };
        said("nothing");
        let heap = |kind, bytes: u64, flags| {
            let desc = D3D12_HEAP_DESC {
                SizeInBytes: bytes,
                Properties: D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() },
                Alignment: 0,
                Flags: flags,
            };
            let mut out: Option<ID3D12Heap> = None;
            // SAFETY: a plain call.
            let r = unsafe { d.CreateHeap(&desc, &mut out) };
            if r.is_err() {
                println!("refused {r:?}");
            }
            out
        };
        const GB: u64 = 1 << 30;
        let bufs = D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS;
        let a = heap(D3D12_HEAP_TYPE_DEFAULT, 2 * GB, bufs);
        said("2 GB heap on the card");
        let b = heap(D3D12_HEAP_TYPE_DEFAULT, 2 * GB, bufs | D3D12_HEAP_FLAG_CREATE_NOT_ZEROED);
        said("2 GB more, not zeroed");
        let p: ID3D12Pageable = b.as_ref().unwrap().cast().unwrap();
        // SAFETY: plain calls on live objects.
        unsafe { d.Evict(&[Some(p.clone())]).unwrap() };
        said("those 2 GB evicted");
        unsafe { d.MakeResident(&[Some(p.clone())]).unwrap() };
        said("those 2 GB resident again");
        let c = heap(D3D12_HEAP_TYPE_UPLOAD, GB, bufs);
        said("1 GB upload heap");
        let g = heap(D3D12_HEAP_TYPE_GPU_UPLOAD, GB, bufs);
        said("1 GB upload heap on the card");
        let f = heap(D3D12_HEAP_TYPE_DEFAULT, 2 * GB, bufs | D3D12_HEAP_FLAG_CREATE_NOT_RESIDENT);
        said("2 GB heap on the card, not resident");
        // SAFETY: as above.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
            let adapter: IDXGIAdapter3 = factory.EnumAdapterByLuid(d.GetAdapterLuid()).unwrap();
            println!("{:?}", adapter.SetVideoMemoryReservation(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, 3 * GB));
            said("3 GB of the card reserved");
            adapter.SetVideoMemoryReservation(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, 0).unwrap();
            said("the reservation given up");
        }
        let mut desc = crate::poolheap::buffer_desc(4 * GB);
        desc.Flags = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        let mut r: Option<ID3D12Resource> = None;
        // SAFETY: as above.
        unsafe { d.CreateReservedResource(&desc, D3D12_RESOURCE_STATE_COMMON, None, &mut r).unwrap() };
        said("a 4 GB reserved buffer without tiles");
        drop(f);
        said("the heap not resident released");
        drop((b, p));
        said("2 GB released");
        drop((a, c, g, r));
        said("all released");
    }
}
