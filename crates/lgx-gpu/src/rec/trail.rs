//! The sync trail (`LGX_SYNC_SUBMIT`): every submission is waited for at once, and when one loses the device the
//! draws and dispatches recorded into its command buffers are named (programs, first user-data dwords). Slow; for
//! finding the work that faults. `LGX_TRAIL` keeps the same record without waiting: when the card is lost, the work in
//! flight is named, with how far each command buffer came.

use std::sync::{Mutex, OnceLock};

use ash::vk;

use crate::pso::key::Hash;

pub const SYNC_SUBMIT: &str = "LGX_SYNC_SUBMIT";
pub const TRAIL_ONLY: &str = "LGX_TRAIL";

/// Bisection switches: `LGX_SKIP=draws,dispatches,copies,clears` skips that work entirely (the fault hunt).
pub fn skipping(what: &str) -> bool {
    static SKIP: OnceLock<String> = OnceLock::new();
    let list = SKIP.get_or_init(|| std::env::var("LGX_SKIP").unwrap_or_default());
    !list.is_empty() && list.split(',').any(|w| w.trim() == what)
}

/// Whether the trail is kept (read once).
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| waits() || larp_core::switch::on(TRAIL_ONLY))
}

/// Whether every submission is waited for (read once).
pub fn waits() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(SYNC_SUBMIT))
}

struct Entry {
    /// Its place in recording order: the breadcrumb written after it.
    seq: u32,
    cb: u64,
    what: &'static str,
    names: [Hash; 2],
    user: [u32; 16],
}

/// The work recorded and not submitted yet, by command buffer.
static TRAIL: Mutex<std::collections::BTreeMap<u64, Vec<Entry>>> = Mutex::new(std::collections::BTreeMap::new());

fn keep(entry: Entry) {
    let mut t = TRAIL.lock().unwrap_or_else(|e| e.into_inner());
    let work = t.entry(entry.cb).or_default();
    if work.len() < 1 << 16 {
        work.push(entry);
    }
}

/// Takes the entries of `cbs`, in the order the card runs them.
fn take(cbs: &[u64]) -> Vec<Entry> {
    let mut t = TRAIL.lock().unwrap_or_else(|e| e.into_inner());
    cbs.iter().filter_map(|cb| t.remove(cb)).flatten().collect()
}
static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

/// Breadcrumb words, one per command buffer (command buffers are recorded in parallel and run in submission order,
/// so one word for all would mix them): the card writes each entry's `seq` into its command buffer's word once all
/// work recorded before that point in it is done (VK_AMD_buffer_marker, bottom of pipe).
const SLOTS: usize = 16384;

fn crumbs() -> Option<&'static lgx_vk::device::HostBuffer> {
    static B: OnceLock<Option<lgx_vk::device::HostBuffer>> = OnceLock::new();
    B.get_or_init(|| {
        let host = crate::host::vk()?;
        host.dev.marker.as_ref()?;
        let len = (SLOTS * 4) as u64;
        let b = lgx_vk::device::HostBuffer::new(&host.dev, len, vk::BufferUsageFlags::TRANSFER_DST, false).ok()?;
        // SAFETY: `len` mapped bytes.
        unsafe { b.ptr.write_bytes(0, len as usize) };
        Some(b)
    })
    .as_ref()
}

/// The breadcrumb word of command buffer `cb` (command buffers are pooled and reused: a word keeps its buffer).
fn slot(cb: u64) -> usize {
    static SLOT: Mutex<Option<std::collections::HashMap<u64, usize>>> = Mutex::new(None);
    let mut s = SLOT.lock().unwrap_or_else(|e| e.into_inner());
    let s = s.get_or_insert_with(Default::default);
    let n = s.len();
    *s.entry(cb).or_insert(n % SLOTS)
}

/// Records the breadcrumb after work just recorded into `cb`; the entry's `seq`.
fn crumb(cb: vk::CommandBuffer) -> u32 {
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if let (Some(b), Some(host)) = (crumbs(), crate::host::vk())
        && let Some(m) = host.dev.marker.as_ref()
    {
        let at = (slot(ash::vk::Handle::as_raw(cb)) * 4) as u64;
        // SAFETY: a recording command buffer; the buffer is live for the run.
        unsafe { m.cmd_write_buffer_marker(cb, vk::PipelineStageFlags::BOTTOM_OF_PIPE, b.buffer, at, seq) };
    }
    seq
}

/// The last breadcrumb the card wrote for command buffer `cb` (0: none, or no markers). Older recordings of a reused
/// buffer left smaller values: `seq` grows.
fn last_crumb(cb: u64) -> u32 {
    // SAFETY: host-coherent mapped memory; a u32 per slot.
    crumbs().map_or(0, |b| unsafe { std::ptr::read_volatile(b.ptr.cast::<u32>().add(slot(cb))) })
}

/// A draw or dispatch recorded into `cb`.
pub fn note(cb: vk::CommandBuffer, what: &'static str, names: [Hash; 2], user: &[u32]) {
    // Draws and dispatches stamp their own completion in finish.
    if !on() {
        return;
    }
    let mut u = [0u32; 16];
    let n = user.len().min(16);
    u[..n].copy_from_slice(&user[..n]);
    let seq = crumb(cb);
    keep(Entry { seq, cb: ash::vk::Handle::as_raw(cb), what, names, user: u });
}

fn name(h: &Hash) -> String {
    if *h == [0; 32] {
        return "-".into();
    }
    h[..16].iter().map(|b| format!("{b:02x}")).collect()
}

/// Labels the next work in `cb` with its programs (`LGX_LABELS`).
pub(super) fn label(cb: vk::CommandBuffer, what: &str, names: &[Hash; 2]) {
    lgx_vk::submit::label(cb, || {
        let [a, b] = names.each_ref().map(|h| crate::pso::admit::name_of(h).unwrap_or_else(|| name(h)));
        format!("{what} {a} {b}")
    });
}

/// Other work recorded into `cb` (copies, clears, uploads): `what` and up to two addresses or counts.
pub fn note_other(cb: vk::CommandBuffer, what: &'static str, a: u64, b: u64) {
    note_named(cb, what, [[0; 32]; 2], a, b);
}

/// A place in `cb`: it counts as finished once the card is done with all before it.
pub fn past(cb: vk::CommandBuffer, what: &'static str) {
    if on() {
        let seq = crumb(cb);
        keep(Entry { seq, cb: ash::vk::Handle::as_raw(cb), what, names: [[0; 32]; 2], user: [0; 16] });
    }
}

/// A copy of `len` bytes; the times tell copies apart by the MiB they go from and to, and by their size.
pub fn note_copy(cb: vk::CommandBuffer, src: u64, dst: u64, len: u64) {
    let mut names = [[0; 32]; 2];
    names[0][..4].copy_from_slice(&((src >> 20) as u32).to_be_bytes());
    names[0][4..8].copy_from_slice(&((dst >> 20) as u32).to_be_bytes());
    names[1][..4].copy_from_slice(&(len as u32).to_be_bytes());
    note_named(cb, "copy (src, dst)", names, src, dst);
}

fn note_named(cb: vk::CommandBuffer, what: &'static str, names: [Hash; 2], a: u64, b: u64) {
    lgx_vk::submit::label(cb, || format!("{what} {a:x} {b:x}"));
    super::program_time::stamp(cb, what, names);
    if !on() {
        return;
    }
    let mut u = [0u32; 16];
    u[..4].copy_from_slice(&[a as u32, (a >> 32) as u32, b as u32, (b >> 32) as u32]);
    let seq = crumb(cb);
    keep(Entry { seq, cb: ash::vk::Handle::as_raw(cb), what, names: [[0; 32]; 2], user: u });
}

/// Work that completed, the last few submissions: what it was, and how long it was waited for.
static DONE: Mutex<std::collections::VecDeque<(u64, u64, Vec<Entry>)>> = Mutex::new(std::collections::VecDeque::new());

fn completed(point: u64, waited_ms: u64, work: Vec<Entry>) {
    let mut done = DONE.lock().unwrap_or_else(|e| e.into_inner());
    done.push_back((point, waited_ms, work));
    if done.len() > 12 {
        done.pop_front();
    }
}

/// Submissions the card has not finished as far as was looked: timeline, point, work.
static IN_FLIGHT: Mutex<std::collections::VecDeque<(vk::Semaphore, u64, Vec<Entry>)>> = Mutex::new(std::collections::VecDeque::new());

/// Keeps the work of a submission until the card is past it.
fn in_flight(dev: &lgx_vk::Device, work: Vec<Entry>, sem: vk::Semaphore, point: u64) {
    let mut f = IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
    f.push_back((sem, point, work));
    let mut read = std::collections::HashMap::new();
    let mut k = 0;
    while k < f.len() {
        let (sem, point, _) = f[k];
        // SAFETY: a live timeline semaphore of a queue.
        let at = *read.entry(sem).or_insert_with(|| unsafe { dev.raw.get_semaphore_counter_value(sem) }.unwrap_or(0));
        if at == lgx_vk::submit::LOST || at < point {
            k += 1;
        } else if let Some((_, _, work)) = f.remove(k) {
            completed(point, 0, work);
        }
    }
}

/// How long the card may stay in one submission before [`stalled`] looks at it. (Windows resets the card after two
/// seconds; until then its memory is as the work left it.)
const STALL: std::time::Duration = std::time::Duration::from_millis(600);

/// The thread that notices a stall, started with the first submission of a trail.
fn watch(dev: &std::sync::Arc<lgx_vk::Device>) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        lgx_vk::mem::keep_binds();
        let dev = dev.clone();
        let run = move || {
            let (mut at, mut since, mut told) = (None, std::time::Instant::now(), 0);
            while told < 4 {
                std::thread::sleep(std::time::Duration::from_millis(50));
                let first = {
                    let f = IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
                    // SAFETY: a live timeline semaphore of a queue.
                    f.iter().map(|(sem, point, _)| (*sem, *point)).find(|&(sem, point)| unsafe { dev.raw.get_semaphore_counter_value(sem) }.is_ok_and(|v| v < point))
                };
                if first != at {
                    (at, since) = (first, std::time::Instant::now());
                } else if first.is_some() && since.elapsed() > STALL {
                    told += 1;
                    stalled();
                    (at, since) = (None, std::time::Instant::now() + STALL * 4);
                }
            }
        };
        let _ = std::thread::Builder::new().name("lgx-stall".into()).spawn(run);
    });
}

/// The card has been in one submission for long, and its memory can still be read: the first unfinished work of it with
/// what its indirect record and the copy hold now, 8 KiB of each table it was given (`stall/<seq>-<word>.bin` in the
/// folder the program runs in), and the page changes made last.
fn stalled() {
    let console = |h: &Hash| crate::pso::admit::name_of(h).unwrap_or_else(|| "-".into());
    tracing::error!(asked = ?lgx_vk::mem::bound_wait().map(|w| w.value), done = lgx_vk::mem::bound_done(), "lgx stall: the card does not get on; page changes");
    for (when, value, changes) in lgx_vk::mem::recent_binds().iter().rev().take(24) {
        let all: Vec<String> = changes.iter().map(|(at, len, mem)| format!("{at:x}+{len:x}={mem:x}")).collect();
        tracing::error!(value, ms_ago = when.elapsed().as_millis() as u64, "lgx stall: pages {}", all.join(" "));
    }
    crate::sub::sender::said();
    let dir = std::path::Path::new("stall");
    let _ = std::fs::create_dir_all(dir);
    crate::pso::spirv::say_marks(dir);
    static INPUTS: std::sync::Once = std::sync::Once::new();
    INPUTS.call_once(|| super::inputs::said(dir));
    static HEAP: std::sync::Once = std::sync::Once::new();
    let mut heap = true;
    let f = IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
    let mut ahead = 0;
    let mut left = 40;
    for (_, point, work) in f.iter() {
        for (here, done) in reached(work, &mut ahead, last_crumb) {
            tracing::error!(point, entries = here.len(), finished = done, last_crumb = last_crumb(here[0].cb), "lgx stall: a command buffer the card is in");
            for e in here.iter().skip(done.saturating_sub(4)).take(24) {
                let word = |k: usize| u64::from(e.user[k]) | u64::from(e.user[k + 1]) << 32;
                let words = |at: u64| crate::mem::readable(at, at + 20).then(|| {
                    // SAFETY: committed, readable memory of the title or a mapped slab.
                    unsafe { (at as *const [u32; 5]).read_unaligned() }
                });
                let records = e.what.starts_with("indirect").then(|| (words(word(0)), words(word(2))));
                tracing::error!(seq = e.seq, over = e.seq <= last_crumb(e.cb), what = e.what, console = %console(&e.names[0]), console_pixel = %console(&e.names[1]), user = ?e.user, ?records, "lgx stall: in it");
                if e.names[0] == [0; 32] || left == 0 {
                    continue;
                }
                left -= 1;
                for (i, &w) in e.user.iter().enumerate() {
                    let at = u64::from(w);
                    if w >= 0x8000_0000 && crate::mem::readable(at, at + 0x2000) {
                        // SAFETY: committed, readable title memory.
                        let bytes = unsafe { std::slice::from_raw_parts(at as *const u8, 0x2000) };
                        let _ = std::fs::write(dir.join(format!("{}-{i}.bin", e.seq)), bytes);
                        // Of the first program that stands: the start of each buffer its tables name too.
                        for (k, v) in bytes[..0x1000].chunks_exact(16).enumerate().filter(|_| heap) {
                            let w = |k: usize| u32::from_le_bytes([v[4 * k], v[4 * k + 1], v[4 * k + 2], v[4 * k + 3]]);
                            let base = u64::from(w(0)) | u64::from(w(1) & 0xFFFF) << 32;
                            if w(3) != 0 && w(3) >> 30 == 0 && w(2) != 0 && crate::mem::readable(base, base + 0x1000) {
                                // SAFETY: committed, readable title memory.
                                let bytes = unsafe { std::slice::from_raw_parts(base as *const u8, 0x1000) };
                                let _ = std::fs::write(dir.join(format!("{}-{i}-{:03x}-{base:x}.bin", e.seq, 16 * k)), bytes);
                            }
                        }
                    }
                }
                heap = false;
            }
        }
    }
    HEAP.call_once(|| crate::mem::ring::say_heap(dir));
    tracing::error!("lgx stall: end");
}

/// The command buffers of `work` the card was in, each with how many of its entries were finished by the breadcrumb
/// `last` has for it. Finished ones say nothing; of those not begun the first two (`ahead` counts them) may have been in
/// the card's front end.
fn reached<'a>(work: &'a [Entry], ahead: &mut u32, last: impl Fn(u64) -> u32) -> Vec<(&'a [Entry], usize)> {
    let of = |here: &'a [Entry]| (here, here.iter().filter(|e| e.seq <= last(here[0].cb)).count());
    let mut open: Vec<_> = work.chunk_by(|a, b| a.cb == b.cb).map(of).filter(|(here, done)| *done < here.len()).collect();
    open.retain(|(_, done)| {
        let keep = *done > 0 || *ahead < 2;
        *ahead += u32::from(*done == 0);
        keep
    });
    open
}

/// The card is lost: how far each command buffer in flight came, with the work around that place, and then what had
/// completed last (a read of memory that is not there shows only later). Only without waits; with them
/// [`submitted`] says it.
pub(crate) fn lost() {
    if !on() || waits() {
        return;
    }
    let console = |h: &Hash| crate::pso::admit::name_of(h).unwrap_or_else(|| "-".into());
    let f = std::mem::take(&mut *IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner()));
    tracing::error!(submissions = f.len(), markers = crumbs().is_some(), "lgx trail: in flight when the card was lost");
    crate::sub::sender::said();
    let mut ahead = 0;
    for (k, (sem, point, work)) in f.iter().enumerate() {
        // Each command buffer of it: what of it is finished, the last such piece of work, and the next.
        let parts = work.chunk_by(|a, b| a.cb == b.cb).map(|here| {
            let done = here.iter().filter(|e| e.seq <= last_crumb(here[0].cb)).count();
            let of = |e: Option<&Entry>| e.map_or("-".into(), |e| format!("{} {}", e.what, console(&e.names[0])));
            let named = here[..done].iter().rev().find(|e| e.names[0] != [0; 32]);
            format!("{done}/{} [{} | {} | {}]", here.len(), of(named), of(done.checked_sub(1).and_then(|i| here.get(i))), of(here.get(done)))
        });
        let parts: Vec<String> = parts.collect();
        tracing::error!(submission = k, timeline = ash::vk::Handle::as_raw(*sem), point, parts = parts.join(" "), "lgx trail: in flight (finished/all [last program | last | next])");
        for (here, done) in reached(work, &mut ahead, last_crumb) {
            tracing::error!(submission = k, point, entries = here.len(), finished = done, "lgx trail: a command buffer in flight");
            for e in here.iter().skip(done.saturating_sub(2)).take(24) {
                tracing::error!(submission = k, seq = e.seq, what = e.what, console = %console(&e.names[0]), console_pixel = %console(&e.names[1]), program = %name(&e.names[0]), pixel = %name(&e.names[1]), user = ?e.user, "lgx trail: at the loss");
            }
        }
    }
    culprit();
}

/// Whether the card is still there. A program that reads an address without memory does not stop its submission,
/// which completes, and an empty submission behind it is taken too: the loss shows once another command buffer has
/// run (`rec::dispatch` `a_lost_submission_again` with textures nothing is behind). So one is sent and waited for
/// first.
pub(crate) fn alive(dev: &std::sync::Arc<lgx_vk::Device>) -> bool {
    static PROBE: OnceLock<Option<lgx_vk::submit::Submitter>> = OnceLock::new();
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(probe) = PROBE.get_or_init(|| lgx_vk::submit::Submitter::new(dev).ok())
        && probe.begin().and_then(|cmd| probe.submit_wait(cmd)).is_err()
    {
        return false;
    }
    let q = dev.gfx.raw.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: a live queue, held; nothing is submitted.
    unsafe { dev.raw.queue_submit2(*q, &[vk::SubmitInfo2::default()], vk::Fence::null()).is_ok() }
}

/// Names the work of the submissions that completed last, the one the card was lost after first, and writes 8 KiB of
/// each table that one's draws and dispatches were given to `trail-<seq>-<word>.bin` in the capture folder.
fn culprit() {
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    crate::pso::spirv::spent_budgets();
    let done = DONE.lock().unwrap_or_else(|e| e.into_inner());
    let console = |h: &Hash| crate::pso::admit::name_of(h).unwrap_or_else(|| "-".into());
    for (k, (point, waited_ms, work)) in done.iter().rev().enumerate() {
        tracing::error!(before = k, point, waited_ms, work = work.len(), "lgx trail: completed before the loss showed");
        // (after a hang, not a fault: how far the card came)
        let mut cbs: Vec<u64> = work.iter().map(|e| e.cb).collect();
        cbs.dedup();
        for cb in cbs.iter().filter(|_| k == 0) {
            let last = last_crumb(*cb);
            let next = work.iter().find(|e| e.cb == *cb && e.seq > last).map(|e| e.seq);
            tracing::error!(last_finished = last, first_unfinished = ?next, "lgx trail: how far its command buffer came");
        }
        for e in work.iter().take(if k == 0 { 600 } else { 24 }) {
            // What an indirect call read: up to 8 words of its first record.
            let at = u64::from(e.user[0]) | u64::from(e.user[1]) << 32;
            if k == 0 && e.what.starts_with("indirect") && crate::mem::readable(at, at + 32) {
                // SAFETY: committed, readable title memory.
                let record = unsafe { (at as *const [u32; 8]).read_unaligned() };
                tracing::error!(seq = e.seq, record = ?record, "lgx trail: an indirect record as it is now");
            }
            tracing::error!(before = k, seq = e.seq, what = e.what, console = %console(&e.names[0]), console_pixel = %console(&e.names[1]), user = ?e.user, "lgx trail: in it");
            let Some(dir) = std::env::var_os("LGX_CAPTURE").filter(|_| k == 0 && e.names[0] != [0; 32]) else { continue };
            for (i, &w) in e.user.iter().enumerate() {
                let at = u64::from(w);
                if w >= 0x8000_0000 && crate::mem::readable(at, at + 0x2000) {
                    // SAFETY: committed, readable title memory.
                    let bytes = unsafe { std::slice::from_raw_parts(at as *const u8, 0x2000) };
                    let _ = std::fs::write(std::path::Path::new(&dir).join(format!("trail-{}-{i}.bin", e.seq)), bytes);
                }
            }
        }
    }
}

/// After a submission of `cbs` signalling `sem` at `point`: waits for it; on a loss (or a 5 s stall), names the work
/// recorded into `cbs`. The trail's entries for `cbs` are dropped either way.
pub fn submitted(dev: &std::sync::Arc<lgx_vk::Device>, cbs: &[vk::CommandBuffer], sem: vk::Semaphore, point: u64) {
    if !on() {
        return;
    }
    let ids: Vec<u64> = cbs.iter().map(|&c| ash::vk::Handle::as_raw(c)).collect();
    let mine = take(&ids);
    if !waits() {
        watch(dev);
        return in_flight(dev, mine, sem, point);
    }
    let since = std::time::Instant::now();
    let (sems, vals) = ([sem], [point]);
    let info = vk::SemaphoreWaitInfo::default().semaphores(&sems).values(&vals);
    // SAFETY: a live timeline semaphore of the queue.
    let r = unsafe { dev.raw.wait_semaphores(&info, 5_000_000_000) };
    let lost = r == Err(vk::Result::ERROR_DEVICE_LOST);
    if let Err(e) = r {
        tracing::error!(error = %e, point, waited_ms = since.elapsed().as_millis() as u64, work = mine.len(), "lgx trail: this submission did not complete; its work, last first");
        for e in mine.iter().rev().take(40) {
            tracing::error!(seq = e.seq, what = e.what, program = %name(&e.names[0]), pixel = %name(&e.names[1]), user = ?e.user, "lgx trail: in the failed submission");
        }
        // A draw's entry is noted before its draw is recorded, a dispatch's after: the first entries past the last
        // breadcrumb hold the work the card was in when it faulted.
        // Per command buffer: the first entries past its last breadcrumb hold the work it was in when the card faulted
        // (a draw's entry is noted before its draw is recorded, a dispatch's after).
        let console = |h: &Hash| crate::pso::admit::name_of(h).unwrap_or_else(|| "-".into());
        for (k, &cb) in ids.iter().enumerate() {
            let last = last_crumb(cb);
            let here: Vec<&Entry> = mine.iter().filter(|e| e.cb == cb).collect();
            let done = here.iter().filter(|e| e.seq <= last).count();
            tracing::error!(command_buffer = k, entries = here.len(), finished = done, last_crumb = last, markers = crumbs().is_some(), "lgx trail: a command buffer of the failed submission");
            for e in here.iter().skip(done.saturating_sub(1)).take(3) {
                tracing::error!(command_buffer = k, seq = e.seq, what = e.what, program = %name(&e.names[0]), console = %console(&e.names[0]), pixel = %name(&e.names[1]), console_pixel = %console(&e.names[1]), user = ?e.user, "lgx trail: at the fault");
            }
        }
        crate::sub::report_fault(dev);
    }
    if !lost {
        completed(point, since.elapsed().as_millis() as u64, mine);
    }
    if lost || !alive(dev) {
        culprit();
        crate::sub::report_fault(dev);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loss_names_the_buffers_the_card_was_in() {
        let entry = |cb, seq| Entry { seq, cb, what: "draw", names: [[0; 32]; 2], user: [0; 16] };
        // Buffer 1 is finished, 2 (a reused one, with an old crumb of its last use in 5) was in its second entry of
        // three; the others had not begun.
        let work = [entry(1, 10), entry(2, 11), entry(2, 12), entry(2, 13), entry(3, 14), entry(4, 15), entry(5, 16)];
        let last = |cb| [0, 10, 11, 0, 0, 7][cb as usize];
        let mut ahead = 0;
        let got: Vec<_> = reached(&work, &mut ahead, last).iter().map(|(here, done)| (here[0].cb, here.len(), *done)).collect();
        assert_eq!(got, [(2, 3, 1), (3, 1, 0), (4, 1, 0)]);
        assert!(reached(&[entry(6, 20)], &mut ahead, |_| 0).is_empty(), "nor those of a later submission");
    }

    #[test]
    fn work_is_taken_with_its_command_buffers() {
        let entry = |cb, seq| Entry { seq, cb, what: "draw", names: [[0; 32]; 2], user: [0; 16] };
        [entry(u64::MAX, 3), entry(u64::MAX - 1, 1), entry(u64::MAX, 4)].into_iter().for_each(keep);
        let seqs: Vec<u32> = take(&[u64::MAX - 1, u64::MAX]).iter().map(|e| e.seq).collect();
        assert_eq!((seqs, take(&[u64::MAX]).len()), (vec![1, 3, 4], 0));
    }
}
