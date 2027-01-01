//! What each of the title's render phases records (`LARP_PHASE_COUNTS=1`): per frame, its
//! draws, mesh dispatches, indirect executions and dispatches, and the time its recording
//! threads spent in it (the title's own work and the layer's, summed over threads, a nested
//! phase's time its own and not its caller's). Printed behind the frame line, heaviest first.
//!
//! The phases are named by the hook on the title's call of a render phase (`apps/larp`
//! `hooks::phase_invoke`, [`enter`] and [`leave`]), which runs on the recording thread itself:
//! the counts are the thread's own until the phase ends, then added to the phase's totals, so a
//! command costs no shared write. What a thread records outside any phase is put under
//! "outside the phases" when a phase starts on it.
//!
//! Where the title's threads only write a list's calls down (`crate::thin`), the list carries the
//! number of the phase it was written in ([`begin`]), and the thread that records it is in that phase
//! for as long ([`Recording`]): the commands, the time and the marks are the phase's there too.
//!
//! For the street's draws by pass: which phase holds the draws worth cutting (the frame costs
//! about 10 us a draw on an i3-10105, `docs`).

use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};

/// The kinds of commands counted.
#[derive(Clone, Copy)]
pub(crate) enum Kind {
    /// `DrawInstanced` and `DrawIndexedInstanced`.
    Draw = 0,
    /// `DispatchMesh` (direct).
    Mesh = 1,
    /// An indirect execution of draws or mesh dispatches.
    Indirect = 2,
    /// `Dispatch`, and indirect executions of dispatches.
    Dispatch = 3,
}
const KINDS: usize = 4;

/// Phase numbers are 8 bits; one more for "outside the phases".
const PHASES: usize = 257;
const OUTSIDE: usize = 256;

/// Whether `LARP_PHASE_COUNTS` is set and not 0.
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_PHASE_COUNTS").is_ok_and(|v| !v.is_empty() && v != "0"))
}

/// The phases' names, by number (from the hook's table).
static NAMES: OnceLock<Vec<&'static str>> = OnceLock::new();

/// The names of the phases by number, once, from the hook that knows them.
pub fn names(names: Vec<&'static str>) {
    let _ = NAMES.set(names);
}

/// Per phase: commands of each kind, nanoseconds, the thread's own cycles (the time it ran,
/// `QueryThreadCycleTime`), and calls.
struct Totals {
    kinds: [AtomicU64; KINDS],
    ns: AtomicU64,
    cycles: AtomicU64,
    calls: AtomicU64,
}

static TOTALS: [Totals; PHASES] = [const {
    Totals {
        kinds: [const { AtomicU64::new(0) }; KINDS],
        ns: AtomicU64::new(0),
        cycles: AtomicU64::new(0),
        calls: AtomicU64::new(0),
    }
}; PHASES];

/// Threads told apart (the first this many that record a phase).
const THREADS: usize = 64;
/// Per thread: its id, its time and cycles inside phases, and its time by phase.
static TIDS: [AtomicU32; THREADS] = [const { AtomicU32::new(0) }; THREADS];
static THREAD_NS: [AtomicU64; THREADS] = [const { AtomicU64::new(0) }; THREADS];
static THREAD_CYCLES: [AtomicU64; THREADS] = [const { AtomicU64::new(0) }; THREADS];
static BY_THREAD: [[AtomicU64; PHASES]; THREADS] = [const { [const { AtomicU64::new(0) }; PHASES] }; THREADS];
static NEXT_SLOT: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// The phase this thread records now.
    static NOW: Cell<usize> = const { Cell::new(OUTSIDE) };
    /// Since when this thread's time goes to [`NOW`] (none before its first phase), and its
    /// cycles then.
    static SINCE: Cell<Option<(std::time::Instant, u64)>> = const { Cell::new(None) };
    /// This thread's commands since [`SINCE`].
    static COUNTS: [Cell<u64>; KINDS] = const { [const { Cell::new(0) }; KINDS] };
    /// This thread's slot in the per-thread sums (`usize::MAX`: none yet; past [`THREADS`]: not
    /// told apart).
    static SLOT: Cell<usize> = const { Cell::new(usize::MAX) };
}

/// The cycles this thread has run (`QueryThreadCycleTime`; counted at the timestamp counter's
/// rate on a host with an invariant one).
pub(crate) fn thread_cycles() -> u64 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn QueryThreadCycleTime(thread: *mut std::ffi::c_void, cycles: *mut u64) -> i32;
    }
    let mut cycles = 0u64;
    // SAFETY: the pseudo-handle of the calling thread and a local to write.
    unsafe { QueryThreadCycleTime(windows_sys::Win32::System::Threading::GetCurrentThread(), &mut cycles) };
    cycles
}

/// This thread's slot, taken at its first phase.
fn slot() -> usize {
    let s = SLOT.get();
    if s != usize::MAX {
        return s;
    }
    let s = NEXT_SLOT.fetch_add(1, Relaxed);
    if s < THREADS {
        // SAFETY: plain query of the calling thread's id.
        TIDS[s].store(unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }, Relaxed);
    }
    SLOT.set(s);
    s
}

/// A command of `kind` recorded on this thread.
#[inline(always)]
pub(crate) fn command(kind: Kind) {
    if on() {
        COUNTS.with(|c| c[kind as usize].set(c[kind as usize].get() + 1));
    }
}

/// The thread's counts and time since [`SINCE`] to the totals of the phase it was in.
fn settle(now: std::time::Instant) {
    let phase = NOW.get();
    let t = &TOTALS[phase];
    COUNTS.with(|c| {
        for (k, cell) in c.iter().enumerate() {
            let n = cell.replace(0);
            if n != 0 {
                t.kinds[k].fetch_add(n, Relaxed);
            }
        }
    });
    let cycles = thread_cycles();
    if let Some((since, since_cycles)) = SINCE.get() {
        let ns = now.saturating_duration_since(since).as_nanos() as u64;
        let ran = cycles.saturating_sub(since_cycles);
        t.ns.fetch_add(ns, Relaxed);
        t.cycles.fetch_add(ran, Relaxed);
        if phase != OUTSIDE {
            let s = slot();
            if s < THREADS {
                THREAD_NS[s].fetch_add(ns, Relaxed);
                THREAD_CYCLES[s].fetch_add(ran, Relaxed);
                BY_THREAD[s][phase].fetch_add(ns, Relaxed);
            }
        }
    }
    SINCE.set(Some((now, cycles)));
}

/// The timestamp counter's ticks a millisecond, measured between two reports.
fn ticks_per_ms() -> Option<f64> {
    static LAST: std::sync::Mutex<Option<(u64, std::time::Instant)>> = std::sync::Mutex::new(None);
    // SAFETY: reading the timestamp counter has no preconditions on x86-64.
    let tsc = unsafe { core::arch::x86_64::_rdtsc() };
    let now = std::time::Instant::now();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let rate = last.and_then(|(t0, i0)| {
        let ms = now.saturating_duration_since(i0).as_secs_f64() * 1e3;
        (ms > 100.0).then(|| tsc.saturating_sub(t0) as f64 / ms)
    });
    *last = Some((tsc, now));
    rate
}

/// A phase started on this thread; what it was in before, for [`leave`].
pub struct Entered(usize);

/// The title calls render phase `id` on this thread.
pub fn enter(id: u32) -> Entered {
    let now = std::time::Instant::now();
    settle(now);
    let id = (id as usize).min(OUTSIDE - 1);
    TOTALS[id].calls.fetch_add(1, Relaxed);
    Entered(NOW.replace(id))
}

/// The phase [`enter`] started ended.
pub fn leave(before: Entered) {
    settle(std::time::Instant::now());
    NOW.set(before.0);
}

/// Phase `id`'s name.
pub(crate) fn name(id: u32) -> String {
    NAMES.get().and_then(|n| n.get(id as usize)).map_or_else(|| format!("phase {id}"), |n| (*n).to_owned())
}

/// Whether the time threads lose inside phases is counted (`LARP_STUTTER`, `LARP_SLOW_FRAMES`).
pub fn timed() -> bool {
    crate::stutter::on()
}

thread_local! {
    /// This thread is inside a phase [`Ran`] counts: one called from it is part of it.
    static INSIDE: Cell<bool> = const { Cell::new(false) };
}

/// A phase from here to the drop, for the late frames' counters: its time, and the part of it the
/// thread did not run. The title's render thread waits for every item and then for every recording
/// thread, so one thread without a processor holds the frame up by its whole wait.
pub struct Ran(Option<(std::time::Instant, u64, u64)>, Option<u32>, u32);

/// The title calls render phase `id` on this thread; nothing is counted unless [`timed`].
pub fn ran(id: u32) -> Ran {
    let before = if crate::slowframes::on() { crate::slowframes::phase(Some(id)) } else { None };
    Ran((timed() && !INSIDE.replace(true)).then(|| (std::time::Instant::now(), timestamp(), thread_cycles())), before, id)
}

impl Drop for Ran {
    fn drop(&mut self) {
        if crate::slowframes::on() {
            crate::slowframes::phase(self.1);
        }
        let Some(since) = self.0 else { return };
        INSIDE.set(false);
        told(self.2, since);
    }
}

/// What a stretch in phase `id` took this thread since `(began, stamp, cycles)`, for the late frames'
/// counters.
fn told(id: u32, (began, stamp, cycles): (std::time::Instant, u64, u64)) {
    let ran = thread_cycles().saturating_sub(cycles);
    let us = began.elapsed().as_micros() as u64;
    crate::stutter::add(crate::stutter::Work::Phases, us);
    let lost = not_run_us(us, timestamp().saturating_sub(stamp), ran);
    if crate::slowframes::on() {
        crate::slowframes::in_phase(id, us, lost);
    }
    if lost >= crate::stutter::HELD_AT_LEAST_US {
        crate::stutter::add(crate::stutter::Work::Held, lost);
    }
}

thread_local! {
    /// The render phase the title runs on this thread, where a hook tells ([`begin`]).
    static TITLE: Cell<Option<u8>> = const { Cell::new(None) };
}

/// The title runs a render phase on this thread, until the drop.
pub struct Began(Option<u8>, #[allow(dead_code)] Option<crate::timeline::Mark>);

/// The title runs render phase `id` on this thread from here to the drop: the lists it writes
/// down meanwhile (`crate::thin`) carry the number to the thread that records them. Only hooks
/// placed for a switch that wants it call this; else no list has a number.
pub fn begin(id: u32) -> Began {
    let id = id.min(255) as u8;
    let before = TITLE.replace(Some(id));
    crate::thin::phase_changed();
    // (Two hooks may name the same call: one row.)
    let row = (before != Some(id)).then(|| crate::timeline::mark(crate::timeline::PHASE, u32::from(id)));
    Began(before, row)
}

impl Drop for Began {
    fn drop(&mut self) {
        TITLE.set(self.0);
        crate::thin::phase_changed();
    }
}

/// The render phase the title runs on this thread.
#[inline]
pub(crate) fn title() -> Option<u8> {
    TITLE.get()
}

/// The render phase whose lists this thread records: the title's own, or that of a written-down stream.
pub(crate) fn here() -> Option<u8> {
    title().or_else(|| u8::try_from(NOW.get()).ok())
}

/// Whether the cycles of recording are kept by phase for [`recorded`].
static ORDERED: AtomicBool = AtomicBool::new(false);
/// Cycles the layer's threads recorded lists of a phase, since [`recorded`] took them.
static RECORDED: [AtomicU64; 256] = [const { AtomicU64::new(0) }; 256];

/// Has the recording of written-down lists counted by phase from now on (`LARP_PHASE_ORDER`).
pub fn count_recording() {
    ORDERED.store(true, Relaxed);
}

/// The cycles threads that ran no phase themselves recorded lists of phase `id`, since the last call.
pub fn recorded(id: usize) -> u64 {
    RECORDED.get(id).map_or(0, |r| r.swap(0, Relaxed))
}

/// The layer's threads that record written-down lists; 0 where the title's own record them.
pub fn recorders() -> u32 {
    crate::thin::recorders() as u32
}

/// A thread at work on a written-down stream (`crate::thin`), and the phase the stream is in: the
/// thread's marks of its phase are the stream's until the drop, then again what they were.
#[derive(Default)]
pub(crate) struct Recording {
    /// The thread's own marks: of the counts, of the card's zones, of the late frames.
    own: Option<(usize, Option<&'static str>, Option<u32>)>,
    /// The phase timed now, and since when.
    since: Option<(u8, (std::time::Instant, u64, u64))>,
}

impl Recording {
    /// The stream goes on in phase `id` (`None`: in none).
    pub(crate) fn phase(&mut self, id: Option<u8>) {
        self.stretch();
        let name = id.and_then(|id| NAMES.get()?.get(usize::from(id)).copied());
        let own = mark(id.map_or(OUTSIDE, usize::from), name, id.map(u32::from));
        self.own.get_or_insert(own);
        // (A thread in a phase of the title's own has this time counted there: [`Ran`], and the
        // order's own measure.)
        if let Some(id) = id
            && title().is_none()
            && (timed() || ORDERED.load(Relaxed))
        {
            self.since = Some((id, (std::time::Instant::now(), timestamp(), thread_cycles())));
        }
    }

    /// Ends the stretch timed now.
    fn stretch(&mut self) {
        let Some((id, since)) = self.since.take() else { return };
        if ORDERED.load(Relaxed) {
            RECORDED[usize::from(id)].fetch_add(thread_cycles().saturating_sub(since.2), Relaxed);
        }
        if timed() {
            told(u32::from(id), since);
        }
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.stretch();
        if let Some((counted, name, id)) = self.own.take() {
            mark(counted, name, id);
        }
    }
}

/// This thread's marks of the phase it records, and what they were.
fn mark(counted: usize, name: Option<&'static str>, id: Option<u32>) -> (usize, Option<&'static str>, Option<u32>) {
    if on() {
        settle(std::time::Instant::now());
    }
    (NOW.replace(counted), crate::cardzones::title_records(name), crate::slowframes::phase(id))
}

pub(crate) fn timestamp() -> u64 {
    // SAFETY: reading the timestamp counter has no preconditions on x86-64.
    unsafe { core::arch::x86_64::_rdtsc() }
}

/// Of `us` microseconds in which the timestamp counter went on by `ticks`, those a thread that ran
/// `ran` cycles did not run.
pub(crate) fn not_run_us(us: u64, ticks: u64, ran: u64) -> u64 {
    if ticks == 0 {
        return 0;
    }
    (us as f64 * (ticks.saturating_sub(ran) as f64 / ticks as f64)) as u64
}

/// Behind the frame line: per frame over `frames`, the phases by time, heaviest first.
pub(crate) fn report(frames: f64) {
    if !on() {
        return;
    }
    let frames = frames.max(1.0);
    let names = NAMES.get();
    let name_of = |phase: usize| names.and_then(|n| n.get(phase)).map_or_else(|| format!("phase {phase}"), |n| (*n).to_owned());
    // Cycles to ms; the first report has no rate yet (its cycles are dropped).
    let rate = ticks_per_ms();
    let ran_ms = |cycles: u64| rate.map_or(0.0, |r| cycles as f64 / r / frames);
    let mut rows: Vec<(f64, String)> = Vec::new();
    let mut all = [0.0f64; KINDS + 1];
    let mut all_ran = 0.0f64;
    for (phase, t) in TOTALS.iter().enumerate() {
        let kinds: Vec<f64> = t.kinds.iter().map(|k| k.swap(0, Relaxed) as f64 / frames).collect();
        let ms = t.ns.swap(0, Relaxed) as f64 / 1e6 / frames;
        let ran = ran_ms(t.cycles.swap(0, Relaxed));
        let calls = t.calls.swap(0, Relaxed) as f64 / frames;
        if ms < 0.05 && kinds.iter().all(|&k| k < 0.5) {
            continue;
        }
        for (k, v) in kinds.iter().enumerate() {
            all[k] += v;
        }
        // (a thread's time outside the phases is mostly its waits for the next one: left out)
        if phase == OUTSIDE {
            rows.push((
                -1.0,
                format!(
                    "outside the phases: {:.0} draws, {:.0} mesh, {:.0} indirect, {:.0} dispatches",
                    kinds[0], kinds[1], kinds[2], kinds[3]
                ),
            ));
            continue;
        }
        all[KINDS] += ms;
        all_ran += ran;
        let name = name_of(phase);
        rows.push((
            ms,
            format!(
                "{name}: {ms:.1} ms, {:.0} draws, {:.0} mesh, {:.0} indirect, {:.0} dispatches, {calls:.1} calls, ran \
                 {ran:.1} ms",
                kinds[0], kinds[1], kinds[2], kinds[3]
            ),
        ));
    }
    // By thread: its time inside phases, the part of it it ran, and its heaviest phases.
    let mut threads: Vec<(f64, String)> = Vec::new();
    for s in 0..NEXT_SLOT.load(Relaxed).min(THREADS) {
        let ms = THREAD_NS[s].swap(0, Relaxed) as f64 / 1e6 / frames;
        let ran = ran_ms(THREAD_CYCLES[s].swap(0, Relaxed));
        let mut by: Vec<(f64, usize)> = BY_THREAD[s]
            .iter()
            .enumerate()
            .map(|(p, a)| (a.swap(0, Relaxed) as f64 / 1e6 / frames, p))
            .filter(|&(ms, _)| ms >= 0.5)
            .collect();
        if ms < 0.5 {
            continue;
        }
        by.sort_by(|a, b| b.0.total_cmp(&a.0));
        let heaviest: Vec<String> = by.iter().take(6).map(|(ms, p)| format!("{} {ms:.1}", name_of(*p))).collect();
        threads.push((
            ms,
            format!("thread {} ({s}): {ms:.1} ms, ran {ran:.1} ms [{}]", TIDS[s].load(Relaxed), heaviest.join(", ")),
        ));
    }
    threads.sort_by(|a, b| b.0.total_cmp(&a.0));
    tracing::info!(
        "render phases by recording thread per frame (LARP_PHASE_COUNTS; time inside phases, the part the thread ran \
         by its cycles; all phases ran {all_ran:.1} ms): {}",
        threads.into_iter().map(|t| t.1).collect::<Vec<_>>().join("; ")
    );
    rows.sort_by(|a, b| b.0.total_cmp(&a.0));
    tracing::info!(
        "render phases per frame (LARP_PHASE_COUNTS; recording threads' time summed): all {:.1} ms, {:.0} draws, {:.0} \
         mesh, {:.0} indirect, {:.0} dispatches; {}",
        all[KINDS],
        all[0],
        all[1],
        all[2],
        all[3],
        rows.into_iter().map(|r| r.1).collect::<Vec<_>>().join("; ")
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recording_has_its_streams_marks_and_leaves_the_threads_own() {
        let now = || (NOW.get(), crate::slowframes::phase(None));
        crate::slowframes::phase(Some(3));
        NOW.set(3);
        {
            let mut r = Recording::default();
            r.phase(Some(67));
            assert_eq!((NOW.get(), crate::slowframes::phase(Some(67))), (67, Some(67)));
            r.phase(Some(45));
            assert_eq!((NOW.get(), crate::slowframes::phase(Some(45))), (45, Some(45)));
            r.phase(None);
            assert_eq!((NOW.get(), crate::slowframes::phase(None)), (OUTSIDE, None));
        }
        assert_eq!(now(), (3, Some(3)));
        // A stream with no phase in it touches nothing.
        NOW.set(5);
        drop(Recording::default());
        assert_eq!(now(), (5, None));
        NOW.set(OUTSIDE);
    }

    #[test]
    fn the_time_of_recording_goes_to_the_phase_unless_the_title_is_in_one_here() {
        let work = || {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(3);
            while std::time::Instant::now() < until {
                std::hint::spin_loop();
            }
        };
        count_recording();
        // (Numbers no other test uses.)
        recorded(201);
        let mut r = Recording::default();
        r.phase(Some(201));
        work();
        r.phase(Some(202));
        drop(r);
        let took = recorded(201);
        assert!(took > 1_000_000, "{took}");
        assert!(recorded(202) < took);
        assert_eq!(recorded(201), 0, "taken once");
        let _title = begin(203);
        let mut r = Recording::default();
        r.phase(Some(201));
        work();
        drop(r);
        assert_eq!(recorded(201), 0, "the phase's own thread counts it itself");
    }

    #[test]
    fn a_thread_that_slept_did_not_run_and_one_that_worked_did() {
        assert_eq!(not_run_us(20_000, 82_000_000, 82_000_000), 0);
        assert_eq!(not_run_us(20_000, 82_000_000, 20_500_000), 15_000);
        assert_eq!(not_run_us(20_000, 82_000_000, 90_000_000), 0, "the two are not read at one moment");
        assert_eq!(not_run_us(5, 0, 0), 0);
        let (stamp, cycles, began) = (timestamp(), thread_cycles(), std::time::Instant::now());
        std::thread::sleep(std::time::Duration::from_millis(30));
        let us = began.elapsed().as_micros() as u64;
        let lost = not_run_us(us, timestamp() - stamp, thread_cycles() - cycles);
        assert!(lost > us / 2, "{lost} of {us}");
    }
}
