//! What each program costs the card (`LGX_LOOK=<dir>`): when a file named `time` is found in the directory at a present,
//! the draws, dispatches and copies of the next frames are followed by a time stamp each, and `time-<n>.txt` gets a line
//! a program: microseconds and calls a frame. A stamp is taken when all work before it is done, so work that overlaps is
//! given to the one that ends later. The line "nothing to run" is what passed before a list began.
//! `gaps-<n>.txt` lists each of those with what ran before and after it.
//! `submits-<n>.txt` lists the submissions on the same clock: when the CPU sent each, and when the card began it.
//! Add a file named split beside time to mark dispatch boundaries and distinguish title list types.
//! The extra ALL_COMMANDS timestamps can perturb overlap. Compare with an ordinary time sample.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use ash::vk;

use crate::pso::key::Hash;

/// Frames measured, and frames waited for the card after them.
const FRAMES: u32 = 10;
const SETTLE: u32 = 6;
/// Presents from the first of a timing to the one that reads it, both counted.
pub(crate) const PRESENTS: u32 = FRAMES + SETTLE + 1;
/// Timings a run can have.
const MOST: usize = 96;
/// Dense scenes can exceed 14,000 stamps per frame. Allocate only on a timing request.
fn stamps() -> u32 {
    if crate::counters::batch_stats() { 1 << 18 } else { 1 << 17 }
}

type Key = (&'static str, [Hash; 2]);

/// One timing, with stamps of its own that no other uses again: what was recorded in it may run on the card at any later
/// time, and only writes there. Kept to the end.
struct Window {
    /// Its number and one, as in [`OPEN`].
    id: usize,
    pool: vk::QueryPool,
    room: u32,
    split: bool,
    next: AtomicU32,
    /// Recorders inside [`Window::stamp`] now: none may be when the timing is read.
    writing: AtomicU32,
    notes: Mutex<Vec<(u32, Key)>>,
    sent: Mutex<Vec<Sent>>,
    /// The stamp each command buffer began with, last.
    began: Mutex<HashMap<vk::CommandBuffer, u32>>,
}

static WINDOWS: [OnceLock<Window>; MOST] = [const { OnceLock::new() }; MOST];
/// The timing that is measured now, by its number and one; 0: none.
static OPEN: AtomicUsize = AtomicUsize::new(0);

fn open() -> Option<&'static Window> {
    WINDOWS.get(OPEN.load(Ordering::Acquire).checked_sub(1)?)?.get()
}

/// Presents since the measuring began (`None`: idle), and how often it was done.
static AT: Mutex<(Option<u32>, u32)> = Mutex::new((None, 0));

/// One call to submit: when it was made and came back, its queue, command buffers and waits, and the stamp its first
/// list of ours began with.
struct Sent {
    from: Instant,
    to: Instant,
    who: u32,
    buffers: usize,
    waits: usize,
    first: Option<u32>,
}
/// `who` of a present's submission.
pub const PRESENT: u32 = 100;

/// `cbs` were sent between `from` and now.
pub fn sent(from: Instant, who: u32, cbs: &[vk::CommandBuffer], waits: usize) {
    let Some(w) = open() else { return };
    let to = Instant::now();
    let began = w.began.lock().unwrap_or_else(|e| e.into_inner());
    let first = cbs.iter().find_map(|cb| began.get(cb).copied());
    drop(began);
    w.sent.lock().unwrap_or_else(|e| e.into_inner()).push(Sent { from, to, who, buffers: cbs.len(), waits, first });
}

/// The submissions in microseconds after the card's tick `zero`; `got` is what the stamps read, `tick` microseconds.
fn submits(host: &crate::host::Host, w: &Window, zero: u64, tick: f64, got: &[[u64; 2]]) -> String {
    let sent = std::mem::take(&mut *w.sent.lock().unwrap_or_else(|e| e.into_inner()));
    let Some(clock) = &host.dev.clock else { return String::new() };
    let ask = [vk::CalibratedTimestampInfoKHR::default().time_domain(vk::TimeDomainKHR::DEVICE)];
    let before = Instant::now();
    // SAFETY: a plain query of the card's clock, which every driver with the extension has.
    let Ok((now, _)) = (unsafe { clock.get_calibrated_timestamps(&ask) }) else { return String::new() };
    let here = before + before.elapsed() / 2;
    let of = |t: Instant| (now[0] as f64 - zero as f64) * tick - (here - t).as_secs_f64() * 1e6;
    let mut s = String::from("called us, back us, began us, queue, buffers, waits\n");
    for x in sent {
        let began = x.first.and_then(|k| got.get(k as usize)).filter(|g| g[1] != 0).map_or("-".into(), |g| format!("{:.1}", (g[0] as f64 - zero as f64) * tick));
        let _ = writeln!(s, "{:.1}\t{:.1}\t{began}\t{}\t{}\t{}", of(x.from), of(x.to), x.who, x.buffers, x.waits);
    }
    s
}

pub fn on() -> bool {
    open().is_some()
}

const NOTHING: &str = "nothing to run";

/// The stretches of [`NOTHING`] in the order of time: when, how long (ticks), and what ran before and after.
fn gaps(mut at: Vec<(u64, Key)>) -> Vec<(u64, u64, Key, Key)> {
    at.sort_by_key(|s| s.0);
    let first = at.first().map_or(0, |s| s.0);
    at.windows(3).filter(|w| w[1].1.0 == NOTHING).map(|w| (w[1].0 - first, w[1].0 - w[0].0, w[0].1, w[2].1)).collect()
}

/// `cb` begins: what passed since the last stamp ran no work we know of. The card had none, or waited for another queue.
pub fn begins(cb: vk::CommandBuffer) {
    if let Some(w) = open()
        && let Some(k) = w.stamp(cb, NOTHING, [[0; 32]; 2])
    {
        w.began.lock().unwrap_or_else(|e| e.into_inner()).insert(cb, k);
    }
}

/// `what` with `names` was recorded into `cb`. The stamp's number, if it got one.
pub fn stamp(cb: vk::CommandBuffer, what: &'static str, names: [Hash; 2]) -> Option<u32> {
    open()?.stamp(cb, what, names)
}

impl Window {
    fn stamp(&self, cb: vk::CommandBuffer, what: &'static str, names: [Hash; 2]) -> Option<u32> {
        // (Said first, looked at second, and the close is the other way round: who gets past here is seen by the reader.)
        self.writing.fetch_add(1, Ordering::SeqCst);
        let k = (OPEN.load(Ordering::SeqCst) == self.id).then(|| self.write(cb, what, names)).flatten();
        self.writing.fetch_sub(1, Ordering::SeqCst);
        k
    }

    fn write(&self, cb: vk::CommandBuffer, what: &'static str, names: [Hash; 2]) -> Option<u32> {
        let host = crate::host::vk()?;
        let k = self.next.fetch_add(1, Ordering::Relaxed);
        if k >= self.room {
            return None;
        }
        // SAFETY: a recording command buffer; a stamp of its own, reset once, before the first was recorded.
        unsafe { host.dev.raw.cmd_write_timestamp2(cb, vk::PipelineStageFlags2::ALL_COMMANDS, self.pool, k) };
        self.notes.lock().unwrap_or_else(|e| e.into_inner()).push((k, (what, names)));
        Some(k)
    }
}

/// A dispatch on a compute list can be a candidate for another queue. A dispatch on
/// the graphics list is still ordered with that list's draws.
pub(super) fn dispatch_stamp(cb: vk::CommandBuffer, kind: u32, names: [Hash; 2], before: bool) {
    if before {
        super::trail::label(cb, if kind == crate::sub::COMPUTE { "compute-list" } else { "dispatch" }, &names);
    }
    let Some(w) = open() else { return };
    let what = match (w.split, before, kind) {
        (false, true, _) => return,
        (false, false, _) => "dispatch",
        (true, true, crate::sub::COMPUTE) => "before-compute-list",
        (true, true, _) => "before-direct-list",
        (true, false, crate::sub::COMPUTE) => "dispatch-compute-list",
        (true, false, _) => "dispatch-direct-list",
    };
    w.stamp(cb, what, names);
}

/// Ticks and calls by key of the stamps `at`: each has the ticks since the one before it.
fn shares(mut at: Vec<(u64, Key)>) -> HashMap<Key, (u64, u64)> {
    at.sort_by_key(|s| s.0);
    let mut out: HashMap<Key, (u64, u64)> = HashMap::new();
    let mut last = at.first().map_or(0, |s| s.0);
    for (tick, key) in at {
        let e = out.entry(key).or_default();
        e.0 += tick - last;
        e.1 += 1;
        last = tick;
    }
    out
}

/// At a present: begins if asked, ends, or reads.
pub fn present(dir: &Path) {
    let mut at = AT.lock().unwrap_or_else(|e| e.into_inner());
    let Some(host) = crate::host::vk() else { return };
    let d = &host.dev.raw;
    match at.0 {
        None => {
            let ask = dir.join("time");
            if !ask.exists() {
                return;
            }
            let _ = std::fs::remove_file(ask);
            let Some(place) = WINDOWS.get(at.1 as usize) else {
                tracing::warn!(most = MOST, "lgx: no more timings in this run");
                return;
            };
            let room = stamps();
            // SAFETY: a plain creation; the pool is kept to the end, and nothing was recorded with it before its reset.
            let made = unsafe {
                d.create_query_pool(&vk::QueryPoolCreateInfo::default().query_type(vk::QueryType::TIMESTAMP).query_count(room), None).inspect(|&pool| d.reset_query_pool(pool, 0, room))
            };
            let pool = match made {
                Ok(pool) => pool,
                Err(e) => return tracing::warn!(error = %e, "lgx: no timing: no stamps to be had"),
            };
            let split = dir.join("split").exists();
            let _ = place.set(Window { id: at.1 as usize + 1, pool, room, split, next: AtomicU32::new(0), writing: AtomicU32::new(0), notes: Mutex::default(), sent: Mutex::default(), began: Mutex::default() });
            at.0 = Some(0);
            crate::mem::seat::timed();
            OPEN.store(at.1 as usize + 1, Ordering::SeqCst);
        }
        Some(n) if n + 1 < FRAMES + SETTLE => {
            if n + 1 == FRAMES {
                OPEN.store(0, Ordering::SeqCst);
            }
            at.0 = Some(n + 1);
            crate::mem::seat::timed();
        }
        Some(_) => {
            at.0 = None;
            crate::mem::seat::timed();
            // (Ahead of the file: whoever finds that has this in the log.)
            crate::mem::seat::timing_over(at.1);
            let n = at.1;
            at.1 += 1;
            if let Some(w) = WINDOWS[n as usize].get() {
                let [times, gaps, submits] = table(host, w);
                let _ = std::fs::write(dir.join(format!("submits-{n}.txt")), submits);
                let _ = std::fs::write(dir.join(format!("gaps-{n}.txt")), gaps);
                match std::fs::write(dir.join(format!("time-{n}.txt")), times) {
                    Ok(()) => tracing::info!(n, frames = FRAMES, "lgx: the card's time by program is kept"),
                    Err(e) => tracing::warn!(n, error = %e, "lgx: the card's time by program is not kept"),
                }
            }
        }
    }
}

/// Whether each stamp given out (`used`, of which `room` fit) has its note, and nobody is at one.
fn whole(writing: u32, used: u32, room: u32, noted: usize) -> bool {
    writing == 0 && noted == used.min(room) as usize
}

fn table(host: &crate::host::Host, w: &Window) -> [String; 3] {
    let writing = w.writing.load(Ordering::SeqCst);
    let notes = std::mem::take(&mut *w.notes.lock().unwrap_or_else(|e| e.into_inner()));
    let used = w.next.load(Ordering::Relaxed);
    if used > w.room {
        tracing::warn!(used, available = w.room, "lgx: incomplete timestamp sample, exclude it from comparisons");
    }
    let mut got = vec![[0u64; 2]; used.min(w.room) as usize];
    if !got.is_empty() {
        let flags = vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WITH_AVAILABILITY;
        // SAFETY: two words a stamp. (NOT_READY where a list was never sent: its second word stays 0.)
        match unsafe { host.dev.raw.get_query_pool_results(w.pool, 0, &mut got, flags) } {
            Ok(()) | Err(vk::Result::NOT_READY) => {}
            Err(e) => {
                tracing::warn!(error = %e, "lgx: the stamps of a timing cannot be read");
                got.fill([0; 2]);
            }
        }
    }
    // Every stamp given out is accounted for, or none counts: one still being written would be missing work that nobody sees.
    if !whole(writing, used, w.room, notes.len()) {
        tracing::error!(writing, used, noted = notes.len(), room = w.room, "lgx: stamps of a timing are not accounted for; it is void");
        got.fill([0; 2]);
    }
    // SAFETY: a plain query.
    let tick = f64::from(unsafe { host.dev.instance.get_physical_device_properties(host.dev.pd) }.limits.timestamp_period) / 1000.0;
    let at: Vec<_> = notes.iter().filter(|(k, _)| got[*k as usize][1] != 0).map(|&(k, key)| (got[k as usize][0], key)).collect();
    let (read, noted) = (at.len(), used.min(w.room));
    let zero = at.iter().map(|s| s.0).min().unwrap_or(0);
    let gaps = gaps(at.clone());
    let mut rows: Vec<_> = shares(at).into_iter().collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.1.0));
    let us = |t: u64| t as f64 * tick / f64::from(FRAMES);
    let mut s = format!("total {:.0} us a frame, {FRAMES} frames, {read} of {noted} stamps read, {} past the room\n", us(rows.iter().map(|r| r.1.0).sum()), used.saturating_sub(w.room));
    let name = |h: &Hash| if *h == [0; 32] { "-".into() } else { crate::pso::admit::name_of(h).unwrap_or_else(|| blake3::Hash::from(*h).to_string()) };
    for ((what, names), (t, calls)) in rows {
        let _ = writeln!(s, "{:.1} {:.1} {} {} {}", us(t), calls as f64 / f64::from(FRAMES), what.replace(' ', "-"), name(&names[0]), name(&names[1]));
    }
    let mut g = String::from("at us, long us, before, after\n");
    for (at, long, before, after) in gaps {
        let text = |(what, names): Key| format!("{} {} {}", what.replace(' ', "-"), name(&names[0]), name(&names[1]));
        let _ = writeln!(g, "{:.1}\t{:.1}\t{}\t{}", at as f64 * tick, long as f64 * tick, text(before), text(after));
    }
    [s, g, submits(host, w, zero, tick, &got)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_goes_to_what_ends_later() {
        let (a, b) = (("draw", [[1; 32], [0; 32]]), ("copy", [[0; 32]; 2]));
        let got = shares(vec![(130, a), (100, a), (120, b), (135, b)]);
        assert_eq!((got[&a], got[&b]), ((10, 2), (25, 2)));
    }

    #[test]
    fn a_stamp_without_a_note_voids_a_timing() {
        assert!(whole(0, 10, 100, 10) && whole(0, 0, 100, 0) && whole(0, 120, 100, 100));
        assert!(!whole(0, 10, 100, 9) && !whole(1, 10, 100, 10) && !whole(0, 120, 100, 99));
    }

    #[test]
    fn a_wait_is_told_with_its_neighbours() {
        let of = |what| (what, [[0; 32]; 2]);
        let got = gaps(vec![(150, of("draw")), (100, of("copy")), (140, of(NOTHING))]);
        assert_eq!(got, [(40, 40, of("copy"), of("draw"))]);
    }

    /// Asked for in a directory, a fill recorded meanwhile is in the table.
    #[test]
    fn a_table_is_kept() {
        let Some(card) = crate::tex::on_card::Card::get() else { return };
        let dir = std::env::temp_dir().join(format!("lgx-program-time-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("time"), "").unwrap();
        let memory = lgx_vk::HostBuffer::new(&card.host.dev, 16 << 20, vk::BufferUsageFlags::TRANSFER_DST, true).unwrap();
        std::fs::write(dir.join("split"), "").unwrap();
        present(&dir);
        for _ in 0..FRAMES {
            card.run(|cb| {
                stamp(cb, "start", [[0; 32]; 2]);
                // SAFETY: a recording command buffer and a live buffer.
                unsafe { card.host.dev.raw.cmd_fill_buffer(cb, memory.buffer, 0, 16 << 20, 1) };
                stamp(cb, "a fill", [[0; 32]; 2]);
                for kind in [0, crate::sub::COMPUTE] {
                    for before in [true, false] {
                        dispatch_stamp(cb, kind, [[0; 32]; 2], before);
                    }
                }
            });
            present(&dir);
        }
        stamp(vk::CommandBuffer::null(), "not measured", [[0; 32]; 2]);
        (0..SETTLE).for_each(|_| present(&dir));
        let t = std::fs::read_to_string(dir.join("time-0.txt")).unwrap();
        for label in ["before-compute-list", "dispatch-compute-list", "before-direct-list", "dispatch-direct-list"] {
            assert!(t.lines().any(|row| row.contains(&format!(" 1.0 {label} "))), "{t}");
        }
        let row = t.lines().find(|l| l.contains(" a-fill ")).unwrap_or_else(|| panic!("{t}"));
        let v: Vec<f64> = row.split(' ').take(2).map(|x| x.parse().unwrap()).collect();
        assert!(v[0] > 1.0 && v[1] >= 1.0 && !dir.join("time").exists(), "{t}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
