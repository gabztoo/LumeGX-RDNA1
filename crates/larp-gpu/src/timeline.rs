//! `LARP_FRAME_TIMELINE=1` (a diagnostic switch, nothing changes in what the layer does): the
//! frame's wall-clock timeline as the layer sees it, with one clock read at each end of a few
//! hundred events a frame and none of the title's draws timed one by one.
//!
//! The frame is delimited by the title's frame heap flip (`apps/larp` `heap_events::flipping`, on
//! the update thread): frame k is what happens from the start of flip k to the start of flip k+1;
//! each event carries the number of flips begun when it began (its tag). The flip is where the
//! update thread hands the tick's frame to the render side, so the render side's recording of
//! frame k begins after flip k and may run on while the update thread ticks k+1.
//!
//! Events: the update thread's tick and flip spans; each record thread's lists from `reset` to
//! `close` with the commands they took and the time the thread was inside a layer hook; the
//! submit side's places and stages (`crate::submitzones`) and its waits. Every event goes to a
//! file (`LARP_FRAME_TIMELINE_FILE`, else `frame-timeline.csv` in `LARP_DATA_DIR` or the temp
//! folder; 1 GB at most, [`FILE_MOST`]), and the frame-rate line is followed by a line of means and p90 per frame in ms.

use std::cell::Cell;
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

pub(crate) mod links;

#[inline]
pub(crate) fn on() -> bool {
    #[cfg(test)]
    if tests::HERE.get() {
        return true;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_FRAME_TIMELINE").is_ok_and(|v| v.trim() == "1"))
}

/// Nanoseconds since the first look.
pub fn now() -> u64 {
    static FIRST: OnceLock<Instant> = OnceLock::new();
    FIRST.get_or_init(Instant::now).elapsed().as_nanos() as u64
}

pub const TICK: u8 = 0;
pub const FLIP: u8 = 1;
pub const LIST: u8 = 2;
pub const PLACE: u8 = 3;
pub const STAGE: u8 = 4;
pub const WITHIN: u8 = 5;
/// A render phase of the title on the thread that runs it, its number the row's `arg`
/// (`crate::phases::begin`): the lists between its ends on that thread are the phase's.
pub const PHASE: u8 = 6;
/// A job of the title's that took 0.3 ms or more, on the thread that ran it: `arg` its function as an
/// offset in the image; `extra` its processor time in microseconds (the high 32 bits) and the table
/// of functions of its group (the low ones, as in the row of the wait for that group; 0 for a part
/// of a job that was split, [`part_done`]).
pub const JOB: u8 = 7;
/// The job of a group that ended last before a wait for the group did, however short, as [`JOB`].
/// One ended by another thread than the one that ran it has no length.
pub const JOB_LAST: u8 = 8;

#[derive(Clone, Copy)]
struct Ev {
    t0: u64,
    t1: u64,
    tag: u64,
    tid: u32,
    kind: u8,
    arg: u32,
    extra: u64,
}

static EVENTS: Mutex<Vec<Ev>> = Mutex::new(Vec::new());
/// Flips begun.
static FLIPS: AtomicU64 = AtomicU64::new(0);
/// Threads inside a hook now, and the most since the last flip.
static INSIDE: AtomicI32 = AtomicI32::new(0);
static MAXC: AtomicI32 = AtomicI32::new(0);

thread_local! {
    static BUSY: Cell<u64> = const { Cell::new(0) };
    static CMDS: Cell<u64> = const { Cell::new(0) };
    /// The list this thread has open: its begin, and its busy and commands then.
    static LIST_AT: Cell<Option<(u64, u64, u64, u64)>> = const { Cell::new(None) };
}

fn tid() -> u32 {
    // SAFETY: a plain query of the calling thread.
    unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }
}

fn push(kind: u8, t0: u64, tag: u64, arg: u32, extra: u64) {
    let t1 = now();
    EVENTS.lock().unwrap_or_else(|e| e.into_inner()).push(Ev { t0, t1, tag, tid: tid(), kind, arg, extra });
}

/// The frame the calling thread's events are in now.
pub fn tag() -> u64 {
    FLIPS.load(Relaxed)
}

/// Time inside a layer hook of a record thread (a command, a list's reset or close).
pub struct Hook(Option<u64>);

#[inline]
pub fn hook(command: bool) -> Hook {
    if !on() {
        return Hook(None);
    }
    let n = INSIDE.fetch_add(1, Relaxed) + 1;
    MAXC.fetch_max(n, Relaxed);
    if command {
        CMDS.with(|c| c.set(c.get() + 1));
    }
    Hook(Some(now()))
}

impl Drop for Hook {
    #[inline]
    fn drop(&mut self) {
        if let Some(t0) = self.0 {
            let busy = now().saturating_sub(t0);
            BUSY.with(|b| b.set(b.get() + busy));
            INSIDE.fetch_sub(1, Relaxed);
        }
    }
}

/// The calling thread begins a list (its reset; call before the hook guard of the reset).
pub fn list_begin() {
    if on() {
        LIST_AT.set(Some((now(), BUSY.get(), CMDS.get(), tag())));
    }
}

/// Snapshot the same counters as list_close before it consumes the thread-local start.
pub(crate) fn link_close(list: crate::object::This) {
    links::record(|| {
        let (t0, busy, commands, _) = LIST_AT.get().unwrap_or((0, BUSY.get(), CMDS.get(), 0));
        links::Row {
            event: "close",
            list: crate::list::host_list(list).map_or(0, |h| h.id()),
            data: [t0, CMDS.get() - commands, BUSY.get() - busy, 0],
            ..Default::default()
        }
    });
}

/// The calling thread closes its list (call after the close's hook guard has gone).
pub fn list_close() {
    if !on() {
        return;
    }
    if let Some((t0, busy0, cmds0, tag)) = LIST_AT.take() {
        let busy = BUSY.get() - busy0;
        let cmds = CMDS.get() - cmds0;
        // busy in ns up to 2^40, commands in the top 24 bits
        push(LIST, t0, tag, cmds.min(0xff_ffff) as u32, busy);
    }
}

/// A span of the update thread: the tick (`TICK`) or the flip (`FLIP`, which also takes and
/// resets the most record threads inside hooks since the last flip).
pub struct Span(Option<(u8, u64, u64)>);

pub fn span(kind: u8) -> Span {
    if !on() {
        return Span(None);
    }
    let tag = if kind == FLIP { FLIPS.fetch_add(1, Relaxed) + 1 } else { tag() };
    Span(Some((kind, now(), tag)))
}

impl Drop for Span {
    fn drop(&mut self) {
        if let Some((kind, t0, tag)) = self.0 {
            let max = if kind == FLIP { MAXC.swap(0, Relaxed) } else { 0 };
            push(kind, t0, tag, max as u32, 0);
        }
    }
}

/// Whether [`mark`]s are taken: for the timeline, or for `crate::slowframes`' sums.
#[inline]
pub(crate) fn marks() -> bool {
    on() || crate::slowframes::on()
}

/// A place, stage or wait of the submit side, `arg` its number; ends when dropped.
pub struct Mark(Option<(u8, u32, u64, u64)>);

pub fn mark(kind: u8, arg: u32) -> Mark {
    if !marks() {
        return Mark(None);
    }
    Mark(Some((kind, arg, now(), tag())))
}

impl Mark {
    pub fn off() -> Mark {
        Mark(None)
    }
}

impl Drop for Mark {
    fn drop(&mut self) {
        if let Some((kind, arg, t0, tag)) = self.0 {
            if crate::slowframes::on() && matches!(kind, PLACE | STAGE) {
                crate::slowframes::place(arg, now().saturating_sub(t0));
            }
            if on() {
                push(kind, t0, tag, arg, 0);
            }
        }
    }
}

/// What a [`long`] row is: a hold of the fed heap's lock and a wait for it (each with the
/// announcement's number added), a wait at the global tables' lock, the whole of the narrowed pool region's write-back.
pub const FEED_HELD: u32 = 200;
pub const FEED_WAITED: u32 = 210;
pub const TABLES_WAITED: u32 = 220;
pub const POOL_REGION: u32 = 230;
/// The update thread's wait for a group of the title's jobs, and for the render thread to be done
/// with the frame before ([`waited`]).
pub const JOBS_JOINED: u32 = 240;
pub const RENDER_WAITED: u32 = 241;

/// Waits at the fed heap's locks and at the shared tables' that were too short for a row
/// ([`long`]), since the last line: how many, and their nanoseconds.
static SHORT: [[AtomicU64; 2]; 2] = [const { [const { AtomicU64::new(0) }; 2] }; 2];

fn short(arg: u32, ns: u64) {
    let which = match arg {
        FEED_WAITED..TABLES_WAITED => 0,
        TABLES_WAITED => 1,
        _ => return,
    };
    SHORT[which][0].fetch_add(1, Relaxed);
    SHORT[which][1].fetch_add(ns, Relaxed);
}

/// A wait that began at `since`, however short: a row of kind [`WITHIN`].
pub fn waited(since: Option<u64>, arg: u32, extra: u64) {
    if let Some(t0) = since {
        push(WITHIN, t0, tag(), arg, extra);
    }
}

/// The start of a job of the title's on the calling thread, with the timeline on: the time, the
/// frame, the cycles the thread has run.
#[derive(Clone, Copy)]
pub struct JobStart {
    t0: u64,
    tag: u64,
    cycles: u64,
}

/// With the timeline off, none.
pub fn job_start() -> Option<JobStart> {
    on().then(|| JobStart { t0: now(), tag: tag(), cycles: crate::phases::thread_cycles() })
}

/// A job as it ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ran {
    function: u32,
    t0: u64,
    t1: u64,
    cpu_ns: u64,
    tid: u32,
}

/// The jobs of the groups that no wait has ended for yet: (group, its last job done, its longest).
/// By the group's address, so that threads that end jobs of different groups seldom meet.
static GROUPS: [Mutex<Vec<(usize, Ran, Ran)>>; 32] = [const { Mutex::new(Vec::new()) }; 32];
/// The most groups kept in a part: of those nobody waits for the oldest goes.
const GROUPS_KEPT: usize = 32;

fn groups(group: usize) -> std::sync::MutexGuard<'static, Vec<(usize, Ran, Ran)>> {
    let at = (group >> 4).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (usize::BITS - 5);
    GROUPS[at].lock().unwrap_or_else(|e| e.into_inner())
}

/// Cycles as nanoseconds, by the timestamp counter since the first look.
fn cycles_ns(cycles: u64) -> u64 {
    static FIRST: OnceLock<(u64, u64)> = OnceLock::new();
    // SAFETY: the counter has no precondition.
    let counter = || unsafe { core::arch::x86_64::_rdtsc() };
    let &(first, at) = FIRST.get_or_init(|| (counter(), now()));
    let (ticks, ns) = (counter().saturating_sub(first), now().saturating_sub(at));
    if ns < 1_000_000 { 0 } else { (cycles as f64 * ns as f64 / ticks.max(1) as f64) as u64 }
}

/// The job with function `function` of `group` (whose table of functions is `table`) is done, and the
/// group does not know yet. `start`: as [`job_start`] gave it on this thread; none for a job
/// that another thread ran.
pub fn job_done(start: Option<JobStart>, group: usize, table: u32, function: u32) {
    if !on() {
        return;
    }
    let t1 = now();
    let cpu_ns = start.map_or(0, |s| cycles_ns(crate::phases::thread_cycles().saturating_sub(s.cycles)));
    let ran = Ran { function, t0: start.map_or(t1, |s| s.t0), t1, cpu_ns, tid: tid() };
    {
        let mut kept = groups(group);
        match kept.iter_mut().find(|k| k.0 == group) {
            Some((_, last, longest)) => {
                *last = ran;
                if ran.t1 - ran.t0 > longest.t1 - longest.t0 {
                    *longest = ran;
                }
            }
            None => {
                if kept.len() == GROUPS_KEPT {
                    kept.remove(0);
                }
                kept.push((group, ran, ran));
            }
        }
    }
    if let Some(s) = start
        && ran.t1 - ran.t0 >= 300_000
    {
        push_job(JOB, &ran, s.tag, table);
    }
}

/// The last parts of split jobs that took 0.3 ms or more: their groups are not known, so a late wait
/// names the one that took most of it.
static PARTS: Mutex<std::collections::VecDeque<Ran>> = Mutex::new(std::collections::VecDeque::new());
const PARTS_KEPT: usize = 256;

/// One part of a job that was split over the workers, with function `function`, is done.
pub fn part_done(start: JobStart, function: u32) {
    let t1 = now();
    if t1 - start.t0 < 300_000 {
        return;
    }
    let cpu_ns = cycles_ns(crate::phases::thread_cycles().saturating_sub(start.cycles));
    let ran = Ran { function, t0: start.t0, t1, cpu_ns, tid: tid() };
    push_job(JOB, &ran, start.tag, 0);
    let mut parts = PARTS.lock().unwrap_or_else(|e| e.into_inner());
    if parts.len() == PARTS_KEPT {
        parts.pop_front();
    }
    parts.push_back(ran);
}

/// Of `parts` the one that took most of the time from `at.0` to `at.1`.
fn most_of<'a>(parts: impl IntoIterator<Item = &'a Ran>, at: (u64, u64)) -> Option<Ran> {
    let of = |r: &Ran| r.t1.min(at.1).saturating_sub(r.t0.max(at.0));
    parts.into_iter().filter(|r| of(r) > 0).max_by_key(|r| of(r)).copied()
}

fn push_job(kind: u8, ran: &Ran, tag: u64, table: u32) {
    let extra = (ran.cpu_ns / 1000).min(u64::from(u32::MAX)) << 32 | u64::from(table);
    let ev = Ev { t0: ran.t0, t1: ran.t1, tag, tid: ran.tid, kind, arg: ran.function, extra };
    EVENTS.lock().unwrap_or_else(|e| e.into_inner()).push(ev);
}

/// A wait for `group` this long has a line of its own in the log, 120 a minute at most.
const LATE_JOIN: u64 = 15_000_000;
/// Which late waits get their line.
static LATE_LINES: Mutex<crate::slowframes::Lines> = Mutex::new(crate::slowframes::Lines::new());

/// The wait for `group` that began at `since` ended: its row, that of the group's job that
/// ended last, and a line for a late one. `table`, `back`: the group's table of functions and the
/// place that waited.
pub fn joined(since: Option<u64>, group: usize, table: u32, back: u32) {
    let Some(t0) = since else { return };
    waited(since, JOBS_JOINED, u64::from(table) << 32 | u64::from(back));
    let t1 = now();
    let found = {
        let mut kept = groups(group);
        kept.iter().position(|k| k.0 == group).map(|at| kept.swap_remove(at))
    };
    if let Some((_, last, _)) = &found {
        push_job(JOB_LAST, last, tag(), table);
    }
    if t1 - t0 < LATE_JOIN {
        return;
    }
    let (said, left_out) = LATE_LINES.lock().unwrap_or_else(|e| e.into_inner()).take(t1 as f64 / 1e9);
    if let Some(n) = left_out {
        tracing::info!("frame timeline: {n} more late waits without a line in the last minute that had any; all are in the file");
    }
    if said {
        let part = most_of(PARTS.lock().unwrap_or_else(|e| e.into_inner()).iter(), (t0, t1));
        tracing::info!("frame timeline: {}", late(tag(), (t0, t1), table, back, found.map(|(_, last, longest)| (last, longest)), part));
    }
}

/// The line of a late wait `at` (its begin and end): which job of the group ended last, which took
/// longest, each with the processor time it had of its time; and the part of a split job, of any
/// group, that took most of the wait.
fn late(frame: u64, at: (u64, u64), table: u32, back: u32, jobs: Option<(Ran, Ran)>, part: Option<Ran>) -> String {
    let ms = |ns: u64| ns as f64 / 1e6;
    let job = |r: &Ran| {
        if r.t0 == r.t1 {
            return format!("title+{:#x} (ended by thread {}, its time not known)", r.function, r.tid);
        }
        format!("title+{:#x} ({:.1} ms, {:.1} of them on a processor, thread {})", r.function, ms(r.t1 - r.t0), ms(r.cpu_ns), r.tid)
    };
    let mut said = format!("frame {frame} waited {:.1} ms at title+{back:#x} for the jobs of title+{table:#x}: ", ms(at.1 - at.0));
    match jobs {
        None => said += "none of them seen to end",
        Some((last, longest)) => {
            said += &format!("the last to end {}, {:.1} ms before the wait did; ", job(&last), ms(at.1.saturating_sub(last.t1)));
            said += &if longest == last { "it took longest".to_owned() } else { format!("the longest {}", job(&longest)) };
        }
    }
    if let Some(part) = part {
        said += &format!("; of the parts of split jobs meanwhile, the longest {}", job(&part));
    }
    said
}

/// The time now where a hold or a wait begins that may be told by [`long`]; `None` with the
/// timeline off.
pub fn since() -> Option<u64> {
    on().then(now)
}

/// A hold or a wait that began at `since`, if it lasted 0.3 ms or more: a row of kind
/// [`WITHIN`] with `arg` and `extra` (bytes, or the block).
pub fn long(since: Option<u64>, arg: u32, extra: u64) {
    if let Some(t0) = since {
        let ns = now().saturating_sub(t0);
        if ns >= 300_000 {
            push(WITHIN, t0, tag(), arg, extra);
        } else {
            short(arg, ns);
        }
    }
}

/// Place and kind names for the file, by number.
pub fn place_name(arg: u32) -> &'static str {
    crate::submitzones::place_name(arg)
}

fn p(v: &mut [f64], q: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f64::total_cmp);
    v[((v.len() - 1) as f64 * q).round() as usize]
}

fn mean(v: &[f64]) -> f64 {
    if v.is_empty() { 0.0 } else { v.iter().sum::<f64>() / v.len() as f64 }
}

/// After the frame-rate line: the frames of the events so far, but those of the last two tags
/// (their recording may run on), to the file and as means and p90.
pub(crate) fn window() {
    if !on() {
        return;
    }
    // On a thread of its own: the rows of five seconds took 0.1 to 0.3 s to write, which made of
    // the frame presented just now the longest of all.
    static WRITER: OnceLock<Option<std::sync::mpsc::Sender<Vec<Ev>>>> = OnceLock::new();
    let writer = WRITER.get_or_init(|| {
        let (to, from) = std::sync::mpsc::channel::<Vec<Ev>>();
        let spawned = std::thread::Builder::new().name("larp-timeline".into()).spawn(move || {
            use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
            larp_core::stack::commit();
            // SAFETY: the calling thread's own priority; nobody waits for it.
            unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
            let mut events = Vec::new();
            for more in from {
                events.extend(more);
                links::window();
                report(&mut events);
            }
        });
        spawned.inspect_err(|e| tracing::warn!(error = %e, "frame timeline: no thread to write it")).ok().map(|_| to)
    });
    let events = std::mem::take(&mut *EVENTS.lock().unwrap_or_else(|e| e.into_inner()));
    if let Some(writer) = writer {
        let _ = writer.send(events);
    }
}

/// The frames of `events` that are whole: those before the last two.
fn whole(events: &mut Vec<Ev>) -> Vec<Ev> {
    let last = events.iter().map(|e| e.tag).max().unwrap_or(0);
    if last < 3 {
        return Vec::new();
    }
    let (done, kept) = events.iter().partition(|e| e.tag < last - 1);
    *events = kept;
    done
}

fn report(events: &mut Vec<Ev>) {
    let done = whole(events);
    if done.is_empty() {
        return;
    }
    write_file(&done);
    let mut by_tag: std::collections::HashMap<u64, Vec<&Ev>> = std::collections::HashMap::new();
    for e in &done {
        by_tag.entry(e.tag).or_default().push(e);
    }
    let ms = |ns: u64| ns as f64 / 1e6;
    // Per frame k: [frame, tick, flip, flip->first list, record phase, busy sum, concurrency, max concurrency,
    //   lists, longest list, tail (last close -> next flip), submit places, submit waits, present, lists-per-ms]
    let mut rows: Vec<[f64; 14]> = Vec::new();
    let mut flips: Vec<&Ev> = done.iter().filter(|e| e.kind == FLIP).collect();
    flips.sort_by_key(|e| e.tag);
    for pair in flips.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if b.tag != a.tag + 1 {
            continue;
        }
        let k = a.tag;
        let of_frame = by_tag.get(&k).map_or(&[][..], |v| v);
        let mine = |kind: u8| of_frame.iter().copied().filter(move |e| e.kind == kind);
        let lists: Vec<&Ev> = mine(LIST).collect();
        let (first, close) = lists.iter().fold((u64::MAX, 0), |(f, c), e| (f.min(e.t0), c.max(e.t1)));
        let phase = if lists.is_empty() { 0 } else { close - first };
        let busy: u64 = lists.iter().map(|e| e.extra).sum();
        let longest = lists.iter().map(|e| e.t1 - e.t0).max().unwrap_or(0);
        let tick: u64 = mine(TICK).map(|e| e.t1 - e.t0).sum();
        let queue = crate::submitzones::QUEUE as u32;
        let place_sum = |f: &dyn Fn(u32) -> bool| -> u64 {
            mine(PLACE).filter(|e| f(e.arg)).map(|e| e.t1 - e.t0).sum()
        };
        let work = place_sum(&|a| a == queue);
        let present = place_sum(&|a| a == crate::submitzones::PRESENT as u32);
        let waits: u64 = mine(STAGE).filter(|e| crate::submitzones::is_wait_stage(e.arg)).map(|e| e.t1 - e.t0).sum::<u64>()
            + mine(WITHIN).filter(|e| e.arg == 1).map(|e| e.t1 - e.t0).sum::<u64>()
            + place_sum(&|a| a == crate::submitzones::FRAMEWAIT as u32);
        rows.push([
            ms(b.t0 - a.t0),
            ms(tick),
            ms(a.t1 - a.t0),
            if lists.is_empty() { 0.0 } else { ms(first.saturating_sub(a.t0)) },
            ms(phase),
            ms(busy),
            if phase > 0 { busy as f64 / phase as f64 } else { 0.0 },
            f64::from(b.arg),
            lists.len() as f64,
            ms(longest),
            if lists.is_empty() { 0.0 } else { (b.t0 as f64 - close as f64) / 1e6 },
            ms(work),
            ms(waits),
            ms(present),
        ]);
    }
    if rows.is_empty() {
        return;
    }
    let names = [
        "frame", "tick", "flip", "flip->first list", "recording phase", "record busy", "concurrency", "max concurrency",
        "lists", "longest list", "close->next flip", "submit (queue)", "submit waits", "present",
    ];
    let text: Vec<String> = (0..14)
        .map(|i| {
            let mut col: Vec<f64> = rows.iter().map(|r| r[i]).collect();
            format!("{} {:.1}/{:.1}", names[i], mean(&col), p(&mut col, 0.9))
        })
        .collect();
    tracing::info!("frame timeline (LARP_FRAME_TIMELINE) over {} frames, mean/p90 in ms (counts and concurrency as they are): {}", rows.len(), text.join("; "));
    let [[heap, heap_ns], [tables, tables_ns]] =
        SHORT.each_ref().map(|s| s.each_ref().map(|v| v.swap(0, Relaxed) as f64 / rows.len() as f64));
    tracing::info!(
        "frame timeline: waits under 0.3 ms, not in the file, a frame: at the fed heap's locks {heap:.1} ({:.3} ms), at the shared \
         tables' lock {tables:.1} ({:.3} ms)",
        heap_ns / 1e6,
        tables_ns / 1e6
    );
}

fn file_path() -> std::path::PathBuf {
    #[cfg(test)]
    if let Some(path) = tests::FILE_AT.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return path;
    }
    std::env::var_os("LARP_FRAME_TIMELINE_FILE").map(std::path::PathBuf::from).unwrap_or_else(|| {
        std::env::var_os("LARP_DATA_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir).join("frame-timeline.csv")
    })
}

/// The most the file takes: what comes after is left out. (A run of three minutes takes some 100 MB.)
const FILE_MOST: u64 = 1 << 30;

/// The room left in a file of [`FILE_MOST`] bytes.
struct Room {
    left: u64,
    full: bool,
}

impl Room {
    const fn new() -> Room {
        Room { left: FILE_MOST, full: false }
    }

    /// Whether `bytes` more still fit. The first that do not close the file for good, with a word in the log.
    fn take(&mut self, bytes: usize, file: &str) -> bool {
        if !self.full && bytes as u64 <= self.left {
            self.left -= bytes as u64;
            return true;
        }
        if !std::mem::replace(&mut self.full, true) {
            tracing::warn!("frame timeline: {file} has reached {} MB, nothing more is written to it", FILE_MOST >> 20);
        }
        false
    }
}

/// Whether the log says that the file could not be made.
static NOT_MADE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn write_file(events: &[Ev]) {
    use std::io::Write;
    static FILE: Mutex<(Option<std::fs::File>, Room)> = Mutex::new((None, Room::new()));
    let mut kept = FILE.lock().unwrap_or_else(|e| e.into_inner());
    let (file, room) = &mut *kept;
    if room.full {
        return;
    }
    if file.is_none() {
        let path = file_path();
        // Tried again at the next window; said once.
        *file = std::fs::File::create(&path)
            .inspect_err(|e| {
                if !NOT_MADE.swap(true, Relaxed) {
                    tracing::warn!(path = %path.display(), error = %e, "frame timeline: its file cannot be made, the events are lost (LARP_FRAME_TIMELINE_FILE)");
                }
            })
            .ok()
            .map(|mut f| {
                let _ = writeln!(f, "kind,tag,tid,t0_ns,t1_ns,arg,extra");
                tracing::info!(path = %path.display(), "frame timeline: events written here (LARP_FRAME_TIMELINE)");
                f
            });
    }
    if let Some(f) = file.as_mut() {
        let mut out = String::with_capacity(events.len() * 48);
        for e in events {
            out.push_str(&format!("{},{},{},{},{},{},{}\n", e.kind, e.tag, e.tid, e.t0, e.t1, e.arg, e.extra));
        }
        if room.take(out.len(), "its file") {
            let _ = f.write_all(out.as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// The timeline is on for this thread alone, a test's.
        pub(super) static HERE: Cell<bool> = const { Cell::new(false) };
    }
    /// One test at a time looks at the events all threads share.
    static ONE: Mutex<()> = Mutex::new(());
    pub(super) static FILE_AT: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

    #[test]
    fn the_events_of_a_window_reach_the_file_by_the_thread() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let until = |what: &str, done: &dyn Fn() -> bool| {
            let began = Instant::now();
            while !done() {
                assert!(began.elapsed().as_secs() < 20, "{what}");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        let frames = |n: u64| {
            for _ in 0..n {
                drop(span(FLIP));
                list_begin();
                list_close();
            }
            window();
        };
        let folder = std::env::temp_dir().join(format!("larp-timeline-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let path = folder.join("frame-timeline.csv");
        *FILE_AT.lock().unwrap() = Some(path.clone());
        HERE.set(true);
        // No such folder: said, and tried again at the next window.
        frames(5);
        until("a file that cannot be made is said", &|| NOT_MADE.load(Relaxed));
        std::fs::create_dir_all(&folder).unwrap();
        let first = tag() + 1;
        frames(5);
        HERE.set(false);
        // (The last two frames wait for the next window.)
        let row = |kind: u8, tag: u64| format!("\n{kind},{tag},");
        let text = || std::fs::read_to_string(&path).unwrap_or_default();
        until("the rows are in the file", &|| text().contains(&row(LIST, first + 2)));
        let text = text();
        assert!(text.starts_with("kind,tag,tid,t0_ns,t1_ns,arg,extra\n"));
        for tag in first..first + 3 {
            assert!(text.contains(&row(FLIP, tag)) && text.contains(&row(LIST, tag)), "frame {tag}: {text}");
        }
        assert!(!text.contains(&row(FLIP, first + 3)));
        *FILE_AT.lock().unwrap() = None;
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_phase_has_one_row_and_a_wait_of_the_updates_has_one_however_short() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        HERE.set(true);
        let me = tid();
        let rows = || {
            let events = EVENTS.lock().unwrap();
            events.iter().filter(|e| e.tid == me && matches!(e.arg, 77 | JOBS_JOINED)).map(|e| (e.kind, e.arg, e.extra)).collect::<Vec<_>>()
        };
        {
            // Both hooks of the title's call name the phase: one row for the two.
            let _by_the_order = crate::phases::begin(77);
            let _by_the_call = crate::phases::begin(77);
            waited(since(), JOBS_JOINED, 5);
        }
        assert_eq!(rows(), [(WITHIN, JOBS_JOINED, 5), (PHASE, 77, 0)]);
        // A short wait at a lock makes no row and is counted.
        let before = SHORT[1][0].load(Relaxed);
        long(since(), TABLES_WAITED, 0);
        assert!(SHORT[1][0].load(Relaxed) > before);
        HERE.set(false);
        waited(since(), JOBS_JOINED, 6);
        drop(crate::phases::begin(77));
        assert_eq!(rows().len(), 2);
    }

    #[test]
    fn a_wait_names_the_job_that_ended_last_and_the_longest() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        HERE.set(true);
        cycles_ns(0);
        let (group, other) = (0x5EED_1000, 0x5EED_2000);
        let since = since();
        // One that works, one that sleeps, one of another group, one another thread ran.
        let start = job_start();
        let began = Instant::now();
        while began.elapsed().as_millis() < 8 {
            std::hint::spin_loop();
        }
        job_done(start, group, 0x77, 0x100);
        let start = job_start();
        std::thread::sleep(std::time::Duration::from_millis(20));
        job_done(start, group, 0x77, 0x200);
        job_done(job_start(), other, 0x78, 0x300);
        job_done(None, group, 0x77, 0x400);
        let kept = groups(group).iter().find(|k| k.0 == group).copied().unwrap();
        assert_eq!((kept.1.function, kept.1.t0 == kept.1.t1, kept.2.function), (0x400, true, 0x200));
        // The sleeper had a processor for little of its time.
        assert!(kept.2.t1 - kept.2.t0 >= 15_000_000 && kept.2.cpu_ns < 5_000_000, "{:?}", kept.2);
        joined(since, group, 0x77, 0x55);
        let me = tid();
        let rows: Vec<Ev> = EVENTS.lock().unwrap().iter().filter(|e| e.tid == me && e.arg != 0x300 && (e.kind >= JOB || e.arg == JOBS_JOINED)).copied().collect();
        let told: Vec<_> = rows.iter().map(|e| (e.kind, e.arg, e.extra as u32)).collect();
        assert_eq!(told, [(JOB, 0x100, 0x77), (JOB, 0x200, 0x77), (WITHIN, JOBS_JOINED, 0x55), (JOB_LAST, 0x400, 0x77)]);
        assert!(rows[0].extra >> 32 > 1_000, "the worker's processor time: {} us", rows[0].extra >> 32);
        // The group's jobs were those of this wait; the other group's are still there.
        assert!(!groups(group).iter().any(|k| k.0 == group) && groups(other).iter().any(|k| k.0 == other));
        // Groups nobody waits for do not pile up.
        for i in 0..4096 {
            job_done(job_start(), 0x5EEE_0000 + i * 16, 0, 0);
        }
        assert!(GROUPS.iter().all(|g| g.lock().unwrap().len() <= GROUPS_KEPT));
        HERE.set(false);
        assert!(job_start().is_none());
        job_done(None, group, 0x77, 0x500);
        assert!(!groups(group).iter().any(|k| k.0 == group));
    }

    #[test]
    fn the_line_of_a_late_wait() {
        let last = Ran { function: 0x100, t0: 20_000_000, t1: 30_000_000, cpu_ns: 1_500_000, tid: 7 };
        let longest = Ran { function: 0x200, t0: 0, t1: 21_000_000, cpu_ns: 20_000_000, tid: 8 };
        assert_eq!(
            late(5, (1_000_000, 30_200_000), 0x77, 0x55, Some((last, longest)), None),
            "frame 5 waited 29.2 ms at title+0x55 for the jobs of title+0x77: the last to end title+0x100 (10.0 ms, 1.5 of them on a \
             processor, thread 7), 0.2 ms before the wait did; the longest title+0x200 (21.0 ms, 20.0 of them on a processor, thread 8)"
        );
        assert!(late(5, (0, 1), 0, 0, Some((last, last)), None).ends_with("it took longest"));
        assert!(late(5, (0, 1), 0, 0, None, None).ends_with("none of them seen to end"));
        assert!(late(5, (0, 1), 0, 0, None, Some(longest)).ends_with(
            "none of them seen to end; of the parts of split jobs meanwhile, the longest title+0x200 (21.0 ms, 20.0 of them on a \
             processor, thread 8)"
        ));
    }

    /// Not the longest part, but the one that took most of the wait; one that ended before is none.
    #[test]
    fn the_part_that_took_most_of_a_wait() {
        let part = |function, t0, t1| Ran { function, t0, t1, cpu_ns: 0, tid: 1 };
        let parts = [part(1, 0, 60), part(2, 55, 95), part(3, 90, 200)];
        assert_eq!(most_of(&parts, (50, 100)).map(|r| r.function), Some(2));
        assert_eq!(most_of(&parts, (60, 80)).map(|r| r.function), Some(2));
        assert_eq!(most_of(&parts, (200, 300)), None);
    }

    #[test]
    fn the_file_ends_at_its_limit() {
        let mut room = Room { left: 100, full: false };
        assert!(room.take(60, "a file") && room.take(40, "a file"));
        assert!(!room.take(1, "a file") && room.full);
        // A small piece that would fit behind a large one that did not would leave a hole.
        let mut room = Room { left: 100, full: false };
        assert!(!room.take(101, "a file") && !room.take(1, "a file"));
    }

    #[test]
    fn a_frame_is_told_once_and_only_when_it_is_whole() {
        let ev = |tag| Ev { t0: 0, t1: 1, tag, tid: 1, kind: LIST, arg: 0, extra: 0 };
        let mut events: Vec<Ev> = [1, 2, 2].map(ev).into();
        assert!(whole(&mut events).is_empty() && events.len() == 3);
        events.extend([3, 4, 5].map(ev));
        let tags = |v: &[Ev]| v.iter().map(|e| e.tag).collect::<Vec<_>>();
        assert_eq!(tags(&whole(&mut events)), [1, 2, 2, 3]);
        assert_eq!(tags(&events), [4, 5]);
        // A row that ended late belongs to its own frame all the same.
        events.extend([5, 6, 7].map(ev));
        assert_eq!(tags(&whole(&mut events)), [4, 5, 5]);
    }
}
