//! `LARP_CENSUS=1` (a diagnostic switch): which programs the layer's time in
//! the title's draws, dispatches and indirect executions goes to, and where
//! an indirect execution's time goes.
//!
//! The street on the RX 5700 XT is bound by the processor: the layer's
//! recording is some 180 ms a frame summed over the title's threads, with
//! 1,223 dispatches (43.7 us each) and 5,205 indirect executions (16.6 us
//! each) the largest parts (`LARP_RECORD_TIMES`, the A/B of 09/12/2026). The
//! census says by which pipelines, to find what can be left out (passes that
//! feed or read ray tracing, which misses on this card) and what to batch.
//!
//! Every ten seconds the log has one line: the commands by pipeline (each
//! stage's program, `stage:hash`, joined by `+`; `records` for a mesh
//! pipeline run as mesh records), the forty heaviest, with their count and
//! time a frame; and the indirect executions' steps. Off: one flag read a
//! command. On: two clock reads and a lock a command (the times it gives
//! are a little higher than without it).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use crate::object::This;

pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_CENSUS").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!("census: the commands' time by pipeline and the indirect executions' steps, every 10 s (LARP_CENSUS)");
        }
        on
    })
}

/// The command kinds counted ([`crate::list::SITES`]): draws, indexed draws,
/// dispatches, mesh dispatches, indirect executions.
pub(crate) fn wanted(site: usize) -> bool {
    use crate::list::{SITE_DISPATCH, SITE_DRAW, SITE_INDEXED, SITE_INDIRECT, SITE_MESH};
    on() && matches!(site, SITE_DRAW | SITE_INDEXED | SITE_DISPATCH | SITE_MESH | SITE_INDIRECT)
}

#[derive(Default, Clone, Copy)]
struct Entry {
    count: u64,
    nanos: u64,
}

static BY: Mutex<Option<HashMap<(usize, usize), Entry>>> = Mutex::new(None);

/// A command of kind `site` with the pipeline `pipeline` bound, begun at `started`.
pub(crate) fn note(site: usize, pipeline: usize, started: Instant) {
    let nanos = started.elapsed().as_nanos() as u64;
    let mut by = BY.lock().unwrap_or_else(|e| e.into_inner());
    let e = by.get_or_insert_with(HashMap::new).entry((site, pipeline)).or_default();
    e.count += 1;
    e.nanos += nanos;
}

/// The steps of an indirect execution ([`crate::draw::State::execute_indirect`]).
pub(crate) const STEPS: [&str; 6] = [
    "the gathered mesh executions run first (flush_mesh)",
    "the arguments found (the title's buffer, its counter, the signature)",
    "the arguments bounded (clamped or split into a scratch buffer)",
    "a mesh pipeline run as mesh records (its own passes)",
    "the bind",
    "the driver's call (ExecuteIndirect)",
];
pub(crate) const STEP_FLUSH: usize = 0;
pub(crate) const STEP_FIND: usize = 1;
pub(crate) const STEP_BOUND: usize = 2;
pub(crate) const STEP_RECORDS: usize = 3;
pub(crate) const STEP_BIND: usize = 4;
pub(crate) const STEP_CALL: usize = 5;

static STEP_NANOS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
static STEP_COUNT: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// The time from one step's end to the next's (`None` with the census off).
pub(crate) struct Laps(Option<Instant>);

impl Laps {
    pub(crate) fn start() -> Laps {
        Laps(on().then(Instant::now))
    }

    /// The time since the last lap goes to `step`.
    pub(crate) fn lap(&mut self, step: usize) {
        if let Some(at) = self.0 {
            let now = Instant::now();
            STEP_NANOS[step].fetch_add(now.duration_since(at).as_nanos() as u64, Ordering::Relaxed);
            STEP_COUNT[step].fetch_add(1, Ordering::Relaxed);
            self.0 = Some(now);
        }
    }

    /// Restarts the clock without counting (time no step owns).
    pub(crate) fn skip(&mut self) {
        if self.0.is_some() {
            self.0 = Some(Instant::now());
        }
    }
}

/// The frames since the last line, and when it was.
static PERIOD: Mutex<(f64, Option<Instant>)> = Mutex::new((0.0, None));

/// A pipeline's programs, `stage:hash` joined by `+` (`records`: run as mesh records).
fn programs(pipeline: usize) -> String {
    match crate::pipeline::host_pipeline(pipeline as This) {
        Some(p) => {
            let mut s: Vec<String> = p.stages.iter().map(|st| format!("{}:{}", st.shader.stage, st.shader.hash)).collect();
            if p.records.is_some() {
                s.push("records".to_owned());
            }
            if s.is_empty() { "no stage".to_owned() } else { s.join("+") }
        }
        None => format!("pipeline {pipeline:#x} (none made)"),
    }
}

/// Called with each frame report (`frames` since the last one): one line
/// every ten seconds.
pub(crate) fn report(frames: f64) {
    if !on() {
        return;
    }
    let mut period = PERIOD.lock().unwrap_or_else(|e| e.into_inner());
    period.0 += frames;
    let since = *period.1.get_or_insert_with(Instant::now);
    if since.elapsed().as_secs() < 10 || period.0 < 1.0 {
        return;
    }
    let frames = period.0;
    *period = (0.0, Some(Instant::now()));
    drop(period);
    let taken = BY.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
    let mut rows: Vec<(usize, String, Entry)> = taken.into_iter().map(|((site, p), e)| (site, programs(p), e)).collect();
    // The same programs in several pipelines: summed.
    let mut summed: HashMap<(usize, String), Entry> = HashMap::new();
    for (site, prog, e) in rows.drain(..) {
        let s = summed.entry((site, prog)).or_default();
        s.count += e.count;
        s.nanos += e.nanos;
    }
    let mut rows: Vec<((usize, String), Entry)> = summed.into_iter().collect();
    let all_ms: f64 = rows.iter().map(|(_, e)| e.nanos as f64).sum::<f64>() / 1e6 / frames;
    rows.sort_by(|a, b| b.1.nanos.cmp(&a.1.nanos));
    let top: Vec<String> = rows
        .iter()
        .take(40)
        .map(|((site, prog), e)| {
            format!(
                "{} {} {:.2} ms ({:.0} a frame, {:.1} us each)",
                crate::list::SITES[*site],
                prog,
                e.nanos as f64 / 1e6 / frames,
                e.count as f64 / frames,
                e.nanos as f64 / 1e3 / e.count.max(1) as f64
            )
        })
        .collect();
    let steps: Vec<String> = STEPS
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let ns = STEP_NANOS[i].swap(0, Ordering::Relaxed);
            let n = STEP_COUNT[i].swap(0, Ordering::Relaxed);
            format!("{name} {:.2} ms ({:.0} a frame, {:.1} us each)", ns as f64 / 1e6 / frames, n as f64 / frames, ns as f64 / 1e3 / n.max(1) as f64)
        })
        .collect();
    tracing::info!(
        frames = frames as u64,
        pipelines = rows.len(),
        "census (LARP_CENSUS): {all_ms:.1} ms a frame in draws, dispatches and indirect executions; the heaviest forty: {}; \
         the indirect executions' steps: {}",
        top.join("; "),
        steps.join("; ")
    );
}
