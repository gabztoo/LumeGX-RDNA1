//! A submission kept for offline work (`LGX_FREEZE=<programs>`, with `LGX_SYNC_SUBMIT`): the first submission that
//! holds a draw or dispatch of the named programs is not sent. What the card would read of title memory, and what the
//! submission's draws and dispatches were given, goes to `LGX_CAPTURE`, and the process ends. The work before it has
//! been waited for, so memory is as that work left it, and what would lose the card never runs.
//!
//! With `LGX_FREEZE_AT=<file>` nothing is kept or looked for until that file exists (looked at once a present), so a
//! run can play on to the place in question first.
//!
//! `<programs>`: console hashes (or their first digits), separated by commas; `a+b` for a pair in one pipeline.
//!
//! Files:
//! - `work.txt`: a line per draw or dispatch, `key:value,..` with values in hex ([`parse`]);
//! - `memory.txt`: `run <address> <length>` for what the card sees, `data <address> <length> <offset>` for the parts
//!   that are not zero, `heap <kind> <address> <slots>`, `ring <address>`;
//! - `memory.bin`: those parts, one behind the other.
//!
//! Textures are not kept: their descriptors name card memory of the process that made them. The test
//! `a_frozen_submission_again` puts the rest back and runs the work, each piece alone.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use ash::vk;

use super::state::ListState;
use crate::pso::key::{Hash, VertexStage};
use crate::pso::template::GraphicsTemplate;

pub const FREEZE: &str = "LGX_FREEZE";
const PAGE: usize = 64 << 10;

struct Work {
    cb: u64,
    names: [Hash; 2],
    line: String,
    heaps: [usize; 2],
}

static WORK: Mutex<Vec<Work>> = Mutex::new(Vec::new());

/// The programs asked for: each a program or a pair.
fn asked() -> &'static [Vec<String>] {
    static ASKED: OnceLock<Vec<Vec<String>>> = OnceLock::new();
    ASKED.get_or_init(|| {
        let v = std::env::var(FREEZE).unwrap_or_default();
        v.split(',').map(|p| p.split('+').map(|n| n.trim().to_ascii_lowercase()).filter(|n| !n.is_empty()).collect::<Vec<_>>()).filter(|p| !p.is_empty()).collect()
    })
}

pub fn on() -> bool {
    !asked().is_empty() && (ARMED.load(Ordering::Relaxed) || at().is_none())
}

/// `LGX_FREEZE_AT` was there at a present.
static ARMED: AtomicBool = AtomicBool::new(false);

fn at() -> Option<&'static Path> {
    static AT: OnceLock<Option<PathBuf>> = OnceLock::new();
    AT.get_or_init(|| std::env::var_os("LGX_FREEZE_AT").filter(|f| !f.is_empty()).map(PathBuf::from)).as_deref()
}

/// At a present: starts looking for the programs once the file asked for is there.
pub fn present() {
    if !asked().is_empty() && !ARMED.load(Ordering::Relaxed) && at().is_some_and(Path::exists) {
        ARMED.store(true, Ordering::Relaxed);
        tracing::info!("lgx freeze: looking for the programs from now on");
    }
}

/// Whether `names` (console hashes of one pipeline's programs) are what one of `asked` names.
fn wanted(asked: &[Vec<String>], names: &[String]) -> bool {
    asked.iter().any(|p| p.iter().all(|a| names.iter().any(|n| n.starts_with(a.as_str()))))
}

pub(super) fn put(line: &mut String, key: &str, values: impl IntoIterator<Item = u64>) {
    let _ = write!(line, "{key}:");
    for (k, v) in values.into_iter().enumerate() {
        let _ = write!(line, "{}{v:x}", if k == 0 { "" } else { "," });
    }
    line.push(' ');
}

pub(super) fn put32(line: &mut String, key: &str, values: &[u32]) {
    put(line, key, values.iter().map(|&v| u64::from(v)));
}

pub(super) fn hash_words(h: &Hash) -> impl Iterator<Item = u64> + '_ {
    h.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().expect("8 bytes")))
}

/// A line's values by key.
pub fn parse(line: &str) -> HashMap<&str, Vec<u64>> {
    line.split_whitespace().filter_map(|t| t.split_once(':')).map(|(k, v)| (k, v.split(',').filter_map(|x| u64::from_str_radix(x, 16).ok()).collect())).collect()
}

/// A draw about to be recorded into `cb`: all but its counts ([`args`]). `user`: its user words, the heaps filled in.
pub(super) fn draw(cb: vk::CommandBuffer, s: &ListState, t: &GraphicsTemplate, user: &[u32], extent: vk::Extent2D, layers: u32) {
    if !on() {
        return;
    }
    let (kind, vertex) = match t.vertex {
        VertexStage::Vs(h) => (0, h),
        VertexStage::Ms(h) => (1, h),
    };
    let mut l = String::new();
    put(&mut l, "vertex", hash_words(&vertex));
    put(&mut l, "pixel", hash_words(&t.ps));
    put(&mut l, "mesh", [kind]);
    put32(&mut l, "blend", &t.blend);
    put32(&mut l, "fixed", &[t.rasterizer, t.depth_stencil, t.flags, t.sample_mask]);
    put(&mut l, "rtv", t.rtv.iter().map(|&f| u64::from(f)));
    put(&mut l, "other", [t.dsv, t.samples, t.quality, t.topology, t.strip_cut].map(u64::from));
    put32(&mut l, "bias", &[t.depth_bias.bias as u32, t.depth_bias.clamp.to_bits(), t.depth_bias.slope.to_bits()]);
    put(&mut l, "stencil", t.stencil.iter().flat_map(|f| [f.fail as u32, f.depth_fail as u32, f.pass as u32, f.func as u32, u32::from(f.read), u32::from(f.write)]).map(u64::from));
    for e in crate::pso::template::input_layout(&t.input).iter().flat_map(|i| &i.elements) {
        let _ = write!(l, "in={},{},{},{},{},{},{} ", e.name, e.index, e.format, e.slot, e.offset, e.class, e.step);
    }
    let mut all = s.g.user;
    all[..user.len()].copy_from_slice(user);
    put32(&mut l, "user", &all);
    put(&mut l, "spill", [u64::from(s.g.spill.words), u64::from(s.g.spill.all), u64::from(s.g.spill.heaps)]);
    put(&mut l, "targets", s.rts[..usize::from(s.n_rt)].iter().map(|&h| u64::from(h != 0)));
    put(&mut l, "depth", [u64::from(s.dsv != 0)]);
    put32(&mut l, "area", &[extent.width, extent.height, layers]);
    put(&mut l, "view", s.viewports[..usize::from(s.n_viewports)].iter().flat_map(|v| [v.TopLeftX, v.TopLeftY, v.Width, v.Height, v.MinDepth, v.MaxDepth]).map(|x| u64::from(x.to_bits())));
    put(&mut l, "scissor", s.scissors[..usize::from(s.n_scissors)].iter().flat_map(|r| [r.left, r.top, r.right, r.bottom]).map(|x| u64::from(x as u32)));
    put32(&mut l, "topology", &[s.topology, s.fixed.stencil]);
    put32(&mut l, "constant", &s.fixed.blend.map(f32::to_bits));
    put(&mut l, "vb", s.vbs.iter().flat_map(|v| [v.va, u64::from(v.size), u64::from(v.stride)]));
    put(&mut l, "ib", [s.ib.va, u64::from(s.ib.size), u64::from(s.ib.format)]);
    keep(cb, [vertex, t.ps], l, s.heaps);
}

/// The call of the draw last recorded into `cb`.
pub(super) fn args(cb: vk::CommandBuffer, call: &str, args: &[u32]) {
    if !on() {
        return;
    }
    let mut w = WORK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(w) = w.iter_mut().rev().find(|w| w.cb == vk::Handle::as_raw(cb)) {
        put32(&mut w.line, call, args);
    }
}

/// A dispatch recorded into `cb`.
pub(super) fn dispatch(cb: vk::CommandBuffer, s: &ListState, name: &Hash, user: &[u32], groups: [u32; 3]) {
    if !on() {
        return;
    }
    let mut l = String::new();
    put(&mut l, "compute", hash_words(name));
    let mut all = s.c.user;
    all[..user.len()].copy_from_slice(user);
    put32(&mut l, "user", &all);
    put(&mut l, "spill", [u64::from(s.c.spill.words), u64::from(s.c.spill.all), u64::from(s.c.spill.heaps)]);
    put32(&mut l, "groups", &groups);
    keep(cb, [*name, [0; 32]], l, s.heaps);
}

fn keep(cb: vk::CommandBuffer, names: [Hash; 2], line: String, heaps: [usize; 2]) {
    WORK.lock().unwrap_or_else(|e| e.into_inner()).push(Work { cb: vk::Handle::as_raw(cb), names, line, heaps });
}

/// Before `cbs` go to the card on `queue`, which the caller holds: whether their work was the work asked for, and is now in `LGX_CAPTURE`; the caller then
/// sends nothing more. The work of command buffers that are sent is dropped.
#[must_use]
pub fn kept(queue: vk::Queue, cbs: &[vk::CommandBuffer]) -> bool {
    if !on() {
        return false;
    }
    let mut all = WORK.lock().unwrap_or_else(|e| e.into_inner());
    let (mine, rest): (Vec<Work>, Vec<Work>) = std::mem::take(&mut *all).into_iter().partition(|w| cbs.iter().any(|&cb| vk::Handle::as_raw(cb) == w.cb));
    *all = rest;
    drop(all);
    let console = |h: &Hash| crate::pso::admit::name_of(h).unwrap_or_else(|| blake3::Hash::from(*h).to_string());
    if !mine.iter().any(|w| wanted(asked(), &[console(&w.names[0]), console(&w.names[1])])) {
        return false;
    }
    let Some(dir) = std::env::var_os("LGX_CAPTURE").filter(|d| !d.is_empty()) else {
        tracing::error!("lgx freeze: LGX_CAPTURE is not set; the submission is sent");
        return false;
    };
    let from = std::time::Instant::now();
    if let Some(host) = crate::host::vk() {
        // SAFETY: a live queue, held by the caller. (Another lane's work may still write what is kept here.)
        let _ = unsafe { host.dev.raw.queue_wait_idle(queue) };
    }
    match write(Path::new(&dir), &mine, &console) {
        Ok((seen, bytes)) => {
            tracing::info!(work = mine.len(), seen_mib = seen >> 20, kept_mib = bytes >> 20, ms = from.elapsed().as_millis() as u64, "lgx freeze: the submission is kept and not sent");
            true
        }
        Err(e) => {
            // (what was asked for would run now, and may cost the card: it is not sent either way)
            tracing::error!(error = %e, "lgx freeze: the submission could not be kept; it is not sent");
            true
        }
    }
}

/// Copies `[at, at + to.len())` of this process, whatever another thread frees meanwhile; whether all was there.
pub(super) fn read(at: u64, to: &mut [u8]) -> bool {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut n = 0;
    // SAFETY: writes at most `to.len()` bytes to `to`; a source that is not there fails the call.
    unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const _, to.as_mut_ptr().cast(), to.len(), &mut n) != 0 && n == to.len() }
}

fn write(dir: &Path, work: &[Work], console: &dyn Fn(&Hash) -> String) -> std::io::Result<(u64, u64)> {
    std::fs::create_dir_all(dir)?;
    let mut lines = String::new();
    for w in work {
        let _ = writeln!(lines, "{}name={}+{}", w.line, console(&w.names[0]), console(&w.names[1]));
    }
    std::fs::write(dir.join("work.txt"), lines)?;

    let mut index = String::new();
    let mut spans: Vec<(u32, u64, u32)> = work.iter().flat_map(|w| w.heaps).filter_map(|h| crate::obj::descriptor_heap::span(h as crate::obj::This)).collect();
    spans.sort_unstable();
    spans.dedup();
    for (kind, start, count) in spans {
        let _ = writeln!(index, "heap {kind:x} {start:x} {count:x}");
    }
    if let Some(at) = super::table_blocks::FREE.first() {
        let _ = writeln!(index, "ring {at:x}");
    }
    let mut runs: Vec<(u64, u64)> = Vec::new();
    for (at, len) in crate::mem::title().card_ranges().1 {
        match runs.last_mut() {
            Some(r) if r.0 + r.1 == at => r.1 += len,
            _ => runs.push((at, len)),
        }
    }
    let mut out = std::io::BufWriter::with_capacity(4 << 20, std::fs::File::create(dir.join("memory.bin"))?);
    let (mut seen, mut offset) = (0, 0u64);
    let mut buf = vec![0u8; 16 << 20];
    let mut data: Vec<(u64, u64, u64)> = Vec::new();
    for &(at, len) in &runs {
        let _ = writeln!(index, "run {at:x} {len:x}");
        seen += len;
        for start in (at..at + len).step_by(buf.len()) {
            let n = (at + len - start).min(buf.len() as u64) as usize;
            let whole = read(start, &mut buf[..n]);
            for (k, page) in buf[..n].chunks_mut(PAGE).enumerate() {
                let va = start + (k * PAGE) as u64;
                if !whole && !read(va, page) || page.iter().all(|&b| b == 0) {
                    continue;
                }
                out.write_all(page)?;
                match data.last_mut() {
                    Some(d) if d.0 + d.1 == va => d.1 += page.len() as u64,
                    _ => data.push((va, page.len() as u64, offset)),
                }
                offset += page.len() as u64;
            }
        }
    }
    out.flush()?;
    for (va, len, at) in data {
        let _ = writeln!(index, "data {va:x} {len:x} {at:x}");
    }
    std::fs::write(dir.join("memory.txt"), index)?;
    Ok((seen, offset))
}

/// Ends the process at once: no other thread sends anything more.
pub fn end() -> ! {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
    // SAFETY: ends this process.
    unsafe { TerminateProcess(GetCurrentProcess(), 0) };
    std::process::abort()
}

#[cfg(test)]
pub(super) mod tests;
