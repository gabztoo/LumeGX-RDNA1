//! What the process's own allocator holds: said in the log, and given back
//! where much was freed.
//!
//! Freed blocks stay with the allocator for a while, and its pages are never
//! full, so it has more committed than is in use. Windows counts all of it
//! against the commit limit. [`line`] says both, beside what the whole
//! process has committed: with the memory line once a minute, as a frame
//! reset of the title's begins and some seconds later ([`reset`]), since it
//! makes and frees much at once. The highest values between two lines come
//! from a look once a second ([`second`]).
//!
//! **Given back at once** ([`give_back`]). The allocator returns freed pages
//! after a delay, on whichever thread frees one next: after a burst that
//! thread stands for tens of milliseconds. So once a frame reset has let its
//! old buffers go, a thread of its own asks for them, once, before the delay
//! is over. The thread that lets the caches go at a refusal
//! (`crate::shortmem`) asks for them too, before those who wait for it ask
//! Windows again. `LARP_HEAP_GIVE_BACK=0`: neither.
//!
//! **Where the commit is** ([`budget_line`]). Every three minutes a line says
//! what of Windows' commit this game takes, sections included, what others
//! take and what is left, and what of the game's is the card's own memory,
//! memory shared with the card and this allocator's, all read at one moment.
//! The Windows heaps are not in it: asking them for their sums (`HeapSummary`)
//! holds each one's lock for tens of milliseconds with as much in them.
//!
//! The binary picks the allocator and says how to ask it ([`backed_by`]);
//! without that (tests, tools) nothing is done or written.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::Relaxed};
use std::time::Duration;

use crate::heaptally::Tally;

/// What the allocator says of itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Figures {
    /// Bytes committed now, and at most since the start.
    pub committed: u64,
    pub most: u64,
    /// After how many ms freed pages go back to the system.
    pub purge_ms: i64,
    /// Whether a page's memory is committed only as its blocks are used.
    pub on_demand: bool,
    /// The allocator and its version.
    pub name: &'static str,
}

/// The binary's global allocator, which counts its blocks too
/// ([`crate::Tallied`]).
pub struct Allocator {
    pub figures: fn() -> Option<Figures>,
    /// Returns the pages freed by any thread to the system now. May take
    /// tens of milliseconds.
    pub give_back: fn(),
}

static BACKING: OnceLock<Allocator> = OnceLock::new();

/// Names the binary's global allocator.
pub fn backed_by(allocator: Allocator) {
    let _ = BACKING.set(allocator);
}

fn figures() -> Option<Figures> {
    BACKING.get().and_then(|a| (a.figures)())
}

/// Freed pages go back to the system now (module notes). Not for a thread
/// that records or presents.
pub(crate) fn give_back() {
    static ON: OnceLock<bool> = OnceLock::new();
    if let Some(a) = BACKING.get()
        && crate::perf_flags::env_bool(&ON, "LARP_HEAP_GIVE_BACK", "the own allocator's freed pages given back at a frame reset and a refusal")
    {
        (a.give_back)();
    }
}

/// The highest looks since the last line: the allocator's bytes and the
/// process's.
static HIGH: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// Whether the thread of a frame reset runs.
static RUNS: AtomicBool = AtomicBool::new(false);
/// How long after a reset let its old buffers go the freed pages are given
/// back: what waits for the card has landed, and the allocator's own delay
/// (a second) is not over.
const GIVE_BACK_AFTER: Duration = Duration::from_millis(500);
/// How long after that the line is written.
const SAY_AFTER: Duration = Duration::from_millis(4_500);

/// The process's commit now and at most since the start, in bytes.
fn process() -> [u64; 2] {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS { cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
    // SAFETY: our own process and a sized structure.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    [c.PagefileUsage as u64, c.PeakPagefileUsage as u64]
}

/// The title's frame reset begins: a line for what was held before it.
pub(crate) fn reset_begins() {
    line("as the title's frame reset begins");
}

/// The frame reset let its old buffers go: what it freed is given back a
/// little later, and a line says what is held then. (Another reset within
/// those seconds has the first one's.)
pub(crate) fn reset_let_go() {
    if BACKING.get().is_none() || RUNS.swap(true, Relaxed) {
        return;
    }
    let run = || {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
        // SAFETY: this thread's own handle.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
        std::thread::sleep(GIVE_BACK_AFTER);
        let committed = || figures().map_or(0, |f| f.committed >> 20);
        let (before, start) = (committed(), std::time::Instant::now());
        give_back();
        tracing::info!(
            "own allocator: freed pages given back after the title's frame reset in {:.1} ms: {before} -> {} MB committed",
            start.elapsed().as_secs_f64() * 1e3,
            committed()
        );
        std::thread::sleep(SAY_AFTER);
        RUNS.store(false, Relaxed);
        line("after the title's frame reset");
    };
    if std::thread::Builder::new().name("larp-heap-back".into()).spawn(run).is_err() {
        RUNS.store(false, Relaxed);
    }
}

/// Once a second (`crate::hostmem::second`).
pub(crate) fn second() {
    let Some(figures) = figures() else { return };
    HIGH[0].fetch_max(figures.committed, Relaxed);
    HIGH[1].fetch_max(process()[0], Relaxed);
}

/// The line (module notes); `when` says at what.
pub(crate) fn line(when: &str) {
    /// The tally and the frames at the last line.
    static LAST: std::sync::Mutex<(Tally, u64)> =
        std::sync::Mutex::new((Tally { asks: 0, live: 0, big: 0, big_bytes: 0 }, 0));
    let Some(figures) = figures() else { return };
    let (tally, frames) = (crate::heaptally::tally(), crate::queue::presented());
    let last = std::mem::replace(&mut *LAST.lock().unwrap_or_else(|e| e.into_inner()), (tally, frames));
    let process = process();
    let now = [figures.committed, process[0]];
    let high = [0, 1].map(|i| HIGH[i].swap(0, Relaxed).max(now[i]));
    tracing::info!("{}", text(when, &figures, high, process, [&last.0, &tally], frames.saturating_sub(last.1)));
    let [allocated, mapped] = [0, 1].map(|i| TITLE_PAGES[i].load(Relaxed).max(0) as u64);
    tracing::info!("{}", title_text(crate::pager::hollow::figures(), crate::mips::given_up_bytes(), [allocated, mapped], shared()));
}

const BUDGET_EVERY: Duration = Duration::from_secs(180);

/// Once a second, with the card's figures just read (the card's own memory and the PC's shared
/// with it: budget and use): the budget's line, where it is due.
pub(crate) fn budget_second(groups: Option<[[u64; 4]; 2]>) {
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.is_some_and(|at| at.elapsed() < BUDGET_EVERY) {
        return;
    }
    let Some(system) = crate::commitmem::budget() else { return };
    *last = Some(std::time::Instant::now());
    tracing::info!(
        "{}",
        budget_text(system, process()[0], shared(), groups.map(|g| g.map(|g| g[1])), figures().map(|f| f.committed))
    );
}

/// The budget's line. `system`: the commit left, its limit, and what is held for a test (out of
/// that limit, and in the process's `sections`); `card`: the card's own memory and the PC's shared
/// with it, in use.
fn budget_text([left, limit, held]: [u64; 3], process: u64, sections: Option<u64>, card: Option<[u64; 2]>, own: Option<u64>) -> String {
    let mb = |b: u64| b >> 20;
    let or_not = |b: Option<u64>| b.map_or_else(|| "not known".to_owned(), |b| format!("{} MB", mb(b)));
    let sections = sections.map(|s| s.saturating_sub(held));
    let game = process + sections.unwrap_or(0);
    format!(
        "commit: this game {} MB (process {}, sections {}); the PC has {} MB left of {}, other programs and Windows {}; in the \
         process: the card's own memory {}, shared with the card {}, own allocator {}{}",
        mb(game),
        mb(process),
        or_not(sections),
        mb(left),
        mb(limit),
        mb(limit.saturating_sub(left).saturating_sub(game)),
        or_not(card.map(|c| c[0])),
        or_not(card.map(|c| c[1])),
        or_not(own),
        if held == 0 { String::new() } else { format!("; {} MB held for a test, not counted here", mb(held)) }
    )
}

/// Bytes of the title's physical pages (the pool of its targets left out, which
/// has no memory): allocated, and committed.
static TITLE_PAGES: [AtomicI64; 2] = [const { AtomicI64::new(0) }; 2];

/// So many bytes more, or fewer, of the title's physical pages are allocated
/// and committed (`larp-hle`, `xmem`).
pub fn title_pages(allocated: i64, committed: i64) {
    TITLE_PAGES[0].fetch_add(allocated, Relaxed);
    TITLE_PAGES[1].fetch_add(committed, Relaxed);
}

/// The commit Windows charges for the process's sections, which its own figure
/// ([`process`]) leaves out; none on a system that does not say.
fn shared() -> Option<u64> {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS_EX2 { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32, ..Default::default() };
    // SAFETY: our own process and a sized structure, which begins as the short form does.
    let said = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut c).cast(), c.cb) } != 0;
    said.then_some(c.SharedCommitUsage)
}

/// The second line: what of the title's memory is committed. `arena` as
/// [`crate::pager::hollow::figures`] has it, `given_up` the bytes of loaded
/// textures' pages emptied since the start, decommitted or not.
fn title_text(arena: [u64; 5], given_up: u64, pages: [u64; 2], shared: Option<u64>) -> String {
    let mb = |b: u64| b >> 20;
    let [committed, holes, emptied, filled, touched] = arena;
    format!(
        "commit of the game's own memory: streaming arena {} MB; emptied and out of the commit now {} MB (since the start {} MB, \
         and {} MB emptied that stay in it; pages committed again for a copy {filled}, for an access {touched}); its physical \
         pages {} MB allocated, {} MB committed; the process's sections {}, which its figure above leaves out",
        mb(committed),
        mb(holes),
        mb(emptied),
        mb(given_up.saturating_sub(emptied)),
        mb(pages[0]),
        mb(pages[1]),
        shared.map_or_else(|| "not known".to_owned(), |b| format!("{} MB", mb(b)))
    )
}

/// `tallies`: at the last line and now, `frames` apart.
fn text(when: &str, figures: &Figures, high: [u64; 2], process: [u64; 2], tallies: [&Tally; 2], frames: u64) -> String {
    let mb = |b: u64| b >> 20;
    let [last, tally] = tallies;
    let each = |of: fn(&Tally) -> u64| of(tally).saturating_sub(of(last)) as f64 / frames.max(1) as f64;
    format!(
        "own allocator{}{when}: {} MB committed (at most {} since the last such line, {} since the start), {} MB in blocks \
         in use, {} MB held and not in use; the whole process {} MB committed (at most {} since the last such line, {} \
         since the start), the allocator's part {:.0} %; a frame, over {frames}: {:.0} blocks made, {:.2} of them of 1 MB \
         or more with {:.2} MB; freed pages go back after {} ms, pages committed {}; {}",
        if when.is_empty() { "" } else { ", " },
        mb(figures.committed),
        mb(high[0]),
        mb(figures.most),
        mb(tally.live),
        mb(figures.committed.saturating_sub(tally.live)),
        mb(process[0]),
        mb(high[1]),
        mb(process[1]),
        100.0 * figures.committed as f64 / process[0].max(1) as f64,
        each(|t| t.asks),
        each(|t| t.big),
        each(|t| t.big_bytes) / (1 << 20) as f64,
        figures.purge_ms,
        if figures.on_demand { "as they are used" } else { "whole" },
        figures.name,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_says_what_is_held_and_not_used_and_what_a_frame_asks_for() {
        const MB: u64 = 1 << 20;
        let figures = Figures { committed: 2500 * MB, most: 3100 * MB, purge_ms: 1000, on_demand: false, name: "an allocator 1" };
        let last = Tally { asks: 1_000, live: 0, big: 10, big_bytes: 10 * MB };
        let tally = Tally { asks: 101_000, live: 2000 * MB, big: 60, big_bytes: 160 * MB };
        let line = text("", &figures, [2600 * MB, 12_000 * MB], [10_000 * MB, 13_000 * MB], [&last, &tally], 100);
        assert_eq!(
            line,
            "own allocator: 2500 MB committed (at most 2600 since the last such line, 3100 since the start), 2000 MB in \
             blocks in use, 500 MB held and not in use; the whole process 10000 MB committed (at most 12000 since the last \
             such line, 13000 since the start), the allocator's part 25 %; a frame, over 100: 1000 blocks made, 0.50 of \
             them of 1 MB or more with 1.50 MB; freed pages go back after 1000 ms, pages committed whole; an allocator 1"
        );
        assert_eq!(
            title_text([1640 * MB, 90 * MB, 150 * MB, 3, 0], 243 * MB, [405 * MB, 305 * MB], Some(440 * MB)),
            "commit of the game's own memory: streaming arena 1640 MB; emptied and out of the commit now 90 MB (since the \
             start 150 MB, and 93 MB emptied that stay in it; pages committed again for a copy 3, for an access 0); its \
             physical pages 405 MB allocated, 305 MB committed; the process's sections 440 MB, which its figure above leaves out"
        );
        assert!(title_text([0; 5], 0, [0; 2], None).contains("sections not known, which"));
        // No frame yet, and none of the process's figures.
        assert!(text("x", &figures, [0; 2], [0; 2], [&last, &tally], 0).starts_with("own allocator, x: 2500 MB"));
    }

    #[test]
    fn the_commit_line_adds_up_to_the_limit_and_leaves_a_tests_part_out() {
        const MB: u64 = 1 << 20;
        let card = Some([6300 * MB, 1200 * MB]);
        assert_eq!(
            budget_text([9000 * MB, 34_000 * MB, 0], 14_600 * MB, Some(600 * MB), card, Some(1900 * MB)),
            "commit: this game 15200 MB (process 14600, sections 600 MB); the PC has 9000 MB left of 34000, other programs \
             and Windows 9800; in the process: the card's own memory 6300 MB, shared with the card 1200 MB, own allocator \
             1900 MB"
        );
        // 12,000 MB held, as sections: neither in the limit nor the game's.
        let test = budget_text([4000 * MB, 22_000 * MB, 12_000 * MB], 14_600 * MB, Some(12_600 * MB), None, None);
        assert!(test.contains("this game 15200 MB") && test.contains("Windows 2800;") && test.ends_with("12000 MB held for a test, not counted here"));
        assert!(test.contains("the card's own memory not known"));
        assert!(budget_text([0; 3], 100 * MB, None, None, None).starts_with("commit: this game 100 MB (process 100, sections not known)"));
    }

    /// What is held for a test is a section mapped nowhere: Windows counts it with the process's.
    #[test]
    fn a_section_mapped_nowhere_is_in_the_processs_figure_of_them() {
        const SIZE: u64 = 512 << 20;
        let Some(before) = shared() else { return };
        let Some(at) = crate::shortmem::commit(SIZE as usize) else { return };
        let with = shared().unwrap();
        // SAFETY: the section just made, mapped nowhere.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(at as _) };
        // (other tests hold and free some of their own meanwhile)
        assert!(with >= before + SIZE / 2, "{before} {with}");
    }
}
