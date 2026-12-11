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
//! For the street's draws by pass: which phase holds the draws worth cutting (the frame costs
//! about 10 us a draw on an i3-10105, `docs`).

use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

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

/// Per phase: commands of each kind, nanoseconds, and calls.
struct Totals {
    kinds: [AtomicU64; KINDS],
    ns: AtomicU64,
    calls: AtomicU64,
}

static TOTALS: [Totals; PHASES] = [const {
    Totals { kinds: [const { AtomicU64::new(0) }; KINDS], ns: AtomicU64::new(0), calls: AtomicU64::new(0) }
}; PHASES];

thread_local! {
    /// The phase this thread records now.
    static NOW: Cell<usize> = const { Cell::new(OUTSIDE) };
    /// Since when this thread's time goes to [`NOW`] (none before its first phase).
    static SINCE: Cell<Option<std::time::Instant>> = const { Cell::new(None) };
    /// This thread's commands since [`SINCE`].
    static COUNTS: [Cell<u64>; KINDS] = const { [const { Cell::new(0) }; KINDS] };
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
    if let Some(since) = SINCE.get() {
        t.ns.fetch_add(now.saturating_duration_since(since).as_nanos() as u64, Relaxed);
    }
    SINCE.set(Some(now));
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

/// Behind the frame line: per frame over `frames`, the phases by time, heaviest first.
pub(crate) fn report(frames: f64) {
    if !on() {
        return;
    }
    let frames = frames.max(1.0);
    let names = NAMES.get();
    let mut rows: Vec<(f64, String)> = Vec::new();
    let mut all = [0.0f64; KINDS + 1];
    for (phase, t) in TOTALS.iter().enumerate() {
        let kinds: Vec<f64> = t.kinds.iter().map(|k| k.swap(0, Relaxed) as f64 / frames).collect();
        let ms = t.ns.swap(0, Relaxed) as f64 / 1e6 / frames;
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
        let name = names.and_then(|n| n.get(phase)).map_or_else(|| format!("phase {phase}"), |n| (*n).to_owned());
        rows.push((
            ms,
            format!(
                "{name}: {ms:.1} ms, {:.0} draws, {:.0} mesh, {:.0} indirect, {:.0} dispatches, {calls:.1} calls",
                kinds[0], kinds[1], kinds[2], kinds[3]
            ),
        ));
    }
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
