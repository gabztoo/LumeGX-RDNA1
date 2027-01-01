//! Buffers whose card memory follows their use: ray tracing's structure memory and positions'
//! pool (`crate::rt`) and the buffers of streamed geometry's pieces (`crate::pieces`), named by
//! addresses that must not change but used in a part of their size.
//!
//! A [`Sparse`] is a D3D12 reserved buffer (`CreateReservedResource`): its address range is its
//! whole size, and card memory is mapped into it chunk by chunk, a chunk a whole number of
//! 64 KiB tiles (`ID3D12CommandQueue::UpdateTileMappings`, whose ranges count "in tiles (not
//! bytes)"; a reserved resource may "have tiles from multiple heaps"). The memory of a chunk is
//! a piece of a heap of `crate::heaps` (kind `Card`, or `Models` for the streamed geometry's with
//! `LARP_MODEL_HEAPS` on a small card, [`crate::heaps::Tiles`]), counted in the
//! memory account (`crate::hostmem`, the pool of the buffer's [`Class`]) while the chunk holds
//! it and back in the heaps when it does not. A buffer's layout is row-major, reserved or not, so its bytes
//! are where a whole buffer's are.
//!
//! Reserved resources need tiled resources tier 1 (`D3D12_FEATURE_D3D12_OPTIONS`); below it
//! they "cannot be used, not even for buffers". There, or where the creation fails,
//! [`Sparse::new`] makes nothing and the caller makes the buffer whole.
//!
//! "Mappings start off all NULL when a resource is initially created", and on tier 1 "GPU
//! reads or writes to NULL mappings are undefined": nothing may touch a chunk that is not
//! mapped. So what uses bytes of a buffer holds a [`Span`] of them ([`Sparse::span`]): each
//! chunk it touches counts one more user, and a chunk with no memory takes its piece then, at
//! the call, so that a want of heap memory is known where the work can still be refused. The
//! span's drop counts the users down. A chunk is unmapped (no memory), taken (its piece, the
//! mapping not yet on a queue) or mapped. A taken chunk whose users go to none gives its piece
//! back at once: nothing on a queue maps it. A mapped chunk with no user for [`IDLE_US`] is
//! unmapped: a structure freed and another built in its place a frame later costs no queue
//! operation. (Not one of ray tracing's where [`rays`] says so.)
//!
//! Acceleration structures (the ray-tracing specification, "Acceleration structure memory
//! restrictions"): "if a tile is ever mapped into an ASB and a non-ASB simultaneously ... this
//! is an error", so a piece is in one buffer at a time: it goes back to the heaps only after
//! its mapping to NULL has run ([`send`]), and a buffer that ends maps its chunks to NULL
//! before its pieces go. "Mapping a tile into or out of an acceleration structure invalidates
//! that tile's contents": a chunk is mapped before the first build into it, and unmapped only
//! with no user, so with no structure that lies in it.
//!
//! The queue operations ([`send`], from `Host::submit` beside the layer's other sends, ahead of
//! the submission's lists and under the submission lock): every taken chunk is mapped, on the
//! graphics queue, the send marked so that every compute submission from here on goes behind
//! it; every chunk to be unmapped is mapped to NULL there, behind every compute flight in the
//! air, and its piece goes back once the submission has finished (`crate::host::retire`). All
//! of a buffer's mappings go to the one queue, so they run in the order they were decided. A
//! span taken while a list is recorded has its chunks mapped at the start of the next
//! submission, whichever it is, ahead of that submission's lists; the list is submitted then or
//! later, behind the mapping in the graphics queue's order or by the compute queue's wait for
//! the sends.
//!
//! The pieces' buffers ([`Class::Geometry`]) are written from the copy queue (a piece's bytes
//! going up, `Host::pieces_send`), which nothing above orders against the graphics queue. So
//! every send that maps a chunk of theirs is followed by a signal of a fence of its own on the
//! graphics queue (`Host::geometry_tiles_sent`), and the copy queue waits for it before the
//! copies of that submission or any later one (`Host::copies_behind_tiles`): a copy into a
//! piece runs with the piece's chunks mapped. An unmapping needs no such wait: a chunk is
//! unmapped only when no piece holds it, and one a piece takes after that is mapped anew, behind
//! the unmapping on the same queue. A copy queued for a piece released since
//! may run with its chunk unmapped, and is dropped there: such a buffer is reserved only from
//! tier 2, where "writes to NULL mappings are discarded" and reads of them give zeros (a read
//! rounded up past a piece's end may reach a chunk with no memory).
//!
//! **Tiles of zeros** ([`zero_heap`], `LARP_ZERO_TILE`). From tier 2 on D3D12 promises zeros for a read of a tile
//! mapped to NULL. An RX 9000 card (R9700, driver 32.0.32029.2010) keeps that for vector loads, but one scalar load
//! of such a tile (a raw view read at one address by the whole wave) lost it after 12.6 s, with 0x887A0006 and no
//! address. Mesa names the fault for GFX10 to GFX12 (`has_smem_with_null_prt_bug`). So on AMD cards from the RX 6000
//! on, a tile without memory of its own shows one tile of zeros, from the buffer's making on and again from the very
//! call that takes a chunk's memory out: no moment of NULL lies between. An RX 5700 XT gave zeros for scalar loads
//! too, and stays with NULL, as other makers' cards do.
//!
//! D3D12 has no mapping that only reads, so what writes is kept off that tile:
//! - copies of the pieces' bytes: one whose chunk has no memory when it is sent is left out ([`has_memory`]); written
//!   to NULL it was dropped as well;
//! - what programs and the title's own copies write: declared at the recording ([`Sparse::wrote`]). A list sent long
//!   after the piece was released may still write. So a chunk ever declared written shows a second tile, whose bytes
//!   may be such a write's. A read there gives those in place of zeros; it does not lose the card;
//! - the passes that write positions write inside a span they hold; that pool has a tile of its own all the same.
//!
//! A write nobody told of would show in every such place: the tiles are read back once a minute ([`watch`]).
//!
//! The structures' buffers keep NULL. "If a tile is ever mapped into an ASB and a non-ASB simultaneously this is an
//! error", and "mapping a tile into or out of an acceleration structure invalidates that tile's contents": there
//! would be no zeros to rely on. No program reads them but by a ray query, and what names one holds its span.
//!
//! **Ray tracing's memory stays mapped** ([`rays`], `LARP_RT_STAYS_MAPPED`, for AMD cards with ray queries). By this
//! module's account nothing that runs names a structure whose chunk is unmapped. Other projects still saw an RX 9000 card
//! lost in the title's rays with such unmappings and not without. With the switch a chunk of the structures or of their
//! positions stays with its buffer when its last user goes ([`Registry::kept`]), and a buffer that ended gives its chunks
//! back once the submissions started before its end have finished and [`ENDED_US`] have gone.
//! The memory is nobody's need: while the card is short ([`crate::cardmem::short`], what the other stores give back
//! by; looked at once a second), kept chunks go, [`AT_ONCE`] of a buffer in one submission. And a taker for whom no heap
//! could be had gets the memory of a kept chunk of the same kind and size ([`Registry::take_kept`]), so that no structure
//! is refused while memory lies idle here: the next [`send`] maps the old place to NULL and then the new one to that
//! memory, on one queue, behind all compute flights as every unmapping.
//! (From ka1qux/clancy-larp 03d2b36c and da74b821, after the Mandy project's 8e9ef03a2.)
//!
//! Lock order: [`SPARSE`] is taken under any of `crate::rt`'s locks (a span dropped with a
//! structure's record, a range of the positions' pool, what a top level holds or what a heap
//! slot shows, under the lock of what held it) and under `crate::pieces`' state (a piece's
//! span taken and dropped), never before one; under it only the heaps'
//! lock is taken (a chunk's piece taken or given back), and under that the list of what was
//! made (`crate::made`, a new heap). The submission lock is held around
//! [`send`] and never taken under [`SPARSE`]; nothing is retired under it.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::Interface;

/// D3D12's tile.
const TILE: u64 = D3D12_TILED_RESOURCE_TILE_SIZE_IN_BYTES as u64;

/// How long a mapped chunk stands with no user before it is unmapped, in microseconds.
const IDLE_US: u64 = 2_000_000;

/// [`IDLE_US`], or what `LARP_STRESS_TILES_IDLE_MS` says: a test's switch. At 0 every chunk goes at the first submission
/// after its last user, so memory taken from under work of the card's is found in minutes, not hours.
fn idle_us() -> u64 {
    static US: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *US.get_or_init(|| {
        let ms: Option<u64> = std::env::var("LARP_STRESS_TILES_IDLE_MS").ok().and_then(|v| v.trim().parse().ok());
        if let Some(ms) = ms {
            tracing::warn!(ms, "LARP_STRESS_TILES_IDLE_MS: a test's switch, chunks with no user are unmapped after this long");
        }
        ms.map_or(IDLE_US, |ms| ms.saturating_mul(1000))
    })
}

/// What a buffer is for, for the counts.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Class {
    /// The positions' pool.
    Positions = 0,
    /// The title's structure memory.
    Structures = 1,
    /// The buffers of streamed geometry's pieces.
    Geometry = 2,
}

/// How many [`Class`]es there are.
const CLASSES: usize = 3;

impl Class {
    /// The pool of the memory account its chunks' memory is counted in.
    fn pool(self) -> crate::hostmem::Pool {
        match self {
            Class::Positions | Class::Structures => crate::hostmem::Pool::RayTracing,
            Class::Geometry => crate::hostmem::Pool::Geometry,
        }
    }

    /// The least tiled resources tier a buffer of it is reserved at: where nothing touches a
    /// chunk that is not mapped, the first; where a read or a late write may (module comment,
    /// the pieces' buffers), the second.
    fn tier(self) -> i32 {
        match self {
            Class::Positions | Class::Structures => D3D12_TILED_RESOURCES_TIER_1.0,
            Class::Geometry => D3D12_TILED_RESOURCES_TIER_2.0,
        }
    }
}

/// A reserved buffer, mapped where it is used. Its memory is let go when the last holder drops
/// it: the owner and every [`Span`] of it.
pub(crate) struct Sparse {
    id: u64,
    resource: ID3D12Resource,
    width: u64,
    /// A chunk's bytes: whole tiles.
    chunk: u64,
    class: Class,
    /// The chunks ever declared written ([`Sparse::wrote`]); none where its tiles without memory are NULL.
    marks: Arc<Marks>,
}

/// A bit a chunk, set once and for good.
struct Marks(Box<[AtomicU64]>);

impl Marks {
    fn new(chunks: u64) -> Marks {
        Marks((0..chunks.div_ceil(64)).map(|_| AtomicU64::new(0)).collect())
    }

    fn has(&self, c: u32) -> bool {
        self.0.get(c as usize / 64).is_some_and(|w| w.load(Ordering::Relaxed) >> (c % 64) & 1 != 0)
    }

    /// Sets `c`'s: whether it was not set.
    fn set(&self, c: u32) -> bool {
        self.0.get(c as usize / 64).is_some_and(|w| w.fetch_or(1 << (c % 64), Ordering::Relaxed) >> (c % 64) & 1 == 0)
    }
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Sparse {}
// SAFETY: as above.
unsafe impl Sync for Sparse {}

/// Chunks `first` to `last` of a [`Sparse`] in use: mapped from the next submission on, and not
/// unmapped while the span is held.
pub(crate) struct Span {
    sparse: Arc<Sparse>,
    first: u32,
    last: u32,
}

/// A chunk with memory: its users, its piece, whether its mapping was sent, and since when it
/// has had no user (the time its last user went, in [`crate::host::now_us`]'s microseconds).
struct Chunk {
    users: u32,
    tiles: crate::heaps::Tiles,
    mapped: bool,
    /// Its piece was another chunk's ([`Registry::take_kept`]), which the queue has mapped until this one's mapping is sent.
    moved: bool,
    idle_at: Option<u64>,
}

/// Whether idle chunks of ray tracing's buffers stay mapped (module comment): `LARP_RT_STAYS_MAPPED` 1, or
/// [`RAYS_STAY`] where it is not set; on AMD cards with ray queries alone.
fn rays_stay(switch: crate::caps::Switch, amd: bool, queries: bool) -> bool {
    use crate::caps::Switch;
    amd && queries
        && match switch {
            Switch::On => true,
            Switch::Off => false,
            Switch::Auto => RAYS_STAY,
        }
}

/// What `auto` of `LARP_RT_STAYS_MAPPED` is: off until the memory it costs is known.
const RAYS_STAY: bool = false;

/// [`rays_stay`] on this host, chosen once.
fn rays(host: &crate::host::Host) -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        const VAR: &str = "LARP_RT_STAYS_MAPPED";
        let (amd, queries) = (host.caps.amd(), larp_shader::emit::host_ray_queries());
        let on = rays_stay(crate::caps::Switch::from_env_or(VAR, crate::caps::Switch::Auto), amd, queries);
        crate::caps::said(
            "ray tracing's idle memory stays mapped until the card is short (LARP_RT_STAYS_MAPPED)",
            VAR,
            on,
            if amd && queries { "off unless asked for" } else { "for AMD cards with ray queries" },
        );
        on
    })
}

/// How many kept chunks of one buffer go in one submission: hundreds at once would hold up the queue's one send.
const AT_ONCE: usize = 8;

/// How long the chunks of a buffer of ray tracing's stay mapped past its end at least, in microseconds, with [`rays`].
const ENDED_US: u64 = 100_000;

/// What [`plan`] goes by for ray tracing's buffers.
#[derive(Clone, Copy, Default)]
struct Rays {
    /// [`rays`].
    stay: bool,
    /// The card is short of memory: what is kept goes.
    short: bool,
    /// The last submission finished.
    finished: u64,
}

impl Rays {
    /// Whether an idle chunk of `class` is kept.
    fn keeps(&self, class: Class) -> bool {
        self.stay && !self.short && class != Class::Geometry
    }

    /// Whether the chunks of a buffer of `class` that ended so may go at `now`.
    fn may_end(&self, class: Class, end: &End, now: u64) -> bool {
        !self.stay || class == Class::Geometry || self.finished >= end.after && (self.short || now >= end.at.saturating_add(ENDED_US))
    }
}

/// When a buffer ended: the last submission started by then, the time in microseconds and the frame.
#[derive(Clone, Copy)]
struct End {
    after: u64,
    at: u64,
    frame: u64,
}

impl End {
    fn now() -> End {
        End { after: crate::host::submissions().0, at: crate::host::now_us(), frame: crate::frame::current() }
    }
}

/// A buffer that is gone, for the report of a lost card: its addresses, what it was for, the frame it ended in and the one
/// its last memory was taken out in.
struct Gone {
    gpu: u64,
    width: u64,
    class: Class,
    ended: u64,
    left: u64,
}

/// How many of them are remembered, the latest.
const GONE: usize = 64;

/// The card was short at the last look ([`second`]), or a heap was refused since.
static SHORT: AtomicBool = AtomicBool::new(false);
/// Bytes of idle chunks kept ([`Registry::kept`]) of the positions' pool and of the structures: now, and the most at any
/// look; and the bytes given back since the start.
static KEPT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static KEPT_MOST: AtomicU64 = AtomicU64::new(0);
static KEPT_BACK: AtomicU64 = AtomicU64::new(0);

/// Once a second: whether the card is short, how much is kept, and the look at the tiles of zeros.
pub(crate) fn second() {
    watch::second();
    let Some(host) = crate::host::host() else { return };
    if !rays(host) {
        return;
    }
    let short = crate::cardmem::short();
    SHORT.store(short, Ordering::Relaxed);
    let r = registry();
    let kept = r.kept_bytes();
    for (is, now) in KEPT.iter().zip(kept) {
        is.store(now, Ordering::Relaxed);
    }
    KEPT_MOST.fetch_max(kept.iter().sum(), Ordering::Relaxed);
    if short && !r.kept.is_empty() {
        PENDING.store(true, Ordering::Release);
    }
}

/// What ray tracing's idle chunks hold, for the card's memory line; nothing where none was ever kept.
fn kept_line(kept: [u64; 2], most: u64, back: u64) -> String {
    if most == 0 && back == 0 {
        return String::new();
    }
    let mb = |b: u64| b >> 20;
    format!(
        "; ray tracing's idle memory kept mapped (LARP_RT_STAYS_MAPPED) {} MB (structures {}, positions {}), at most {}, given back for a \
         short card {} since the start",
        mb(kept[0] + kept[1]),
        mb(kept[1]),
        mb(kept[0]),
        mb(most),
        mb(back)
    )
}

/// A buffer alive, by its id: its chunks with memory, by index. `dead`: its owner and spans are
/// gone; its mapped chunks are mapped to NULL at the next [`send`], then it goes.
struct Entry {
    resource: ID3D12Resource,
    chunk: u64,
    width: u64,
    class: Class,
    chunks: BTreeMap<u32, Chunk>,
    dead: bool,
    /// Its first address on the card.
    gpu: u64,
    marks: Arc<Marks>,
    /// The heap whose tiles its tiles without memory show; none: NULL.
    zeros: Option<ID3D12Heap>,
    /// The heap of [`ZERO_RUN`] bytes that all its tiles show at first, if it is a wide one ([`zero_run`]).
    run: Option<ID3D12Heap>,
}

impl Entry {
    /// The mapping of all its tiles as it is made. (A chunk written already goes to its own tile in the same [`send`].)
    fn without_all(&self) -> Vec<Op> {
        let all = (self.width / TILE) as u32;
        if let Some(run) = &self.run {
            let each = (ZERO_RUN / TILE) as u32;
            return (0..all)
                .step_by(each as usize)
                .map(|tile| Op { resource: self.resource.clone(), tile, tiles: each.min(all - tile), to: To::Memory(run.clone(), 0) })
                .collect();
        }
        let to = self.zeros.clone().map_or(To::Null, |heap| To::Zeros(heap, zero_tile(self.class, false)));
        vec![Op { resource: self.resource.clone(), tile: 0, tiles: all, to }]
    }

    /// The mapping of chunk `c` without memory.
    fn without(&self, c: u32) -> Op {
        let tiles = (self.chunk / TILE) as u32;
        Op {
            resource: self.resource.clone(),
            tile: c * tiles,
            tiles,
            to: match &self.zeros {
                Some(heap) => To::Zeros(heap.clone(), zero_tile(self.class, self.marks.has(c))),
                None => To::Null,
            },
        }
    }
}

/// The buffers alive and the work for the next [`send`]: chunks taken (to be mapped), chunks
/// whose last user went (by that time, oldest first; one used again since is passed over), and
/// buffers ended with chunks mapped.
struct Registry {
    buffers: BTreeMap<u64, Entry>,
    next: u64,
    to_map: BTreeSet<(u64, u32)>,
    idle: VecDeque<(u64, u64, u32)>,
    dead: Vec<(u64, End)>,
    /// Ray tracing's chunks that stood idle for their time and stay mapped ([`rays`]); one used again since is passed over.
    kept: BTreeSet<(u64, u32)>,
    /// The unmappings of chunks whose memory was given to others ([`Registry::take_kept`]).
    moved: Vec<Op>,
    /// Pieces so given whose taker went before they were mapped: they go back once those unmappings have run.
    late: Vec<crate::heaps::Tiles>,
    /// The buffers gone, the latest last.
    gone: VecDeque<Gone>,
    /// Buffers just made whose tiles are to show zeros.
    fresh: Vec<u64>,
    /// Chunks without memory first declared written, for the other tile.
    marked: Vec<(u64, u32)>,
}

impl Registry {
    /// Chunk `c` of buffer `id`, if it is mapped and nobody uses it.
    fn unused(&self, id: u64, c: u32) -> Option<&Entry> {
        self.buffers.get(&id).filter(|e| !e.dead && e.chunks.get(&c).is_some_and(|k| k.mapped && k.users == 0))
    }

    /// Which kept chunks go now, chunks idle for `stands` at `now`: [`AT_ONCE`] of a buffer. The rest stay kept. (One used
    /// since and idle again stands in `idle` too: it goes in its turn there.)
    fn give_back(&mut self, now: u64, stands: u64) -> Vec<(u64, u32)> {
        let mut given: Vec<(u64, u32)> = Vec::new();
        let mut of = (0, 0);
        // (In the order of the buffers.)
        for (id, c) in std::mem::take(&mut self.kept) {
            let idle_at = self.unused(id, c).and_then(|e| e.chunks.get(&c)?.idle_at);
            if !idle_at.is_some_and(|at| at.saturating_add(stands) <= now) {
                continue;
            }
            if of.0 != id {
                of = (id, 0);
            }
            if of.1 == AT_ONCE {
                self.kept.insert((id, c));
                continue;
            }
            of.1 += 1;
            given.push((id, c));
        }
        given
    }

    /// The memory of a kept chunk of `class` and of `chunk` bytes, for another chunk: its unmapping waits for the next
    /// [`send`], ahead of any mapping.
    fn take_kept(&mut self, class: Class, chunk: u64) -> Option<crate::heaps::Tiles> {
        let fits = |&(id, c): &(u64, u32)| self.unused(id, c).is_some_and(|e| e.class == class && e.chunk == chunk);
        let (id, c) = self.kept.iter().copied().find(fits)?;
        self.kept.remove(&(id, c));
        let e = self.buffers.get_mut(&id)?;
        let k = e.chunks.remove(&c)?;
        self.moved.push(e.without(c));
        MAPPED[class as usize].fetch_sub(1, Ordering::Relaxed);
        UNMAPS[class as usize].fetch_add(1, Ordering::Relaxed);
        HELD[class as usize].fetch_sub(chunk, Ordering::Relaxed);
        KEPT_BACK.fetch_add(chunk, Ordering::Relaxed);
        Some(k.tiles)
    }

    /// The bytes of the chunks kept: the positions' pool's, the structures'.
    fn kept_bytes(&self) -> [u64; 2] {
        let mut bytes = [0; 2];
        for e in self.kept.iter().filter_map(|&(id, c)| self.unused(id, c)) {
            bytes[usize::from(e.class == Class::Structures)] += e.chunk;
        }
        bytes
    }

    /// `e`, taken out of [`Registry::buffers`], is gone; it ended in frame `ended`.
    fn gone(&mut self, e: &Entry, ended: u64) {
        if self.gone.len() >= GONE {
            self.gone.pop_front();
        }
        self.gone.push_back(Gone { gpu: e.gpu, width: e.width, class: e.class, ended, left: crate::frame::current() });
    }

    /// The buffer gone last that had `address`.
    fn had(&self, address: u64) -> Option<&Gone> {
        self.gone.iter().rev().find(|g| address >= g.gpu && address - g.gpu < g.width)
    }
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Registry {}

static SPARSE: Mutex<Registry> = Mutex::new(Registry {
    buffers: BTreeMap::new(),
    next: 0,
    to_map: BTreeSet::new(),
    idle: VecDeque::new(),
    dead: Vec::new(),
    kept: BTreeSet::new(),
    moved: Vec::new(),
    late: Vec::new(),
    gone: VecDeque::new(),
    fresh: Vec::new(),
    marked: Vec::new(),
});

fn registry() -> std::sync::MutexGuard<'static, Registry> {
    SPARSE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether [`send`] has work: set under [`SPARSE`]'s lock, read without it.
static PENDING: AtomicBool = AtomicBool::new(false);

/// The device's tiled resources tier, asked once (-1: not yet).
static TIER: AtomicI32 = AtomicI32::new(-1);

/// Per [`Class`]: reserved buffers alive, their bytes, bytes of chunks with memory, chunks
/// mapped; buffers made whole in place of reserved ones and spans refused for want of heap
/// memory, since the start; chunks mapped and unmapped since the last report.
static BUFFERS: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static RESERVED: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static HELD: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static MAPPED: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static WHOLE: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static REFUSED: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static MAPS: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static UNMAPS: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];

/// The tiles of [`zero_heap`]: the pieces' chunks, theirs ever declared written, the positions' pool.
const ZERO_TILES: u64 = 3;

/// Which of them a tile without memory shows.
fn zero_tile(class: Class, written: bool) -> u32 {
    match class {
        Class::Positions => 2,
        _ => u32::from(written),
    }
}

/// Whether tiles without memory show zeros (module comment): `LARP_ZERO_TILE` 1 or 0, else AMD cards but the RX 5000.
fn zeros_wanted(set: Option<&str>, amd: bool, generation: Option<crate::amdgen::AmdGen>) -> bool {
    match set.map(str::trim) {
        Some("1") => true,
        Some("0") => false,
        _ => amd && generation != Some(crate::amdgen::AmdGen::Rdna1),
    }
}

/// [`zeros_wanted`] of this run's card.
pub(crate) fn zeros(host: &crate::host::Host) -> bool {
    zeros_wanted(std::env::var("LARP_ZERO_TILE").ok().as_deref(), host.caps.amd(), host.caps.amd_generation)
}

struct Zeros(Option<ID3D12Heap>);
// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for Zeros {}
// SAFETY: as above.
unsafe impl Sync for Zeros {}

static ZERO_HEAP: std::sync::OnceLock<Zeros> = std::sync::OnceLock::new();

/// The heap with the tiles of zeros, made once and kept for good; none where they are not wanted or could not be had.
fn zero_heap(host: &crate::host::Host) -> Option<&'static ID3D12Heap> {
    ZERO_HEAP.get_or_init(|| {
        let set = std::env::var("LARP_ZERO_TILE").ok();
        let on = zeros_wanted(set.as_deref(), host.caps.amd(), host.caps.amd_generation);
        let made = on.then(|| make_zero_heap(&host.device, ZERO_TILES * TILE));
        let says = match &made {
            None => "read nothing, as Direct3D has it".to_owned(),
            Some(Ok(_)) => "show a tile of zeros".to_owned(),
            Some(Err(e)) => format!("read nothing: no memory for a tile of zeros ({e})"),
        };
        tracing::info!("reserved buffers: places without memory {says} (LARP_ZERO_TILE=auto, 1, 0)");
        let heap = made.and_then(Result::ok);
        if let Some(heap) = &heap {
            crate::hostmem::heap(crate::hostmem::Pool::Geometry, heap);
        }
        Zeros(heap)
    })
    .0
    .as_ref()
}

/// Buffers of this width and more are made to show zeros by runs of [`ZERO_RUN`] bytes: the driver takes about 50
/// microseconds for each tile that shows one tile again, which held the submitting thread for 3 s over 3.75 GB and
/// 18 s over 16 GB (R9700).
const WIDE: u64 = 1 << 30;
const ZERO_RUN: u64 = 16 << 20;

/// The heap of [`ZERO_RUN`] bytes of zeros, made at the first wide buffer and kept; none: by single tiles.
fn zero_run(host: &crate::host::Host) -> Option<&'static ID3D12Heap> {
    static RUN: std::sync::OnceLock<Zeros> = std::sync::OnceLock::new();
    RUN.get_or_init(|| {
        let heap = make_zero_heap(&host.device, ZERO_RUN).ok();
        if let Some(heap) = &heap {
            crate::hostmem::heap(crate::hostmem::Pool::Geometry, heap);
        }
        Zeros(heap)
    })
    .0
    .as_ref()
}

/// A heap of `bytes`. (Not `D3D12_HEAP_FLAG_CREATE_NOT_ZEROED`: it starts zeroed.)
fn make_zero_heap(device: &ID3D12Device, bytes: u64) -> windows::core::Result<ID3D12Heap> {
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: bytes,
        Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    };
    let mut made: Option<ID3D12Heap> = None;
    // SAFETY: plain creation of a heap.
    unsafe { device.CreateHeap(&desc, &mut made)? };
    crate::lastchanges::note(crate::lastchanges::Kind::OtherHeapMade, desc.SizeInBytes >> 10);
    made.ok_or_else(windows::core::Error::empty)
}

/// Whether the bytes `[at, at + len)` of `buffer` have memory on the queue: always, but in a reserved buffer here with
/// a chunk of them not mapped. Under the submission lock, behind [`send`].
pub(crate) fn has_memory(buffer: &ID3D12Resource, at: u64, len: u64) -> bool {
    let r = registry();
    let Some(e) = r.buffers.values().find(|e| e.resource.as_raw() == buffer.as_raw()) else { return true };
    let last = (at + len.max(1) - 1) / e.chunk;
    (at / e.chunk..=last).all(|c| e.chunks.get(&(c as u32)).is_some_and(|k| k.mapped))
}

/// How many tiles of the reserved buffers have no memory, for the card's memory line.
pub(crate) fn line() -> String {
    let Ok(r) = SPARSE.try_lock() else { return String::new() };
    let (mut zeros, mut null, mut marked) = (0u64, 0u64, 0u64);
    for e in r.buffers.values() {
        let mapped = e.chunks.values().filter(|k| k.mapped).count() as u64;
        let tiles = (e.width / e.chunk - mapped) * (e.chunk / TILE);
        *(if e.zeros.is_some() { &mut zeros } else { &mut null }) += tiles;
        marked += e.marks.0.iter().map(|w| u64::from(w.load(Ordering::Relaxed).count_ones())).sum::<u64>();
    }
    let kept = kept_line(
        KEPT.each_ref().map(|k| k.load(Ordering::Relaxed)),
        KEPT_MOST.load(Ordering::Relaxed),
        KEPT_BACK.load(Ordering::Relaxed),
    );
    if zeros + null == 0 {
        return kept;
    }
    format!("; reserved buffers' tiles without memory: {zeros} on zeros, {null} on nothing, chunks ever written by the card {marked}{kept}")
}

/// What a buffer of `class` is for, as the log says it.
fn name_of(class: Class) -> &'static str {
    match class {
        Class::Positions => "ray tracing's positions",
        Class::Structures => "ray tracing's structures",
        Class::Geometry => "streamed geometry",
    }
}

/// For the report of a lost card: [`line`], and what lies at `fault` (0: the card named no address) if that is in a
/// reserved buffer, or was in one of the last [`GONE`] that ended. No wait for a lock, which the thread that lost the card
/// may hold.
pub(crate) fn at_loss(fault: u64) -> String {
    let mut text = line();
    let Ok(r) = SPARSE.try_lock() else { return text };
    if let Some(e) = r.buffers.values().find(|e| fault >= e.gpu && fault - e.gpu < e.width) {
        let c = ((fault - e.gpu) / e.chunk) as u32;
        let memory = match (e.chunks.get(&c), &e.zeros) {
            (Some(k), _) if k.mapped => "with memory",
            (_, Some(_)) => "on zeros",
            _ => "without memory",
        };
        text.push_str(&format!("; the address lies in a reserved buffer of {}, byte {:#x}, {memory}", name_of(e.class), fault - e.gpu));
    }
    if let Some(g) = r.had(fault) {
        text.push_str(&had_line(g, fault, crate::frame::current()));
    }
    text
}

/// That `fault` lay in `g`, for the report in frame `now`.
fn had_line(g: &Gone, fault: u64, now: u64) -> String {
    format!(
        "; the address was in a reserved buffer of {} of {} KB, byte {:#x}, which ended {} frames ago and had its memory taken out {} \
         frames ago",
        name_of(g.class),
        g.width >> 10,
        fault - g.gpu,
        now.saturating_sub(g.ended),
        now.saturating_sub(g.left)
    )
}

/// How often ray tracing found no memory in its reserved buffers: a structure
/// not built, or its positions not kept, until the title builds it again.
pub(crate) fn structures_refused() -> u64 {
    [Class::Positions, Class::Structures].iter().map(|&c| REFUSED[c as usize].load(Ordering::Relaxed)).sum()
}

/// The device's tiled resources tier (0 where it is not known).
fn tier(host: &crate::host::Host) -> i32 {
    let known = TIER.load(Ordering::Relaxed);
    if known >= 0 {
        return known;
    }
    let mut tier = host.caps.tiled_resources_tier;
    // `LARP_RT_WHOLE`: the buffers are made whole whatever the device has, for a frame
    // capture: a replay builds the structures again in buffers it maps itself, and one of a
    // capture with reserved buffers stopped the card in a structure build (NVIDIA Nsight
    // Graphics 2026.4 under Proton; whether the mappings are why is not shown).
    if tier >= D3D12_TILED_RESOURCES_TIER_1.0 && std::env::var_os("LARP_RT_WHOLE").is_some() {
        tracing::info!(
            tier,
            "LARP_RT_WHOLE: ray tracing's structure memory and positions' pool are made whole although the host \
             device has tiled resources"
        );
        tier = 0;
        TIER.store(tier, Ordering::Relaxed);
        return tier;
    }
    TIER.store(tier, Ordering::Relaxed);
    if tier < D3D12_TILED_RESOURCES_TIER_1.0 {
        tracing::warn!(
            tier,
            "no tiled resources on the host device: ray tracing's structure memory and positions' pool and the buffers of \
             streamed geometry are made whole"
        );
    } else {
        tracing::info!(
            tier,
            "tiled resources on the host device: ray tracing's structure memory and positions' pool are reserved buffers, \
             mapped where they are used; the buffers of streamed geometry too from tier 2"
        );
    }
    tier
}

/// A buffer of `class` was made whole where a reserved one was asked for (counted).
pub(crate) fn whole(class: Class) {
    WHOLE[class as usize].fetch_add(1, Ordering::Relaxed);
}

impl Sparse {
    /// A reserved buffer of `size` bytes (on `chunk`, whole tiles) starting in `state`, with
    /// unordered access, nothing mapped. `None` below the tiled resources tier its class needs
    /// ([`Class::tier`]) or where it cannot be made (said once): the caller makes the buffer
    /// whole.
    pub(crate) fn new(size: u64, chunk: u64, state: D3D12_RESOURCE_STATES, class: Class) -> Option<Arc<Sparse>> {
        let host = crate::host::host()?;
        if tier(host) < class.tier() || chunk == 0 || !chunk.is_multiple_of(TILE) {
            return None;
        }
        let width = size.max(1).next_multiple_of(chunk);
        if width / chunk > u64::from(u32::MAX) {
            return None;
        }
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: width,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a buffer.
        let r = unsafe { host.device.CreateReservedResource(&desc, state, None, &mut made) };
        let Some(resource) = r.as_ref().ok().and(made) else {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::warn!(error = ?r.err(), size, "a reserved buffer could not be made: made whole instead (said once)");
            });
            return None;
        };
        crate::host::name_kind(&resource, || format!("reserved buffer, {size} bytes"));
        // (Not under the registry's lock: the first asks for a heap.)
        let zeros = (class != Class::Structures).then(|| zero_heap(host)).flatten().cloned();
        let run = (zeros.is_some() && width >= WIDE).then(|| zero_run(host)).flatten().cloned();
        let marks = Arc::new(Marks::new(if zeros.is_some() { width / chunk } else { 0 }));
        // SAFETY: a plain query of a live buffer.
        let gpu = unsafe { resource.GetGPUVirtualAddress() };
        let id = {
            let mut r = registry();
            let id = r.next;
            r.next += 1;
            if zeros.is_some() {
                r.fresh.push(id);
                PENDING.store(true, Ordering::Release);
            }
            r.buffers.insert(
                id,
                Entry {
                    resource: resource.clone(),
                    chunk,
                    width,
                    class,
                    chunks: BTreeMap::new(),
                    dead: false,
                    gpu,
                    marks: marks.clone(),
                    zeros,
                    run,
                },
            );
            id
        };
        BUFFERS[class as usize].fetch_add(1, Ordering::Relaxed);
        RESERVED[class as usize].fetch_add(width, Ordering::Relaxed);
        Some(Arc::new(Sparse { id, resource, width, chunk, class, marks }))
    }

    /// The buffer (its width the size asked for, on its chunk).
    pub(crate) fn resource(&self) -> &ID3D12Resource {
        &self.resource
    }

    /// Programs or a copy of the title's were declared to write the `len` bytes at `at`: from the next [`send`] on, ahead
    /// of the list that does it, their chunks without memory show the tile kept for such writes (module comment).
    pub(crate) fn wrote(&self, at: u64, len: u64) {
        if self.marks.0.is_empty() || at >= self.width {
            return;
        }
        let last = (at.saturating_add(len.max(1)).min(self.width) - 1) / self.chunk;
        let new: Vec<u32> = ((at / self.chunk) as u32..=last as u32).filter(|&c| !self.marks.has(c)).collect();
        if new.is_empty() {
            return;
        }
        let mut r = registry();
        let marked = new.into_iter().filter(|&c| self.marks.set(c)).map(|c| (self.id, c));
        r.marked.extend(marked);
        PENDING.store(true, Ordering::Release);
    }

    /// A span of the `len` bytes at `at` (from its start): every chunk they touch counts a user
    /// more, and one with no memory takes a piece of a heap now. `None` (counted, said once)
    /// where a piece cannot be had: nothing is taken. `None` too for bytes past its end (not
    /// reached: its users' ranges lie in it).
    pub(crate) fn span(self: &Arc<Self>, at: u64, len: u64) -> Option<Span> {
        if at >= self.width {
            return None;
        }
        let end = (at + len.max(1)).min(self.width);
        let (first, last) = ((at / self.chunk) as u32, ((end - 1) / self.chunk) as u32);
        let host = crate::host::host()?;
        let mut r = registry();
        for c in first..=last {
            let entry = r.buffers.get_mut(&self.id)?;
            if let Some(k) = entry.chunks.get_mut(&c) {
                k.users += 1;
                k.idle_at = None;
                continue;
            }
            let kind = if self.class == Class::Geometry { crate::heaps::of_models(&host.device, self.chunk) } else { crate::heaps::Kind::Card };
            let free = crate::heaps::tiles(&host.device, kind, self.class.pool(), self.chunk).map(|tiles| (tiles, false));
            match free.or_else(|| r.take_kept(self.class, self.chunk).map(|tiles| (tiles, true))) {
                Some((tiles, moved)) => {
                    // (Alive: `self` holds it.)
                    if let Some(entry) = r.buffers.get_mut(&self.id) {
                        entry.chunks.insert(c, Chunk { users: 1, tiles, mapped: false, moved, idle_at: None });
                    }
                    r.to_map.insert((self.id, c));
                    HELD[self.class as usize].fetch_add(self.chunk, Ordering::Relaxed);
                }
                None => {
                    if c > first {
                        release(&mut r, self.id, first, c - 1);
                    }
                    REFUSED[self.class as usize].fetch_add(1, Ordering::Relaxed);
                    // (What ray tracing keeps for nobody is not of this kind or size: it goes from the next submission on.)
                    if !r.kept.is_empty() {
                        SHORT.store(true, Ordering::Relaxed);
                        PENDING.store(true, Ordering::Release);
                    }
                    static SAID: std::sync::Once = std::sync::Once::new();
                    SAID.call_once(|| {
                        tracing::warn!(
                            bytes = self.chunk,
                            of = ["ray tracing's positions", "ray tracing's structures", "streamed geometry"][self.class as usize],
                            "no heap memory for a chunk of a reserved buffer: what would use it is refused (said once, \
                             counted)"
                        );
                    });
                    return None;
                }
            }
        }
        if !r.to_map.is_empty() {
            PENDING.store(true, Ordering::Release);
        }
        Some(Span { sparse: self.clone(), first, last })
    }
}

impl Drop for Sparse {
    /// Its chunks that are not mapped give their pieces back now; those mapped are mapped to
    /// NULL at the next [`send`], and the buffer goes then. (No span of it is left: each holds
    /// it.)
    fn drop(&mut self) {
        let ended = {
            let mut r = registry();
            let Some(entry) = r.buffers.get_mut(&self.id) else { return };
            let before = entry.chunks.len() as u64;
            entry.chunks.retain(|_, k| k.mapped);
            let freed = before - entry.chunks.len() as u64;
            HELD[self.class as usize].fetch_sub(freed * self.chunk, Ordering::Relaxed);
            if entry.chunks.is_empty() {
                RESERVED[self.class as usize].fetch_sub(self.width, Ordering::Relaxed);
                BUFFERS[self.class as usize].fetch_sub(1, Ordering::Relaxed);
                let ended = r.buffers.remove(&self.id);
                if let Some(e) = &ended {
                    r.gone(e, crate::frame::current());
                }
                ended.map(|e| e.resource)
            } else {
                entry.dead = true;
                r.dead.push((self.id, End::now()));
                PENDING.store(true, Ordering::Release);
                None
            }
        };
        // (a submission running now may have used it)
        if let Some(resource) = ended {
            crate::host::retire(resource);
        }
    }
}

impl Span {
    /// Its chunks: the buffer's id, the first and the last.
    pub(crate) fn chunks(&self) -> (u64, u32, u32) {
        (self.sparse.id, self.first, self.last)
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        release(&mut registry(), self.sparse.id, self.first, self.last);
    }
}

/// Chunks `first` to `last` of buffer `id` count a user less (under [`SPARSE`]'s lock). One
/// left with none gives its piece back if it is not mapped (nothing on a queue maps it), else
/// stands idle from now.
fn release(r: &mut Registry, id: u64, first: u32, last: u32) {
    let Registry { buffers, to_map, idle, late, .. } = r;
    let Some(entry) = buffers.get_mut(&id) else { return };
    let now = crate::host::now_us();
    for c in first..=last {
        let Some(k) = entry.chunks.get_mut(&c) else { continue };
        k.users = k.users.saturating_sub(1);
        if k.users > 0 {
            continue;
        }
        if k.mapped {
            k.idle_at = Some(now);
            idle.push_back((now, id, c));
            PENDING.store(true, Ordering::Release);
        } else {
            if let Some(k) = entry.chunks.remove(&c).filter(|k| k.moved) {
                late.push(k.tiles);
                PENDING.store(true, Ordering::Release);
            }
            to_map.remove(&(id, c));
            HELD[entry.class as usize].fetch_sub(entry.chunk, Ordering::Relaxed);
        }
    }
}

/// A mapping to send: tiles of `resource` from `tile`, `tiles` of them.
struct Op {
    resource: ID3D12Resource,
    tile: u32,
    tiles: u32,
    to: To,
}

/// What an [`Op`]'s tiles are mapped to.
enum To {
    /// The heap's tiles from that one on.
    Memory(ID3D12Heap, u32),
    /// That one tile of the heap, all of them ([`zero_heap`]).
    Zeros(ID3D12Heap, u32),
    Null,
}

impl To {
    fn heap(&self) -> Option<&ID3D12Heap> {
        match self {
            To::Memory(heap, _) | To::Zeros(heap, _) => Some(heap),
            To::Null => None,
        }
    }

    /// The flag of its tiles' range and the first tile in the heap.
    fn range(&self) -> (D3D12_TILE_RANGE_FLAGS, u32) {
        match *self {
            To::Memory(_, at) => (D3D12_TILE_RANGE_FLAG_NONE, at),
            To::Zeros(_, at) => (D3D12_TILE_RANGE_FLAG_REUSE_SINGLE_TILE, at),
            To::Null => (D3D12_TILE_RANGE_FLAG_NULL, 0),
        }
    }
}

/// What one [`send`] does: the tiles of buffers just made, the chunks mapped and the ones without memory from here on,
/// whether any of the first two and whether any at all is of the pieces' buffers, which the copy queue writes, and what
/// goes once the submission has finished.
#[derive(Default)]
struct Plan {
    fresh: Vec<Op>,
    maps: Vec<Op>,
    unmaps: Vec<Op>,
    geometry: bool,
    geometry_any: bool,
    back: Vec<crate::heaps::Tiles>,
    ended: Vec<ID3D12Resource>,
}

/// Takes from `r` what is due at `now` (a chunk without a user goes after `stands` microseconds, or is kept: `rays`).
fn plan(r: &mut Registry, now: u64, stands: u64, rays: Rays) -> Plan {
    let mut plan = Plan::default();
    let Plan { fresh, maps, unmaps, geometry, geometry_any, back, ended } = &mut plan;
    let mut left: Vec<(Entry, u64)> = Vec::new();
    // The kept chunks that go now, for a card that is short.
    let given = if rays.short { r.give_back(now, stands) } else { Vec::new() };
    let Registry { buffers, to_map, idle, dead, kept, moved, late, fresh: made, marked, .. } = r;
    // Ahead of the mappings of what they gave their memory to. (Their buffers may have ended since.)
    ended.extend(moved.iter().map(|o| o.resource.clone()));
    unmaps.append(moved);
    back.append(late);
    for id in std::mem::take(made) {
        let Some(e) = buffers.get(&id) else { continue };
        fresh.extend(e.without_all());
        *geometry |= e.class == Class::Geometry;
    }
    for (id, c) in std::mem::take(to_map) {
        let Some(e) = buffers.get_mut(&id) else { continue };
        let Some(k) = e.chunks.get_mut(&c) else { continue };
        if k.mapped {
            continue;
        }
        k.mapped = true;
        *geometry |= e.class == Class::Geometry;
        *geometry_any |= e.class == Class::Geometry;
        let tiles = (e.chunk / TILE) as u32;
        maps.push(Op {
            resource: e.resource.clone(),
            tile: c * tiles,
            tiles,
            to: To::Memory(k.tiles.heap().clone(), (k.tiles.at() / TILE) as u32),
        });
        MAPPED[e.class as usize].fetch_add(1, Ordering::Relaxed);
        MAPS[e.class as usize].fetch_add(1, Ordering::Relaxed);
    }
    // (One given memory since shows the tile once that goes.)
    for (id, c) in std::mem::take(marked) {
        if let Some(e) = buffers.get(&id).filter(|e| !e.chunks.get(&c).is_some_and(|k| k.mapped)) {
            *geometry_any |= e.class == Class::Geometry;
            unmaps.push(e.without(c));
        }
    }
    let mut due = given;
    for &(id, _) in &due {
        KEPT_BACK.fetch_add(buffers.get(&id).map_or(0, |e| e.chunk), Ordering::Relaxed);
    }
    while let Some(&(at, id, c)) = idle.front() {
        if at + stands > now {
            break;
        }
        idle.pop_front();
        let Some(e) = buffers.get(&id).filter(|e| !e.dead) else { continue };
        if !e.chunks.get(&c).is_some_and(|k| k.mapped && k.users == 0 && k.idle_at == Some(at)) {
            continue;
        }
        if rays.keeps(e.class) {
            kept.insert((id, c));
            continue;
        }
        due.push((id, c));
    }
    for (id, c) in due {
        let Some(e) = buffers.get_mut(&id) else { continue };
        let Some(k) = e.chunks.remove(&c) else { continue };
        *geometry_any |= e.class == Class::Geometry;
        unmaps.push(e.without(c));
        back.push(k.tiles);
        let class = e.class as usize;
        MAPPED[class].fetch_sub(1, Ordering::Relaxed);
        UNMAPS[class].fetch_add(1, Ordering::Relaxed);
        HELD[class].fetch_sub(e.chunk, Ordering::Relaxed);
    }
    for (id, end) in std::mem::take(dead) {
        if buffers.get(&id).is_some_and(|e| !rays.may_end(e.class, &end, now)) {
            dead.push((id, end));
            continue;
        }
        let Some(mut e) = buffers.remove(&id) else { continue };
        kept.retain(|k| k.0 != id);
        *geometry_any |= e.class == Class::Geometry;
        let class = e.class as usize;
        for (c, k) in std::mem::take(&mut e.chunks) {
            unmaps.push(e.without(c));
            back.push(k.tiles);
            MAPPED[class].fetch_sub(1, Ordering::Relaxed);
            UNMAPS[class].fetch_add(1, Ordering::Relaxed);
            HELD[class].fetch_sub(e.chunk, Ordering::Relaxed);
        }
        RESERVED[class].fetch_sub(e.width, Ordering::Relaxed);
        BUFFERS[class].fetch_sub(1, Ordering::Relaxed);
        ended.push(e.resource.clone());
        left.push((e, end.frame));
    }
    let more = rays.short && !kept.is_empty();
    PENDING.store(more || !to_map.is_empty() || !idle.is_empty() || !dead.is_empty(), Ordering::Release);
    for (e, frame) in &left {
        r.gone(e, *frame);
    }
    plan
}

/// The buffers' queue operations, ahead of the lists of the submission being prepared
/// (`Host::submit`, under the submission lock): every taken chunk mapped; every chunk idle for
/// [`IDLE_US`], and every mapped chunk of a buffer that ended, mapped to NULL or to zeros, its piece going
/// back once this submission has finished (and an ended buffer with it). Ray tracing's wait longer with [`rays`].
pub(crate) fn send(host: &crate::host::Host) {
    if !PENDING.load(Ordering::Acquire) {
        return;
    }
    let Plan { mut fresh, mut maps, mut unmaps, geometry, geometry_any, back, ended } =
        plan(
            &mut registry(),
            crate::host::now_us(),
            idle_us(),
            Rays { stay: rays(host), short: SHORT.load(Ordering::Relaxed), finished: crate::host::submissions().1 },
        );
    // The copy queue writes other chunks of the pieces' buffers while the graphics queue maps
    // or unmaps theirs. D3D12's debug layer calls a mapping of a resource while another queue
    // has writes to it in the air a race (message 1047; issue 698 saw 41 of them before a
    // page fault on an RX 9070 XT): the graphics queue goes behind the copies sent so far
    // first. The copy queue only waits for mappings signalled before this, so neither waits
    // for the other. `LARP_TILES_AFTER_COPIES=0` leaves it out.
    if geometry_any && (!unmaps.is_empty() || !maps.is_empty()) && tiles_after_copies() {
        host.tiles_behind_copies();
    }
    // (Ahead of the chunks' own mappings; nothing sent before names the buffer.)
    if !fresh.is_empty() {
        crate::lastchanges::note(crate::lastchanges::Kind::TilesNew, fresh.len() as u64);
        host.tiles_send(false, |queue| timed("new buffers", queue, &mut fresh));
    }
    if !unmaps.is_empty() {
        crate::lastchanges::note(crate::lastchanges::Kind::TilesTaken, unmaps.len() as u64);
        host.tiles_send(true, |queue| timed("taken out", queue, &mut unmaps));
    }
    if !maps.is_empty() {
        crate::lastchanges::note(crate::lastchanges::Kind::TilesMapped, maps.len() as u64);
        host.tiles_send(false, |queue| timed("mapped", queue, &mut maps));
    }
    if geometry {
        host.geometry_tiles_sent();
    }
    // The buffers before their pieces: no buffer left maps a piece given back.
    if !back.is_empty() || !ended.is_empty() {
        crate::host::retire((ended, back));
    }
}

/// Whether the pieces' mappings go behind the copy queue's writes ([`send`]): on unless
/// `LARP_TILES_AFTER_COPIES=0`.
fn tiles_after_copies() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_TILES_AFTER_COPIES").map_or(true, |v| v.trim() != "0"))
}

/// [`update`], and a line where the host kept the submitting thread in it for long.
fn timed(what: &str, queue: &ID3D12CommandQueue, ops: &mut [Op]) {
    let from = std::time::Instant::now();
    update(queue, ops);
    let ms = from.elapsed().as_millis();
    if ms >= 100 {
        let tiles: u64 = ops.iter().map(|o| u64::from(o.tiles)).sum();
        tracing::warn!(ms, what, ranges = ops.len(), mb = tiles * TILE >> 20, "reserved buffers: the host took long over a change of mappings");
    }
}

/// `ops` on `queue`: one `UpdateTileMappings` a buffer and heap (to NULL: a buffer).
fn update(queue: &ID3D12CommandQueue, ops: &mut [Op]) {
    let key = |o: &Op| (o.resource.as_raw() as usize, o.to.heap().map_or(0, |h| h.as_raw() as usize));
    ops.sort_by_key(key);
    for group in ops.chunk_by(|a, b| key(a) == key(b)) {
        let coords: Vec<D3D12_TILED_RESOURCE_COORDINATE> =
            group.iter().map(|o| D3D12_TILED_RESOURCE_COORDINATE { X: o.tile, Y: 0, Z: 0, Subresource: 0 }).collect();
        let sizes: Vec<D3D12_TILE_REGION_SIZE> =
            group.iter().map(|o| D3D12_TILE_REGION_SIZE { NumTiles: o.tiles, UseBox: false.into(), ..Default::default() }).collect();
        let (flags, offsets): (Vec<D3D12_TILE_RANGE_FLAGS>, Vec<u32>) = group.iter().map(|o| o.to.range()).unzip();
        let counts: Vec<u32> = group.iter().map(|o| o.tiles).collect();
        let n = group.len() as u32;
        // SAFETY: our queue, a live reserved buffer and heap; arrays of `n` each; the regions lie
        // in the buffer and the heap ranges in the heap (pieces of it).
        unsafe {
            queue.UpdateTileMappings(
                &group[0].resource,
                n,
                Some(coords.as_ptr()),
                Some(sizes.as_ptr()),
                group[0].to.heap(),
                n,
                Some(flags.as_ptr()),
                Some(offsets.as_ptr()),
                Some(counts.as_ptr()),
                D3D12_TILE_MAPPING_FLAG_NONE,
            );
        }
    }
}

/// A class's counts for the ray-tracing report.
#[cfg(feature = "diagnostics")]
pub(crate) struct Counts {
    /// The device's tiled resources tier (0: none, or not asked yet).
    pub(crate) tier: i32,
    /// Reserved buffers alive, their bytes, bytes with memory (chunks taken or mapped), chunks
    /// mapped.
    pub(crate) buffers: u64,
    pub(crate) reserved: u64,
    pub(crate) held: u64,
    pub(crate) mapped: u64,
    /// Since the start: buffers made whole in place of reserved ones, spans refused for want
    /// of heap memory.
    pub(crate) whole: u64,
    pub(crate) refused: u64,
    /// Since the last report: chunks mapped, unmapped.
    pub(crate) maps: u64,
    pub(crate) unmaps: u64,
}

/// [`Counts`] of `class` (the report takes those since the last).
#[cfg(feature = "diagnostics")]
pub(crate) fn counts(class: Class) -> Counts {
    let i = class as usize;
    let get = |a: &[AtomicU64; CLASSES]| a[i].load(Ordering::Relaxed);
    Counts {
        tier: TIER.load(Ordering::Relaxed).max(0),
        buffers: get(&BUFFERS),
        reserved: get(&RESERVED),
        held: get(&HELD),
        mapped: get(&MAPPED),
        whole: get(&WHOLE),
        refused: get(&REFUSED),
        maps: MAPS[i].swap(0, Ordering::Relaxed),
        unmaps: UNMAPS[i].swap(0, Ordering::Relaxed),
    }
}

mod watch;

#[cfg(test)]
mod tests;
