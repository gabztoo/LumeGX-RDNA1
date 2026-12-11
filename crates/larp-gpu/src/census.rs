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

/// The pipeline whose bind this thread is in (0: none), for [`part`].
thread_local! {
    static BINDING: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Until dropped, this thread's timed parts ([`part`]) go to `pipeline`.
pub(crate) struct Binding(usize);

/// A bind of `pipeline` begins on this thread (`None` with the census off).
pub(crate) fn binding(pipeline: usize) -> Option<Binding> {
    on().then(|| Binding(BINDING.replace(pipeline)))
}

impl Drop for Binding {
    fn drop(&mut self) {
        BINDING.set(self.0);
    }
}

/// The binds' timed parts by pipeline: nanoseconds and how many.
static PARTS: Mutex<Option<HashMap<(usize, usize), Entry>>> = Mutex::new(None);

/// `nanos` of the timed part `site` ([`crate::list::SITES`], with
/// `LARP_RECORD_TIMES`) of `n` things, in the bind this thread is in.
pub(crate) fn part(site: usize, nanos: u64, n: u64) {
    let pipeline = BINDING.get();
    if pipeline == 0 {
        return;
    }
    let mut parts = PARTS.lock().unwrap_or_else(|e| e.into_inner());
    let e = parts.get_or_insert_with(HashMap::new).entry((pipeline, site)).or_default();
    e.count += n;
    e.nanos += nanos;
}

/// The eight pipelines whose binds took the most time among those over 100 us
/// a bind, each with its bind's timed parts, and every mesh pipeline run as
/// records together.
fn heavy_binds(frames: f64) -> String {
    let taken = PARTS.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
    let mut by: HashMap<String, HashMap<usize, Entry>> = HashMap::new();
    let mut names: HashMap<usize, String> = HashMap::new();
    for ((pipeline, site), e) in taken {
        let name = names.entry(pipeline).or_insert_with(|| programs(pipeline)).clone();
        let s = by.entry(name).or_default().entry(site).or_default();
        s.count += e.count;
        s.nanos += e.nanos;
    }
    let bind = |parts: &HashMap<usize, Entry>| parts.get(&crate::list::SITE_BIND).copied().unwrap_or_default();
    // Every mesh pipeline run as records together: their binds are under 100 us
    // each, but thousands a frame.
    let mut records: HashMap<usize, Entry> = HashMap::new();
    for (_, parts) in by.iter().filter(|(name, _)| name.ends_with("+records")) {
        for (site, e) in parts {
            let s = records.entry(*site).or_default();
            s.count += e.count;
            s.nanos += e.nanos;
        }
    }
    let mut rows: Vec<(String, HashMap<usize, Entry>)> =
        by.into_iter().filter(|(_, parts)| bind(parts).nanos > 100_000 * bind(parts).count.max(1)).collect();
    if bind(&records).count > 0 {
        rows.push(("all mesh pipelines run as records".to_owned(), records));
    }
    rows.sort_by(|a, b| bind(&b.1).nanos.cmp(&bind(&a.1).nanos));
    let rows: Vec<String> = rows
        .iter()
        .take(9)
        .map(|(name, parts)| {
            let mut sites: Vec<(&usize, &Entry)> = parts.iter().filter(|(_, e)| e.nanos > 0).collect();
            sites.sort_by_key(|(site, _)| **site);
            let sites: Vec<String> = sites
                .iter()
                .map(|(site, e)| format!("{} {:.2} ms ({:.1} a frame)", crate::list::SITES[**site], e.nanos as f64 / 1e6 / frames, e.count as f64 / frames))
                .collect();
            format!("{name}: {}", sites.join(", "))
        })
        .collect();
    if rows.is_empty() { "none (they need LARP_RECORD_TIMES=1)".to_owned() } else { rows.join(" | ") }
}

/// Table lists built ([`crate::draw`]'s `stand`), by how (anew, from the list
/// of the fill before, from the shelf): how many, their entries, and how many
/// (and their entries) had the very records of a list built before in the
/// same host list and state, and in the same frame on any list.
static LISTS: [[AtomicU64; 6]; 3] = [const { [const { AtomicU64::new(0) }; 6] }; 3];

thread_local! {
    static LISTS_SEEN: std::cell::RefCell<((u64, u64, u64, u64), std::collections::HashSet<u64>)> =
        std::cell::RefCell::new(((0, 0, 0, 0), std::collections::HashSet::new()));
}
static FRAME_SEEN: Mutex<(u64, Option<std::collections::HashSet<u64>>)> = Mutex::new((0, None));

/// A table list of `entries` entries was built (`how`: 0 anew, 1 from the list
/// before, 2 from the shelf) in the scope `scope` (host list, part, live
/// serial, staged slots moved) from records that hash to `hash`.
pub(crate) fn list_built(scope: (u64, u64, u64, u64), hash: u64, how: usize, entries: u64) {
    let how = how.min(2);
    let in_list = LISTS_SEEN.with_borrow_mut(|(of, seen)| {
        if *of != scope {
            *of = scope;
            seen.clear();
        }
        !seen.insert(hash)
    });
    let frame = crate::frame::current();
    let in_frame = {
        let mut seen = FRAME_SEEN.lock().unwrap_or_else(|e| e.into_inner());
        if seen.0 != frame {
            *seen = (frame, None);
        }
        !seen.1.get_or_insert_with(Default::default).insert(hash)
    };
    let add = |i: usize, n: u64| LISTS[how][i].fetch_add(n, Ordering::Relaxed);
    add(0, 1);
    add(1, entries);
    if in_list {
        add(2, 1);
        add(3, entries);
    }
    if in_frame {
        add(4, 1);
        add(5, entries);
    }
}

fn lists_line(frames: f64) -> String {
    ["anew", "from the list before", "from the shelf"]
        .iter()
        .enumerate()
        .map(|(how, name)| {
            let v: [f64; 6] = std::array::from_fn(|i| LISTS[how][i].swap(0, Ordering::Relaxed) as f64 / frames);
            format!(
                "{name} {:.0} a frame ({:.0} entries), seen before in the same list and state {:.0} ({:.0} entries), in the same frame {:.0} ({:.0} entries)",
                v[0], v[1], v[2], v[3], v[4], v[5]
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Each thread's time in the layer's commands since the last line.
static THREADS: Mutex<Vec<std::sync::Arc<AtomicU64>>> = Mutex::new(Vec::new());

thread_local! {
    static MINE: std::sync::Arc<AtomicU64> = {
        let mine = std::sync::Arc::new(AtomicU64::new(0));
        THREADS.lock().unwrap_or_else(|e| e.into_inner()).push(mine.clone());
        mine
    };
}

/// `nanos` of this thread in one of the layer's commands.
pub(crate) fn thread_time(nanos: u64) {
    MINE.with(|mine| mine.fetch_add(nanos, Ordering::Relaxed));
}

/// The threads' time in the layer's commands a frame, the busiest first.
fn threads_line(frames: f64) -> String {
    let threads = THREADS.lock().unwrap_or_else(|e| e.into_inner());
    let mut ms: Vec<f64> = threads.iter().map(|t| t.swap(0, Ordering::Relaxed) as f64 / 1e6 / frames).filter(|&ms| ms >= 0.05).collect();
    ms.sort_by(|a, b| b.total_cmp(a));
    let all: f64 = ms.iter().sum();
    format!("{} threads, {all:.1} ms together: {}", ms.len(), ms.iter().take(12).map(|ms| format!("{ms:.1}")).collect::<Vec<_>>().join(" "))
}

/// The steps of an indirect execution ([`crate::draw::State::execute_indirect`]),
/// then those of a mesh pipeline run as mesh records, direct, indirect or
/// gathered into a batch (`State::dispatch_mesh_records`,
/// `State::mesh_records_indirect`, `State::defer_mesh`, `State::flush_mesh`).
pub(crate) const STEPS: [&str; 12] = [
    "the gathered mesh executions run first (flush_mesh)",
    "the arguments found (the title's buffer, its counter, the signature)",
    "the arguments bounded (clamped or split into a scratch buffer)",
    "a mesh pipeline run as mesh records (its own passes)",
    "the bind",
    "the driver's call (ExecuteIndirect)",
    "of the mesh records: the indirect arguments' clamp (indirect::mesh_records_args)",
    "of the mesh records: the compute pass's bind (the title's mesh-stage roots as its own)",
    "of the mesh records: the draw's bind (its pipeline, roots, vertex inputs, targets)",
    "of the mesh records: the passes recorded (barriers, records' place, dispatch, draw)",
    "of the mesh records: an execution gathered for a batch (defer_mesh, after its binds)",
    "of the mesh records: a batch run (flush_mesh with executions in it)",
];
pub(crate) const STEP_FLUSH: usize = 0;
pub(crate) const STEP_FIND: usize = 1;
pub(crate) const STEP_BOUND: usize = 2;
pub(crate) const STEP_RECORDS: usize = 3;
pub(crate) const STEP_BIND: usize = 4;
pub(crate) const STEP_CALL: usize = 5;
pub(crate) const STEP_R_CLAMP: usize = 6;
pub(crate) const STEP_R_BIND_CS: usize = 7;
pub(crate) const STEP_R_BIND_DRAW: usize = 8;
pub(crate) const STEP_R_RECORD: usize = 9;
pub(crate) const STEP_R_DEFER: usize = 10;
pub(crate) const STEP_R_FLUSH: usize = 11;

static STEP_NANOS: [AtomicU64; STEPS.len()] = [const { AtomicU64::new(0) }; STEPS.len()];
static STEP_COUNT: [AtomicU64; STEPS.len()] = [const { AtomicU64::new(0) }; STEPS.len()];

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
         the indirect executions' steps: {}; the heaviest binds over 100 us each, by their parts: {}; table lists built: {}; the layer's commands by thread, ms a frame: {}",
        top.join("; "),
        steps.join("; "),
        heavy_binds(frames),
        lists_line(frames),
        threads_line(frames)
    );
}
