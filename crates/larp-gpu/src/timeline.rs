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
//! folder), and the frame-rate line is followed by a line of means and p90 per frame in ms.

use std::cell::Cell;
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

#[inline]
pub(crate) fn on() -> bool {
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

/// A place, stage or wait of the submit side, `arg` its number; ends when dropped.
pub struct Mark(Option<(u8, u32, u64, u64)>);

pub fn mark(kind: u8, arg: u32) -> Mark {
    if !on() {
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
            push(kind, t0, tag, arg, 0);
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
    let mut events = EVENTS.lock().unwrap_or_else(|e| e.into_inner());
    let last = events.iter().map(|e| e.tag).max().unwrap_or(0);
    if last < 3 {
        return;
    }
    let limit = last - 1;
    let (done, kept): (Vec<Ev>, Vec<Ev>) = events.iter().partition(|e| e.tag < limit);
    *events = kept;
    drop(events);
    write_file(&done);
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
        let mine = |kind: u8| done.iter().filter(move |e| e.kind == kind && e.tag == k);
        let lists: Vec<&Ev> = mine(LIST).collect();
        let (first, close) = lists.iter().fold((u64::MAX, 0), |(f, c), e| (f.min(e.t0), c.max(e.t1)));
        let phase = if lists.is_empty() { 0 } else { close - first };
        let busy: u64 = lists.iter().map(|e| e.extra).sum();
        let longest = lists.iter().map(|e| e.t1 - e.t0).max().unwrap_or(0);
        let tick: u64 = done.iter().filter(|e| e.kind == TICK && e.tag == k).map(|e| e.t1 - e.t0).sum();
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
}

fn write_file(events: &[Ev]) {
    use std::io::Write;
    static FILE: Mutex<Option<std::fs::File>> = Mutex::new(None);
    let mut file = FILE.lock().unwrap_or_else(|e| e.into_inner());
    if file.is_none() {
        let path = std::env::var_os("LARP_FRAME_TIMELINE_FILE").map(std::path::PathBuf::from).unwrap_or_else(|| {
            std::env::var_os("LARP_DATA_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir).join("frame-timeline.csv")
        });
        *file = std::fs::File::create(&path).ok().map(|mut f| {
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
        let _ = f.write_all(out.as_bytes());
    }
}
