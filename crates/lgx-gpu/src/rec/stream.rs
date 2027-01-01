//! Mesh dispatches of translated programs ([`crate::pso::door`]): the mesh program runs as a
//! compute program and writes what it would have given the rasterizer to a stream ([`lgx_vk::stream`]); a draw reads it
//! back, one instance a group.
//!
//! A compute program cannot run inside a render pass, and a drain for each dispatch would cost more than the work. So the
//! programs of many dispatches run together, ahead of all their draws: at the first one after a title barrier the host
//! list is cut, and a command buffer of its own (the batch) is put between the two parts. The dispatches up to the next
//! title barrier join it ([`add`]), whatever else is drawn between them, and it is recorded when it takes no more
//! ([`Streams::close`]). That is right for the reason capped records may be copied early ([`super::capped`]): what a
//! mesh program reads was written before that barrier, or the title would have put another one behind the write.
//!
//! Batches take the halves of the stream in turn. The first of a list waits for all work before it; from then on only
//! one that takes the first half again waits for the vertex programs that read it, which covers the other half too.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use ash::vk;
use lgx_vk::stream::{DRAW, FIRST, HEAD, KINDS, LONG_STATS, MOST_GROUPS, RECORD, ROW, ROWS, Row, STATS, Stats, Stream, UNIT};
use lgx_vk::submit::{barrier, barrier_on};

use super::capped::Records;
use super::gate::Segment;
use super::leases::Unfinished;
use super::named;
use super::slab::Block;
use super::{AllocState, ListState, draw};
use crate::counters::{Counter, add as count, bump};
use crate::host::Host;
use crate::pso::key::Hash;
use crate::pso::spirv::{self, Half, WORDS};

/// MiB of one half (16 to 256).
pub const STREAM_MB: &str = "LGX_MESH_STREAM_MB";

/// Whether mesh programs run through the stream.
pub fn on(host: &Host) -> bool {
    spirv::on() || host.dev.mesh.is_none()
}

pub const LEAN: &str = "LGX_STREAM_LEAN";

/// Whether a batch's places are given beside the draws before it, with one wait behind both, and its counts are kept in
/// the card's memory (read once).
fn lean() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(LEAN))
}

const LONG: &str = "LGX_STREAM_LONG";

/// Whether batches may be longer than [`ROWS`], as far as those of their kind left room (read once).
fn long() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(LONG))
}

const ORDER: &str = "LGX_STREAM_ORDER";

/// Whether the dispatches of a batch go by program, where none writes title memory (read once).
fn by_program() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(ORDER))
}

const WORDS_ONLY: &str = "LGX_STREAM_WORDS";

/// Whether only the words that differ from the dispatch before are sent (read once).
fn changed_words() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(WORDS_ONLY))
}

// (The programs look for the number of a dispatch's first group behind the four words of its draw.)
const _: () = assert!(FIRST - DRAW == 16);

/// Bytes of a half. On an RX 5700 XT halves of 64 MiB left out dispatches in the city, which takes up to 94 MiB of one.
fn half_of(asked: Option<u64>) -> u64 {
    asked.map_or(128 << 20, |mb| mb.clamp(16, 256) << 20)
}

/// What a dispatch asks for.
#[derive(Clone, Copy)]
pub enum Ask {
    Groups(u32),
    Records(Records),
}

/// Dispatches of one program with one set of words, next to each other in the table.
struct Run {
    pipeline: vk::Pipeline,
    names: [Hash; 2],
    words: [u32; WORDS],
    first: u32,
    rows: u32,
}

/// A command buffer in the list that takes dispatches.
struct Batch {
    cb: vk::CommandBuffer,
    /// (Its list may be reset or freed with the batch open.)
    _open: Unfinished,
    table: Block,
    out: Block,
    /// Rows it has, and may have.
    rows: u32,
    most: u32,
    /// [`kind_of`] its first program.
    kind: u32,
    /// Units of the half taken by dispatches whose groups the CPU knows.
    known: u64,
    half: u64,
    turn: u32,
    runs: Vec<Run>,
    /// A program of it writes title memory too.
    writes: bool,
}

/// A list's batches.
#[derive(Default)]
pub struct Streams {
    open: Option<Batch>,
    /// Batches of the list since work of other lists may have come between.
    pub(super) turn: u32,
    /// What the dispatch being prepared asks for and the address of the list's [`AllocState`]; then the place of its draws.
    asked: Option<(Ask, usize)>,
    got: Option<(vk::Buffer, u64, u32)>,
    /// The half the draw being prepared reads.
    pub(super) reads: u64,
}

struct Shared {
    stream: Stream,
    stats: lgx_vk::HostBuffer,
}

/// What the batches of one kind asked for lately: the most of [`ROWS`] rows, in units, as the card noted it.
struct Asked {
    most: AtomicU32,
    batches: AtomicU32,
}

static ASKED: [Asked; KINDS as usize] = [const { Asked { most: AtomicU32::new(0), batches: AtomicU32::new(0) } }; KINDS as usize];

/// Batches of a kind between two looks at the card's note, and looks after which the card starts it anew.
const LOOK: u32 = 8;
const ANEW: u32 = 64;

/// The kind of a batch that starts with the programs `names`: the title draws its passes in the same order every frame,
/// so batches that start alike ask for about the same.
fn kind_of(names: &[Hash; 2]) -> u32 {
    let of = |h: &Hash| u32::from_le_bytes([h[0], h[1], h[2], h[3]]);
    (of(&names[0]) ^ of(&names[1]).rotate_left(7)) % KINDS
}

/// Rows a batch may have in a half of `room` units, if [`ROWS`] of its kind asked for `most` at most: as many as fill
/// half of it, as a sudden change of the view may ask for more than was noted. Never under [`ROWS`], nor over `top`.
fn rows_for(most: u32, room: u32, top: u32) -> u32 {
    match most {
        0 => ROWS.min(top),
        n => (room / 2 / n).max(1).saturating_mul(ROWS).min(top),
    }
}

/// `noted` by the card, and what was kept of the looks before: a peak fades by an eighth a look.
fn kept_of(noted: u32, kept: u32) -> u32 {
    noted.max(kept - kept / 8)
}

impl Shared {
    /// Rows for a new batch of `kind`.
    fn rows(&self, kind: u32) -> u32 {
        let top = self.stream.rows();
        if top <= ROWS {
            return top;
        }
        let a = &ASKED[kind as usize];
        let n = a.batches.fetch_add(1, Ordering::Relaxed);
        if n % LOOK == 0 {
            // SAFETY: a word of the counters' mapped memory. A note lost between the two comes again with the next batch.
            let noted = unsafe {
                let at = self.stats.ptr.add(STATS as usize).cast::<u32>().add(kind as usize);
                let noted = at.read_volatile();
                if n / LOOK % ANEW == ANEW - 1 {
                    at.write_volatile(0);
                }
                noted
            };
            a.most.store(kept_of(noted, a.most.load(Ordering::Relaxed)), Ordering::Relaxed);
        }
        rows_for(a.most.load(Ordering::Relaxed), self.stream.room(), top)
    }
}

thread_local! {
    /// The storage of the runs of the last batch recorded on this thread, for the next.
    static SPARE: std::cell::Cell<Vec<Run>> = const { std::cell::Cell::new(Vec::new()) };
}

static SHARED: OnceLock<Option<Shared>> = OnceLock::new();

fn shared(host: &Host) -> Option<&'static Shared> {
    SHARED
        .get_or_init(|| {
            let make = || -> lgx_vk::Result<Shared> {
                let stats = lgx_vk::HostBuffer::new(&host.dev, LONG_STATS, vk::BufferUsageFlags::STORAGE_BUFFER, lean())?;
                // SAFETY: a new buffer's mapped bytes.
                unsafe { stats.ptr.write_bytes(0, LONG_STATS as usize) };
                let asked = std::env::var(STREAM_MB).ok().and_then(|v| v.trim().parse().ok());
                let half = half_of(asked);
                let stream = Stream::with(&host.dev, half, long())?;
                tracing::info!(half_mib = half >> 20, rows = stream.rows(), "lgx: mesh programs run as compute programs, through a stream of two halves");
                Ok(Shared { stream, stats })
            };
            make().map_err(|e| tracing::error!(error = %e, "lgx: no stream for mesh programs; mesh dispatches are skipped")).ok()
        })
        .as_ref()
}

impl Streams {
    /// Takes no more dispatches into the open batch, and records it. False: the driver refused it.
    pub fn close(&mut self) -> bool {
        match self.open.take() {
            Some(b) => record(b),
            None => true,
        }
    }
}

/// A finished batch into its command buffer.
fn record(b: Batch) -> bool {
    use vk::{AccessFlags2 as A, PipelineStageFlags2 as S};
    let Some((host, shared)) = crate::host::vk().and_then(|h| Some((h, shared(h)?))) else { return false };
    let d = &host.dev.raw;
    // SAFETY: the head of the batch's own table; the list is not submitted yet.
    unsafe { b.table.write(&[b.rows, 0, 0, 0]) };
    let stream = named::name(shared.stream.buffer());
    // The half was used in this list already. The places touch nothing of the draws that read it, and the title's records
    // were written ahead of the list's cut, as on the turns without a wait: only the programs have to wait.
    let reused = lean() && b.turn != 0 && b.turn % 2 == 0;
    match b.turn {
        // (Draws of an earlier list may still read either half. What of the title's the programs read is behind its own
        // barriers: those for its vertex stages hold for compute too, the part of the list ahead of the cut has paid what
        // it owed, and every submission ends with a full barrier.)
        0 if named::level() >= 2 && stream.is_some() => {
            let (from, to) = ((S::VERTEX_SHADER | S::COMPUTE_SHADER, A::SHADER_WRITE), (S::COMPUTE_SHADER, A::SHADER_READ | A::SHADER_WRITE));
            barrier_on(d, b.cb, stream.as_slice(), &[], from, to);
        }
        0 => barrier(d, b.cb, S::ALL_COMMANDS, A::MEMORY_WRITE, S::COMPUTE_SHADER, A::SHADER_READ | A::SHADER_WRITE),
        n if n % 2 == 0 && !reused => {
            let (from, to) = ((S::VERTEX_SHADER | S::COMPUTE_SHADER, A::SHADER_WRITE), (S::COMPUTE_SHADER, A::SHADER_READ | A::SHADER_WRITE));
            match stream {
                Some(buffer) => barrier_on(d, b.cb, &[buffer], &[], from, to),
                None => barrier(d, b.cb, from.0, from.1, to.0, to.1),
            }
        }
        _ => {}
    }
    lgx_vk::submit::label(b.cb, || format!("mesh stream (places) turn {} rows {}", b.turn, b.rows));
    shared.stream.launch(b.cb, b.table.gpu, b.out.gpu, shared.stats.addr, b.kind);
    shared.stream.placed(b.cb, named::name(b.out.buffer), reused);
    super::program_time::stamp(b.cb, "mesh stream (places)", [[0; 32]; 2]);
    super::trail::past(b.cb, "mesh stream (places)");
    // (Its push constants end the heaps' bindings.)
    let mut heaps = false;
    let mut bound = vk::Pipeline::null();
    // (The last words sent. No dispatch of a batch waits for another, so their order says nothing.)
    let mut sent: Option<[u32; WORDS]> = None;
    let mut runs = b.runs;
    if by_program() && !b.writes {
        group(&mut runs, |r| r.pipeline);
    }
    for mut run in runs.drain(..) {
        if run.pipeline != bound {
            bound = run.pipeline;
            // SAFETY: a recording command buffer; the pipeline is never freed.
            unsafe { d.cmd_bind_pipeline(b.cb, vk::PipelineBindPoint::COMPUTE, bound) };
        }
        super::trail::label(b.cb, "mesh stream", &run.names);
        for (k, row) in (run.first..run.first + run.rows).enumerate() {
            let at = u64::from(row) * u64::from(RECORD);
            run.words[spirv::STREAM_BASE..][..2].copy_from_slice(&halves(b.out.gpu + at + FIRST));
            match sent.as_ref().filter(|_| k == 0 && changed_words()) {
                Some(before) => {
                    let now = run.words;
                    for words in changes(before, &now) {
                        spirv::send_range(host, b.cb, &mut heaps, &run.words, words);
                    }
                }
                None => {
                    let words = if k == 0 { 0..WORDS } else { spirv::STREAM_BASE..spirv::STREAM_BASE + 2 };
                    spirv::send_range(host, b.cb, &mut heaps, &run.words, words);
                }
            }
            sent = Some(run.words);
            // SAFETY: as above; the record is a dispatch's three words the program just placed.
            unsafe { d.cmd_dispatch_indirect(b.cb, b.out.buffer, b.out.offset + at) };
        }
        super::program_time::stamp(b.cb, "mesh stream", run.names);
        super::trail::note(b.cb, "mesh stream", run.names, &run.words);
    }
    SPARE.set(runs);
    let (to, reads) = readers(b.writes);
    match stream.filter(|_| !b.writes) {
        // (The vertex programs read nothing else of the batch's: their draws' records are shown already, unless the programs
        // wrote the counts in them.)
        Some(buffer) => barrier_on(d, b.cb, &[buffer, b.out.buffer], &[], (S::COMPUTE_SHADER, A::SHADER_WRITE), (to, reads)),
        None => barrier(d, b.cb, S::COMPUTE_SHADER, A::SHADER_WRITE, to, reads),
    }
    count(Counter::MeshStreamRows, u64::from(b.rows));
    super::close_host_list(b.cb)
}

/// What waits for a batch: its draws, whose length the programs say, and all else where one writes title memory (`writes`).
fn readers(writes: bool) -> (vk::PipelineStageFlags2, vk::AccessFlags2) {
    use vk::{AccessFlags2 as A, PipelineStageFlags2 as S};
    let (to, reads) = if writes { (S::ALL_COMMANDS, A::MEMORY_READ | A::MEMORY_WRITE) } else { (S::VERTEX_SHADER, A::SHADER_READ) };
    (to | S::DRAW_INDIRECT, reads | A::INDIRECT_COMMAND_READ)
}

/// Puts together what has the same `key`, in the order of the first of each; those of one key keep theirs.
fn group<T, K: Copy + PartialEq>(all: &mut [T], key: impl Fn(&T) -> K) {
    let mut seen: Vec<K> = Vec::new();
    all.sort_by_cached_key(|t| {
        let k = key(t);
        seen.iter().position(|s| *s == k).unwrap_or_else(|| {
            seen.push(k);
            seen.len() - 1
        })
    });
}

/// The parts of `now` that differ from `before`. Up to two words between two that differ go with them.
fn changes(before: &[u32; WORDS], now: &[u32; WORDS]) -> impl Iterator<Item = std::ops::Range<usize>> {
    let differs = |k: usize| before[k] != now[k];
    let mut at = 0;
    std::iter::from_fn(move || {
        let start = (at..WORDS).find(|&k| differs(k))?;
        let mut end = start + 1;
        while let Some(k) = (end..WORDS.min(end + 3)).find(|&k| differs(k)) {
            end = k + 1;
        }
        at = end;
        Some(start..end)
    })
}

fn halves(at: u64) -> [u32; 2] {
    [at as u32, (at >> 32) as u32]
}

/// Cuts the list and puts an empty batch of `kind` between its two parts, for `rows` and more.
fn open(s: &mut ListState, alloc: &AllocState, host: &Host, rows: u32, kind: u32) -> Option<()> {
    let shared = shared(host)?;
    let most = shared.rows(kind).max(rows);
    // SAFETY: the thread recording on the allocator; the references end with each call.
    let table = unsafe { alloc.slabs() }.alloc(&host.dev, HEAD + ROW * most as usize, 16)?;
    // SAFETY: as above.
    let out = unsafe { alloc.written() }.alloc(&host.dev, (RECORD * most) as usize, 16)?;
    if s.in_pass() {
        bump(Counter::PassesCapped);
    }
    // (All that title barriers still ask for is recorded in the old part.)
    let old = s.take_recording()?;
    let closed = super::close_host_list(old);
    if closed {
        s.segs.push(Segment { list: old, gates: std::mem::take(&mut s.gates), marks: std::mem::take(&mut s.marks), ends: false });
    }
    let (batch, new) = (super::open_host_list(s.kind, alloc), super::open_host_list(s.kind, alloc));
    let unfinished = batch.map(Unfinished);
    s.record_into(new);
    s.work = false;
    let (Some(open), Some(_), true) = (unfinished, new, closed) else {
        s.broken = true;
        return None;
    };
    let cb = open.0;
    s.segs.push(Segment { list: cb, gates: Vec::new(), marks: Vec::new(), ends: false });
    let turn = s.stream.turn;
    s.stream.turn += 1;
    s.stream.open = Some(Batch { cb, _open: open, table, out, rows: 0, most, kind, known: 0, half: shared.stream.half(turn), turn, runs: SPARE.take(), writes: false });
    s.stats.host_barriers += 3;
    bump(Counter::MeshStreamBatches);
    Some(())
}

/// Has the program `half` run ahead for the dispatch being prepared, with `user` and `spill` as its draw has them: the
/// command buffer to draw into, a new one if the list was cut. Called once nothing can refuse the dispatch any more, and
/// before its render pass begins. `None` without memory, for more records than a batch holds or for more groups than a half holds.
pub(super) fn add(s: &mut ListState, host: &Host, half: &Half, names: [Hash; 2], user: &[u32], spill: u64) -> Option<vk::CommandBuffer> {
    let (ask, alloc) = s.stream.asked.take()?;
    // SAFETY: borrowed by the [`run`] this call is inside of.
    let alloc = unsafe { &*(alloc as *const AllocState) };
    let units = half.layout.group_bytes() / UNIT;
    let stream = &shared(host)?.stream;
    let room = u64::from(stream.room());
    let (rows, known) = match ask {
        Ask::Groups(n) if n <= MOST_GROUPS => (1, (u64::from(n) + 1) * u64::from(units)),
        Ask::Groups(_) => return None,
        Ask::Records(r) => (r.max(), 0),
    };
    if rows > stream.rows() || known > room {
        return None;
    }
    let fits = s.stream.open.as_ref().is_some_and(|b| b.rows + rows <= b.most && b.known + known <= room);
    if !fits {
        s.broken |= !s.stream.close();
        open(s, alloc, host, rows, kind_of(&names))?;
    }
    let row = |src, count, index| Row { src, count, index, vertices: half.layout.row_vertices(), units, pad: 0 };
    let direct = match ask {
        Ask::Groups(n) => {
            // SAFETY: the thread recording on the allocator; a new block of three words.
            let at = unsafe { alloc.slabs() }.alloc(&host.dev, 12, 4)?;
            // SAFETY: as above.
            unsafe { at.write(&[n, 1, 1]) };
            Some(at.gpu)
        }
        Ask::Records(_) => None,
    };
    let b = s.stream.open.as_mut()?;
    let first = b.rows;
    for k in 0..rows {
        let row = match (ask, direct) {
            (Ask::Records(r), _) => row(r.at(k), r.count(), k),
            (_, src) => row(src?, 0, 0),
        };
        // SAFETY: row `first + k` is under the batch's `most`, inside the block; the list is not submitted yet.
        unsafe { b.table.cpu.add(HEAD + ROW * (first + k) as usize).cast::<Row>().write_unaligned(row) };
    }
    (b.rows, b.known) = (first + rows, b.known + known);
    b.writes |= half.layout.writes_memory();
    let mut words = draw::push_words(vk::PipelineBindPoint::COMPUTE, user, 0, spill);
    words[spirv::STREAM_ADDRESS..][..2].copy_from_slice(&halves(b.half));
    match b.runs.last_mut() {
        Some(last) if last.pipeline == half.pipeline.raw && last.words == words => last.rows += rows,
        _ => b.runs.push(Run { pipeline: half.pipeline.raw, names, words, first, rows }),
    }
    s.stream.reads = b.half;
    s.stream.got = Some((b.out.buffer, b.out.offset + u64::from(first) * u64::from(RECORD) + DRAW, rows));
    s.recording()
}

/// Records a mesh dispatch through the stream. False: skipped, the reason in `skip`.
pub(super) fn run(s: &mut ListState, alloc: &AllocState, ask: Ask) -> bool {
    s.stream.asked = Some((ask, std::ptr::from_ref(alloc) as usize));
    let ready = draw::prepare_as(s, false, true);
    s.stream.asked = None;
    let got = s.stream.got.take();
    let (Some((cb, _)), Some((buffer, offset, rows)), Some(host)) = (ready, got, crate::host::vk()) else { return false };
    // SAFETY: inside the pass `prepare_as` began, with the draw's pipeline bound; the records are placed by the batch
    // ahead of this command buffer, in a slab with INDIRECT_BUFFER usage.
    unsafe { host.dev.raw.cmd_draw_indirect(cb, buffer, offset, rows, RECORD) };
    draw::finish(s);
    true
}

/// Logs what ran, if anything did since the last report.
pub fn report() {
    static LAST: Mutex<Stats> = Mutex::new(Stats { run: 0, over: 0, left: 0, most: 0 });
    let Some(shared) = SHARED.get().and_then(Option::as_ref) else { return };
    // SAFETY: the counters' mapped memory.
    let now = unsafe { Stats::read(shared.stats.ptr) };
    let before = std::mem::replace(&mut *LAST.lock().unwrap_or_else(|e| e.into_inner()), now);
    if now != before {
        tracing::info!(
            run = now.run.wrapping_sub(before.run),
            over_a_limit = now.over.wrapping_sub(before.over),
            without_room = now.left.wrapping_sub(before.left),
            most_of_a_half_mib = u64::from(now.most) * u64::from(UNIT) >> 20,
            half_mib = u64::from(shared.stream.room()) * u64::from(UNIT) >> 20,
            "lgx: mesh dispatches through the stream since the last report"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_follow_the_card() {
        assert_eq!(half_of(None), 128 << 20);
        assert_eq!((half_of(Some(1)), half_of(Some(999))), (16 << 20, 256 << 20));
    }

    /// The programs say how long their draws are, so the draws wait for them.
    #[test]
    fn draws_wait_for_their_length() {
        use vk::{AccessFlags2 as A, PipelineStageFlags2 as S};
        for writes in [false, true] {
            let (to, reads) = readers(writes);
            assert!(to.contains(S::DRAW_INDIRECT) && reads.contains(A::INDIRECT_COMMAND_READ), "{writes}");
        }
        assert_eq!(readers(false), (S::VERTEX_SHADER | S::DRAW_INDIRECT, A::SHADER_READ | A::INDIRECT_COMMAND_READ));
    }

    #[test]
    fn a_batch_is_as_long_as_its_kind_leaves_room() {
        let (room, mib) = ((128u32 << 20) / UNIT, (1u32 << 20) / UNIT);
        // Nothing known: as without the switch.
        assert_eq!(rows_for(0, room, 512), 128);
        assert_eq!([94, 44, 30, 16, 1].map(|n| rows_for(n * mib, room, 512)), [128, 128, 256, 512, 512]);
        assert_eq!(rows_for(1, room, ROWS), ROWS);
        assert_eq!(rows_for(u32::MAX, room, 512), 128);
        // A peak is gone after some looks, a higher note counts at once.
        assert_eq!((kept_of(9, 100), kept_of(200, 100), kept_of(0, 0)), (88, 200, 0));
    }

    #[test]
    fn runs_go_by_program_and_keep_their_order_in_it() {
        let mut runs = vec![(1, 'a'), (2, 'b'), (1, 'c'), (3, 'd'), (2, 'e'), (1, 'f'), (1, 'g')];
        group(&mut runs, |r| r.0);
        assert_eq!(runs, [(1, 'a'), (1, 'c'), (1, 'f'), (1, 'g'), (2, 'b'), (2, 'e'), (3, 'd')]);
        let mut none: Vec<(u32, u32)> = Vec::new();
        group(&mut none, |r| r.0);
        assert!(none.is_empty());
    }

    /// What was sent, with the parts that are sent of the next, is the next.
    #[test]
    fn the_changed_words_make_the_whole() {
        let before: [u32; WORDS] = std::array::from_fn(|k| k as u32);
        let (mut now, mut card) = (before, before);
        assert_eq!(changes(&before, &now).count(), 0);
        for k in [0, 3, 7, 8, spirv::STREAM_BASE, spirv::STREAM_BASE + 1] {
            now[k] += 100;
        }
        let parts: Vec<_> = changes(&before, &now).collect();
        assert_eq!(parts, [0..4, 7..9, spirv::STREAM_BASE..spirv::STREAM_BASE + 2]);
        for part in parts {
            card[part.clone()].copy_from_slice(&now[part]);
        }
        assert_eq!(card, now);
    }
}
