//! Buffers of streamed memory on the card: pieces of the layer's own
//! buffers, named by addresses of the layer's.
//!
//! **What the title does.** A buffer object (`rage_gpu_buffer`) holds its
//! CPU memory at +0x18 and the address the GPU reads at +0x38 (for bind & 4
//! a constant-view record made from it). The title's `gbuf_create_resource`
//! is the one writer of both for the buffers it creates and those placed in
//! a streamed resource; on the console the two are the same bytes. The
//! streaming allocator's arena (`crate::pager`) holds the system copy of
//! every streamed buffer: the bytes the loader read, final from the place
//! to the release (`crate::streamed`), and a vertex copy's bytes, written
//! at each of its fills.
//!
//! **What is done with it.** The front end replaces `gbuf_create_resource`
//! (`apps/larp` `pieces.rs`): a buffer whose memory lies in the arena
//! gets a piece here ([`make`]), its +0x18 stays the system copy and its
//! +0x38 is the piece's address, and the title's readers of +0x38 as a GPU
//! address (the root view setters, the ray-tracing geometry, its views and
//! resource objects, made from it by the title's own callers) name the
//! piece. Its readers of +0x18 as one are rewritten to read +0x38.
//!
//! - **The address.** A range the front end reserves beside the arena at
//!   start-up, by the same call, and never backs with memory ([`open`]): a
//!   piece's address is a number under the title's 40 bits, held wherever
//!   the title and the layer hold a title address (views, records, the
//!   raw-view directory), told apart by a range test ([`holds`]), and a CPU
//!   access through one faults at once. Each [`LARGE`] bytes of the range
//!   is a slot: a large buffer's, or one of an own buffer's.
//! - **The buffers.** Large buffers: buffers on the card of [`LARGE`]
//!   bytes (one raw-view section, `crate::memory`), which shaders may write
//!   (the compute graph's constants are written by programs), made as they
//!   are needed; pieces take their first [`LARGE`] - [`TAIL`] bytes, so a
//!   read rounded up past a piece at the end (a constant view's size to
//!   256, the packed indices' estimate) stays inside the buffer. A piece
//!   over half of one gets a committed buffer of its own, of its size and
//!   the tail.
//! - **A large buffer's memory** is where its pieces lie. The buffer is a
//!   reserved one (`crate::sparse`, class `Geometry`), its memory mapped in
//!   chunks of 1 to 4 MiB ([`chunk`]): a piece holds the chunks it lies on from its
//!   making until its space is free again, and a chunk no piece holds is
//!   unmapped after the reserved buffers' idle time. So the card holds the
//!   pieces' bytes on those, not [`LARGE`] bytes a buffer: a drive as a
//!   Series S had 611 MB of pieces in four large buffers, 1,024 MB. Pieces
//!   are placed first fit, which keeps them low and the chunks few. Where
//!   the host cannot do it (`crate::sparse` has from which tier and why)
//!   the buffer is committed whole.
//! - **A piece** is a range of one: on 256 bytes (a constant view's
//!   alignment), its length the buffer's count times stride rounded up to
//!   256. Free space per large buffer: a first-fit list in 256-byte units.
//! - **Bytes up.** At the making the system copy's bytes are read into
//!   upload memory on the making thread (a placed buffer's are final then);
//!   a vertex copy's go up again at each fill ([`filled`]). The copies go
//!   to the copy queue ahead of the next host submission, which runs behind
//!   them (`Host::pieces_send`, [`take`]). Upload bytes waiting are bounded
//!   ([`MOST`]): a making past the bound waits for a submission to take
//!   them, at most a second. The table's lock protects the table: upload
//!   memory is made with no lock held and installed under the lock
//!   afterwards ([`upload`]). A making whose upload memory the host refuses
//!   makes no piece: the buffer is served from title memory ([`handed_out`]),
//!   as the card would read what the space held before as vertices or counts.
//!   A fill's bytes, of a piece the title has already, are owed then: sent
//!   ahead of a later submission, by the rule for asking again
//!   (`crate::shortmem`), as they are in the system copy then ([`pay_owed`]).
//! - **A piece lives as long as its buffer object.** It is made where the
//!   title makes the object's resource (`gbuf_create_resource`) and
//!   released where the title ends it: `gbuf_release`, which every buffer
//!   class's destructor reaches while the object has memory or a resource,
//!   and which the title also calls on an object it will make again
//!   ([`ended`], told by the front end's detour). Some placed objects the
//!   title never ends: their headers are file data in a chunk, gone when
//!   the chunk is used again.
//!   Those are released
//!   with the system copy: every piece whose system range meets memory the
//!   streaming allocator takes back, a block or a small page's slots
//!   (`crate::pager`, [`released`]), whatever the memory was handed out
//!   for. A released piece's space, and an own buffer's slots, are free
//!   again once the host submissions started before the release have
//!   finished. The title releases memory and waits for no GPU work, and
//!   nothing of its ties a release to the lists that name the buffer:
//!   a list it recorded before a release and sends after the rest reads
//!   what the space holds by then, as the console's card reads memory the
//!   title has freed; or an address with no memory behind it, if its chunk
//!   is unmapped by then. With `LARP_GEOMETRY_HOLD=1` ([`unsent`]) the space
//!   waits for such lists first: until every list that had begun to name
//!   memory at the release was sent, and then for the submissions started by
//!   that time.
//! - **Several buffer objects over the same bytes.** The title makes more
//!   than one buffer object over one range, or over a part of another's (a
//!   geometry's vertex buffer and its meshlet descriptors' buffers; the
//!   instance lists of map data, each a part of the data another object
//!   holds). Each object has a piece of its own, with the bytes as they
//!   are at its making: nothing is concluded from two objects' addresses
//!   meeting, as nothing tells whether the earlier one is still the
//!   title's. The title's CPU code writes no placed buffer's bytes after
//!   the load, so the copies are equal; a program's write through one
//!   object is not seen through another (the compute graph's constants,
//!   the one place the title does that, name their source's piece:
//!   [`alias_source`]). The makings over bytes a live piece has are
//!   counted, with those bytes.
//! - **Found** by address (a bind; the layer's reads, [`system`]), by
//!   system range (the release, the fills) and by buffer object (the
//!   compute graph's constants, [`alias_source`]).
//!
//! **A bind.** Each large or own buffer has one host copy object
//! (`Shadow::pieces`), owned (the card's memory is the only holder) and
//! never refreshed; `crate::shadow` `found` answers an address in the range
//! with it ([`answer`]) before anything else, so every path that reaches
//! the card through a title address serves pieces with no change. Shader
//! writes declared into one mark the piece ([`gpu_written`]): it is the
//! GPU's from then on, and nothing is copied back.
//!
//! **Where the layer itself reads or writes memory at an address it was
//! given**, a piece's address is not memory. A read goes to the piece's
//! system copy ([`readable`]), counted when a program was declared to
//! write the piece; a write is refused and counted ([`refused`]); none is
//! expected. A copy to or from a piece is made on the card (`crate::list`
//! `copy_owned`).
//!
//! Diagnostics builds count it in the frame lines ([`report`]), with the
//! title's premises the design rests on.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, RwLock};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use crate::shadow::Shadow;

pub(crate) mod fullest;
pub(crate) mod unsent;

/// A large buffer's bytes, and a slot of the address range.
pub(crate) const LARGE: u64 = 256 << 20;
/// The bytes at the end of every buffer no piece takes.
const TAIL: u64 = 1 << 20;
/// A piece's alignment and unit.
const UNIT: u64 = 256;
/// The units of a large buffer pieces may take.
const UNITS: u32 = ((LARGE - TAIL) / UNIT) as u32;
/// A piece over this many bytes gets a buffer of its own.
const OWN: u64 = LARGE / 2;
/// The bytes of a large buffer that get their memory together ([`chunk`]): large enough
/// that the pieces made and released each frame map and unmap few of them
/// (a mapping is an operation on the graphics queue, which the copy queue
/// then waits for: `Host::copies_behind_tiles`), small against what a
/// buffer holds.
const CHUNK: u64 = 4 << 20;

/// [`CHUNK`] on this host: `LARP_GEOMETRY_CHUNK_MB` (0.25, 1, 2 or 4), else by the card's size
/// ([`chunk_for`]). Said once.
fn chunk() -> u64 {
    static BYTES: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *BYTES.get_or_init(|| {
        let set = std::env::var("LARP_GEOMETRY_CHUNK_MB").ok();
        let bytes = chunk_for(set.as_deref(), crate::cardmem::card_size());
        tracing::info!(
            kb = bytes >> 10,
            "pieces: streamed geometry's buffers get their memory in chunks of this size (LARP_GEOMETRY_CHUNK_MB)"
        );
        bytes
    })
}

/// [`chunk`] for the variable's value `set` and the card's `size`. A chunk keeps its memory while
/// any piece lies on it: in long runs of an RX 5700 XT the pieces lay on 25 to 60 MB less in
/// chunks of 1 MiB than in chunks of 4, up to 90 (of some 750). Chunks of 4 were mapped at most
/// about once a frame there and on average once in 30 frames, so four times as many are still
/// few, and those of one submission go to the queue together.
fn chunk_for(set: Option<&str>, size: crate::cardmem::CardSize) -> u64 {
    use crate::cardmem::CardSize;
    match set.map(str::trim) {
        Some("0.25") => 256 << 10,
        Some("1") => 1 << 20,
        Some("2") => 2 << 20,
        Some("4") => CHUNK,
        _ => match size {
            CardSize::Gb4 | CardSize::Gb6 => 1 << 20,
            CardSize::Gb8 => 2 << 20,
            CardSize::Larger => CHUNK,
        },
    }
}
/// Upload memory is cut from buffers of this size; a request over
/// [`OWN_UPLOAD`] gets a buffer of its own.
const UPLOAD: u64 = 32 << 20;
const OWN_UPLOAD: u64 = 8 << 20;
/// The most upload bytes that wait for a submission before a making waits.
const MOST: u64 = 256 << 20;
/// The arena's bytes one entry of the index by system copy stands for.
const REACH: usize = 1 << 16;

/// The reserved range: start and length (0 before [`open`]).
static RANGE: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// The address range `[base, base + len)` was reserved for pieces (by the
/// front end, beside the arena, before the title runs).
pub fn open(base: usize, len: usize) {
    let slots = len as u64 / LARGE;
    RANGE[0].store(base as u64, Relaxed);
    RANGE[1].store(slots * LARGE, Relaxed);
    *SHADOWS.write().unwrap_or_else(|e| e.into_inner()) = vec![None; slots as usize];
    tracing::debug!(
        base = format_args!("{base:#x}"),
        len = format_args!("{:#x}", slots * LARGE),
        slots,
        "pieces: buffers of streamed memory are named by addresses in this range"
    );
}

/// The address range could not be reserved: no buffer gets a piece (said).
pub fn not_reserved(len: usize) {
    tracing::warn!(
        len = format_args!("{len:#x}"),
        "pieces: their address range could not be reserved; streamed buffers are served from title memory"
    );
}

/// Whether `[at, at + len)` starts in the range of pieces' addresses.
#[inline]
pub fn holds(at: u64, len: u64) -> bool {
    let _ = len;
    let (base, size) = (RANGE[0].load(Relaxed), RANGE[1].load(Relaxed));
    at.wrapping_sub(base) < size
}

/// The classes of buffer objects a piece is counted by: the vtables of a
/// buffer placed in a streamed resource (`gbuf_place_from_resource`) and of
/// a vertex buffer (`gbuf_vertex_buffer_create`; in the arena, a vertex
/// copy's). Set by the front end before the title runs.
static CLASSES: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];

pub fn classes(placed: usize, vertex: usize) {
    CLASSES[0].store(placed, Relaxed);
    CLASSES[1].store(vertex, Relaxed);
}

/// A piece's kind, by its buffer object's class; for the report only.
/// The class of placed buffers is also that of the title's plain buffer
/// objects whose bind has no vertex, index or constant bit.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Placed = 0,
    VertexCopy = 1,
    Other = 2,
}

#[cfg(feature = "diagnostics")]
const KINDS: [&str; 3] = ["placed", "vertex copy", "other"];

fn kind_of(vtable: usize) -> Kind {
    if vtable != 0 && vtable == CLASSES[0].load(Relaxed) {
        Kind::Placed
    } else if vtable != 0 && vtable == CLASSES[1].load(Relaxed) {
        Kind::VertexCopy
    } else {
        Kind::Other
    }
}

struct Piece {
    /// Which making this is (a copy queued for an older one is dropped).
    id: u64,
    /// The slot of its buffer, its offset there and its bytes (on 256).
    slot: u32,
    offset: u64,
    len: u64,
    /// The system copy: the buffer object's memory, and the bytes it uses
    /// (count x stride).
    system: usize,
    used: usize,
    object: usize,
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    bind: u16,
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    kind: Kind,
    /// A program was declared to write it.
    written: bool,
    /// The title wrote its bytes again ([`filled`]).
    refilled: bool,
    /// The chunks of its buffer it lies on, where the buffer is a reserved
    /// one: they keep their memory while this is held.
    span: Option<crate::sparse::Span>,
    /// A bind was answered from it (diagnostics).
    #[cfg(feature = "diagnostics")]
    bound: bool,
}

impl Piece {
    fn meets(&self, a: usize, b: usize) -> bool {
        self.system < b && a < self.system + self.used.max(1)
    }
}

/// A buffer of pieces: a large one (its free units) or one of its own.
struct Buffer {
    resource: ID3D12Resource,
    /// The slots it takes.
    slots: u32,
    /// A large buffer's free units: first unit → units, apart.
    free: Option<Free>,
    /// A large buffer that is a reserved one: its memory follows its
    /// pieces' spans.
    sparse: Option<Arc<crate::sparse::Sparse>>,
}

/// What waits for the submissions started at a release to finish.
enum Rest {
    /// Units of a large buffer, with the chunks the piece held: a list
    /// started before the release may still read them.
    Units(u32, u32, u32, Option<crate::sparse::Span>),
    /// An own buffer's slots.
    Own(u32),
}

struct Upload {
    buffer: ID3D12Resource,
    data: *mut u8,
    used: u64,
}

/// Objects removed from `State` during [`State::settle`] to be dropped
/// after releasing `STATE` (and offloaded to `larp-reaper` on the submit path).
#[allow(dead_code)]
enum SettledDrop {
    Span(crate::sparse::Span),
    Buffer(Buffer),
}
// SAFETY: `ID3D12Resource`, `Sparse`, and `Span` are free-threaded / Send.
unsafe impl Send for SettledDrop {}

#[derive(Default)]
struct State {
    /// By first slot.
    buffers: BTreeMap<u32, Buffer>,
    /// Slots taken, by any buffer.
    taken: Vec<bool>,
    /// By address.
    pieces: BTreeMap<u64, Piece>,
    /// By each [`REACH`] bytes of the arena its system copy meets (pieces'
    /// system ranges may meet each other's).
    by_system: crate::host::FastMap<usize, Vec<u64>>,
    /// A buffer object's piece.
    by_object: crate::host::FastMap<usize, u64>,
    resting: VecDeque<(u64, Rest)>,
    /// What waits for lists not sent yet first ([`unsent`]), by the number of the last list that
    /// had begun at the release (so in order); then it rests.
    held: VecDeque<(u64, Rest)>,
    upload: Option<Upload>,
    next_id: u64,
    large_made: u64,
    own_made: u64,
}
// SAFETY: D3D12 objects are free-threaded; the upload mapping is written
// only by the thread that cut its range.
unsafe impl Send for State {}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// The number of the piece made last ([`latest`]).
static LATEST: AtomicU64 = AtomicU64::new(0);
/// Copies waiting for the next submission, under a lock of their own that is
/// held for no more than a push or a take. Taken inside [`STATE`]'s lock or
/// alone, and nothing is locked under it: a submission takes them while a
/// making holds the table's lock, which it does for up to 20 ms where its
/// thread, one of the title's lowest, is given no processor.
static QUEUED: Mutex<Vec<crate::host::CopyUp>> = Mutex::new(Vec::new());
/// The bytes of [`QUEUED`] and of those still being read into upload memory. More of them
/// only under the table's lock ([`wait_for_room`]), fewer at any time.
static WAITING: AtomicU64 = AtomicU64::new(0);

/// `LARP_PIECES_TAKEN_APART` (on; `0`: a submission waits for the table's lock to take the copies).
fn taken_apart() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::perf_flags::speed_on("LARP_PIECES_TAKEN_APART"))
}

/// `copy` goes with the next submission.
fn queue(copy: crate::host::CopyUp) {
    let mut queued = QUEUED.lock().unwrap_or_else(|e| e.into_inner());
    queued.push(copy);
    HAS_COPIES.store(true, Ordering::Release);
}

/// `len` bytes fewer wait.
fn fewer(len: u64) {
    let _ = WAITING.fetch_update(Relaxed, Relaxed, |n| Some(n.saturating_sub(len)));
}

/// Lock-free mirrors of [`QUEUED`] non-empty and the earliest
/// `State::resting` submission number so [`take`] skips `STATE` when idle.
static HAS_COPIES: AtomicBool = AtomicBool::new(false);
static NEXT_REST: AtomicU64 = AtomicU64::new(u64::MAX);
/// Bytes whose upload memory was refused ([`go_up`]), and whether there are
/// any. Not under the table's lock.
static OWED: Mutex<Vec<Owed>> = Mutex::new(Vec::new());
static HAS_OWED: AtomicBool = AtomicBool::new(false);

/// How many pieces' bytes have not gone up, for want of upload memory.
pub(crate) fn owed() -> u64 {
    if !HAS_OWED.load(Ordering::Acquire) {
        return 0;
    }
    OWED.lock().unwrap_or_else(|e| e.into_inner()).len() as u64
}
/// How long a making that waits for room waits before it looks again.
const DRAINED_LOOK: std::time::Duration = std::time::Duration::from_millis(4);
/// Signalled when a submission took what waited.
static DRAINED: Condvar = Condvar::new();

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The host copy object of each slot (an own buffer's in each of its
/// slots), read at every bind without the state's lock.
static SHADOWS: RwLock<Vec<Option<Arc<Shadow>>>> = RwLock::new(Vec::new());

fn slot_of(address: u64) -> u32 {
    ((address - RANGE[0].load(Relaxed)) / LARGE) as u32
}

fn slot_address(slot: u32) -> u64 {
    RANGE[0].load(Relaxed) + u64::from(slot) * LARGE
}

impl State {
    /// The piece holding `address`.
    fn at(&self, address: u64) -> Option<(&u64, &Piece)> {
        self.pieces.range(..=address).next_back().filter(|(a, p)| address < **a + p.len.max(UNIT))
    }

    /// Live pieces whose system range meets `[a, b)`, by address.
    fn meeting(&self, a: usize, b: usize) -> Vec<u64> {
        let mut found = Vec::new();
        for part in a / REACH..=(b.max(a + 1) - 1) / REACH {
            let Some(there) = self.by_system.get(&part) else { continue };
            found.extend(there.iter().copied().filter(|address| self.pieces.get(address).is_some_and(|p| p.meets(a, b))));
        }
        found.sort_unstable();
        found.dedup();
        found
    }

    /// The title wrote `len` bytes at `system` again: of each piece they meet its address and
    /// number, and where the bytes to go up lie, how many they are and their offset in the piece.
    fn written_again(&mut self, system: usize, len: usize) -> Vec<(u64, u64, usize, usize, u64)> {
        let (a, b) = (system, system + len);
        let meeting = self.meeting(a, b);
        meeting
            .into_iter()
            .filter_map(|address| {
                let p = self.pieces.get_mut(&address)?;
                // (For good: what is owed goes up when it can.)
                p.refilled = true;
                fullest::unknown(address);
                #[cfg(feature = "diagnostics")]
                if p.bound {
                    add(FILLED_BOUND, 1);
                    p.bound = false;
                }
                let from = a.max(p.system);
                let to = b.min(p.system + p.used);
                (to > from).then(|| (address, p.id, from, to - from, (from - p.system) as u64))
            })
            .collect()
    }

    /// All `len` bytes of the piece `id` at `address` are about to go up, a mesh's whose fullest
    /// group has `count` triangles. Not where the title or a program wrote them since the making:
    /// others may be on their way.
    fn fullest_of(&self, address: u64, id: u64, len: usize, count: Option<u8>) {
        if let Some(count) = count
            && self.pieces.get(&address).is_some_and(|p| p.id == id && p.used == len && !p.written && !p.refilled)
        {
            fullest::known(address, count);
        }
    }

    /// What waited for submissions that have now finished is free again.
    /// Returns detached buffers/spans so the caller drops them outside `STATE`.
    fn settle(&mut self) -> Vec<SettledDrop> {
        if !self.held.is_empty() {
            // (The lists first: those that are gone from there were sent, so started, before.)
            let oldest = unsent::oldest();
            self.sent_before(oldest, crate::host::submissions().0);
        }
        let finished = crate::host::submissions().1;
        let mut dropped = Vec::new();
        while self.resting.front().is_some_and(|r| r.0 <= finished) {
            let Some((_, rest)) = self.resting.pop_front() else { break };
            add(SETTLED, 1);
            match rest {
                Rest::Units(slot, first, n, span) => {
                    if let Some(free) = self.buffers.get_mut(&slot).and_then(|b| b.free.as_mut()) {
                        free.give(first, n);
                    }
                    if let Some(span) = span {
                        dropped.push(SettledDrop::Span(span));
                    }
                }
                Rest::Own(slot) => {
                    if let Some(b) = self.buffers.remove(&slot) {
                        let mut shadows = SHADOWS.write().unwrap_or_else(|e| e.into_inner());
                        for s in slot..slot + b.slots {
                            self.taken[s as usize] = false;
                            if let Some(e) = shadows.get_mut(s as usize) {
                                *e = None;
                            }
                        }
                        // Views staged there answer no more.
                        let start = slot_address(slot);
                        crate::descriptor::stage::changed(start, start + u64::from(b.slots) * LARGE);
                        // Lists not yet run that still hold the host copy
                        // keep the buffer; drop outside `STATE`.
                        dropped.push(SettledDrop::Buffer(b));
                    }
                }
            }
        }
        NEXT_REST.store(self.resting.front().map_or(u64::MAX, |r| r.0), Ordering::Release);
        dropped
    }

    /// What waited for lists all numbered below `oldest`, the first not sent yet, rests from here
    /// on, for the submissions `started` by now.
    fn sent_before(&mut self, oldest: u64, started: u64) {
        while self.held.front().is_some_and(|h| h.0 < oldest) {
            let Some((_, rest)) = self.held.pop_front() else { break };
            self.resting.push_back((started, rest));
        }
        unsent::first_held(self.held.front().map(|h| h.0));
    }

    /// The first run of `n` free slots.
    fn free_slots(&self, n: u32) -> Option<u32> {
        let mut run = 0;
        for (i, &t) in self.taken.iter().enumerate() {
            run = if t { 0 } else { run + 1 };
            if run == n {
                return Some(i as u32 + 1 - n);
            }
        }
        None
    }

    /// A buffer of `slots` slots, `size` bytes, its host copy over its
    /// slots' addresses; `large` with all its units free.
    fn new_buffer(&mut self, slots: u32, size: u64, large: bool) -> Option<u32> {
        if self.taken.is_empty() {
            self.taken = vec![false; (RANGE[1].load(Relaxed) / LARGE) as usize];
        }
        let Some(slot) = self.free_slots(slots) else {
            add(NO_SLOT, 1);
            said_once(&SAID_SLOTS, "pieces: their address range is full; buffers made from now on are served from title memory (said once; counted)");
            return None;
        };
        let host = crate::host::host()?;
        // A large buffer is a reserved one where the host can (module
        // comment): in the common state, as a committed one is.
        let sparse = if large {
            let sparse = crate::sparse::Sparse::new(
                size,
                chunk(),
                windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATE_COMMON,
                crate::sparse::Class::Geometry,
            );
            if sparse.is_none() {
                crate::sparse::whole(crate::sparse::Class::Geometry);
            }
            sparse
        } else {
            None
        };
        let resource = match &sparse {
            Some(s) => {
                crate::host::note_buffer("streamed geometry's pieces, reserved", s.resource(), size);
                Some(s.resource().clone())
            }
            None => host.uav_buffer(crate::hostmem::Pool::Geometry, size),
        };
        let Some(resource) = resource else {
            add(NO_BUFFER, 1);
            said_once(&SAID_BUFFER, "pieces: no buffer on the card for more pieces; buffers made from now on are served from title memory (said once; counted)");
            return None;
        };
        let start = slot_address(slot);
        crate::host::name(&resource, || {
            format!("pieces {start:#x}+{size:#x}, {}", if large { "large" } else { "a piece's own" })
        });
        let shadow = Arc::new(Shadow::pieces(resource.clone(), start, size));
        {
            let mut shadows = SHADOWS.write().unwrap_or_else(|e| e.into_inner());
            for s in slot..slot + slots {
                self.taken[s as usize] = true;
                if let Some(e) = shadows.get_mut(s as usize) {
                    *e = Some(shadow.clone());
                }
            }
            crate::descriptor::stage::changed(start, start + u64::from(slots) * LARGE);
        }
        let free = large.then(|| Free::whole(UNITS));
        self.buffers.insert(slot, Buffer { resource, slots, free, sparse });
        if large {
            self.large_made += 1;
            add(LARGE_MADE, 1);
        } else {
            self.own_made += 1;
            add(OWN_MADE, 1);
        }
        Some(slot)
    }

    /// Room for a piece of `len` bytes: its slot and offset, and the chunks
    /// it holds of a reserved buffer. `None` too (counted with no buffer)
    /// where the card has no memory for a chunk it needs.
    fn room(&mut self, len: u64) -> Option<(u32, u64, Option<crate::sparse::Span>)> {
        if len > OWN {
            let size = (len + TAIL).next_multiple_of(1 << 16);
            let slot = self.new_buffer(size.div_ceil(LARGE) as u32, size, false)?;
            return Some((slot, 0, None));
        }
        let n = (len / UNIT) as u32;
        let mut found = None;
        for (&slot, b) in &mut self.buffers {
            let Some(free) = b.free.as_mut() else { continue };
            if let Some(first) = free.take(n) {
                found = Some((slot, first));
                break;
            }
        }
        let (slot, first) = match found {
            Some(found) => found,
            None => {
                let slot = self.new_buffer(1, LARGE, true)?;
                let free = self.buffers.get_mut(&slot)?.free.as_mut()?;
                (slot, free.take(n)?)
            }
        };
        let offset = u64::from(first) * UNIT;
        let b = self.buffers.get_mut(&slot)?;
        let span = match &b.sparse {
            Some(sparse) => match sparse.span(offset, len) {
                Some(span) => Some(span),
                None => {
                    if let Some(free) = b.free.as_mut() {
                        free.give(first, n);
                    }
                    add(NO_BUFFER, 1);
                    return None;
                }
            },
            None => None,
        };
        Some((slot, offset, span))
    }

    /// The piece at `address` is released: its space rests until the
    /// submissions started now have finished, and the staged views' entries
    /// of the views the title made of it end
    /// (`crate::descriptor::stage::left`).
    fn release(&mut self, address: u64) {
        let Some(p) = self.pieces.remove(&address) else { return };
        fullest::unknown(address);
        crate::descriptor::stage::left(address, address + p.len.max(1));
        for part in p.system / REACH..=(p.system + p.used.max(1) - 1) / REACH {
            if let Some(there) = self.by_system.get_mut(&part) {
                there.retain(|&a| a != address);
                if there.is_empty() {
                    self.by_system.remove(&part);
                }
            }
        }
        if self.by_object.get(&p.object) == Some(&address) {
            self.by_object.remove(&p.object);
        }
        let own = self.buffers.get(&p.slot).is_some_and(|b| b.free.is_none());
        let rest = if own { Rest::Own(p.slot) } else { Rest::Units(p.slot, (p.offset / UNIT) as u32, (p.len / UNIT) as u32, p.span) };
        if let Some(last) = unsent::waiting() {
            self.held.push_back((last, rest));
            unsent::first_held(self.held.front().map(|h| h.0));
            unsent::many(self.held.len());
            return;
        }
        // (Read after the look above: a list found sent is in a submission started by now.)
        self.resting.push_back((crate::host::submissions().0, rest));
        NEXT_REST.store(self.resting.front().map_or(u64::MAX, |r| r.0), Ordering::Release);
    }

    /// `len` bytes of upload memory, cut from the current upload buffer, or
    /// what must be made first. `made`, memory made for an earlier `Want`
    /// of the same `len`: a buffer of its own is taken; an upload buffer
    /// replaces the current one only if that still lacks room. What is not
    /// used any more (the made buffer, or the one it replaced) is handed
    /// back, to be let go after the lock.
    fn cut(&mut self, len: u64, made: Option<Made>) -> Result<(Cut, Option<Made>), Want> {
        if len > OWN_UPLOAD {
            return match made {
                Some(Made::Own(buffer, data)) => Ok(((buffer, 0, data), None)),
                _ => Err(Want::Own(len)),
            };
        }
        let len16 = len.next_multiple_of(16);
        let spare = if self.upload.as_ref().is_none_or(|a| a.used + len16 > UPLOAD) {
            match made {
                Some(Made::Upload(a)) => self.upload.replace(a).map(Made::Upload),
                _ => return Err(Want::Upload),
            }
        } else {
            made
        };
        let a = self.upload.as_mut().ok_or(Want::Upload)?;
        let at = a.used;
        a.used += len16;
        // SAFETY: inside the upload buffer's mapping (`UPLOAD` bytes).
        Ok(((a.buffer.clone(), at, unsafe { a.data.add(at as usize) }), spare))
    }
}

/// Upload memory a cut lacks ([`State::cut`]): a buffer of its own of that
/// many bytes, or a new upload buffer.
enum Want {
    Own(u64),
    Upload,
}

/// Upload memory made for a [`Want`], with no lock held ([`make_upload`]).
enum Made {
    Own(ID3D12Resource, *mut u8),
    Upload(Upload),
}

/// A cut of upload memory: the buffer, the offset in it, where the CPU
/// writes the bytes.
type Cut = (ID3D12Resource, u64, *mut u8);

/// The upload memory `want` asks for. Called with no lock held: a creation
/// is a driver call.
fn make_upload(want: Want) -> Option<Made> {
    let host = crate::host::host()?;
    // (Refused, the bytes are owed and asked for again: by the rule.)
    let size = if let Want::Own(len) = want { len } else { UPLOAD };
    if !crate::shortmem::may_ask(crate::shortmem::Of::Pc, size) {
        return None;
    }
    Some(match want {
        Want::Own(len) => {
            let (buffer, data) = host.upload_buffer(crate::hostmem::Pool::Upload, len)?;
            Made::Own(buffer, data)
        }
        Want::Upload => {
            let (buffer, data) = host.upload_buffer(crate::hostmem::Pool::Upload, UPLOAD)?;
            crate::host::name(&buffer, || "the pieces' upload memory".into());
            Made::Upload(Upload { buffer, data, used: 0 })
        }
    })
}

/// `len` bytes of upload memory: the buffer, the offset in it, where the
/// CPU writes them. `STATE` protects the table only: memory to be made (a
/// new upload buffer, or a buffer of its own over [`OWN_UPLOAD`]) is made
/// with the lock let go ([`make_upload`]), so that a submission's [`take`]
/// is not held up by a creation; then the lock is taken again and the cut
/// made with the new memory, which replaces the current buffer only if that
/// still lacks room (another cut may have made one meanwhile; the spare is
/// let go after the lock).
fn upload(len: u64) -> Option<Cut> {
    let want = {
        let mut g = state();
        match g.get_or_insert_with(State::default).cut(len, None) {
            Ok((cut, _)) => return Some(cut),
            Err(want) => want,
        }
    };
    // An upload buffer refused: one of this cut's bytes alone may be had.
    let made = match want {
        Want::Own(len) => make_upload(Want::Own(len))?,
        Want::Upload => match make_upload(Want::Upload) {
            Some(made) => made,
            None => match make_upload(Want::Own(len))? {
                Made::Own(buffer, data) => return Some((buffer, 0, data)),
                made => made,
            },
        },
    };
    let mut g = state();
    let (cut, spare) = g.get_or_insert_with(State::default).cut(len, Some(made)).ok()?;
    drop(g);
    drop(spare);
    Some(cut)
}

/// The free units of a large buffer.
///
/// A piece gets the first run that has room. After a while in a city hundreds of short runs lie in
/// front of that one, in every buffer, and each making walked them all with the table's lock held.
/// So for each length `1 << c` the place is kept in front of which no run is that long, and a
/// search begins there: at the same run in the end.
#[derive(Default)]
struct Free {
    /// First unit -> units, apart.
    runs: BTreeMap<u32, u32>,
    /// No run that begins before `none_before[c]` has `1 << c` units or more.
    none_before: [u32; LENGTHS],
}

/// Lengths up to a whole buffer's.
const LENGTHS: usize = 21;
const _: () = assert!(UNITS < 1 << LENGTHS);

/// `LARP_PIECES_FROM` (on; `0`: every search begins at the buffer's start).
fn from_known() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::perf_flags::speed_on("LARP_PIECES_FROM"))
}

impl Free {
    fn whole(units: u32) -> Free {
        Free { runs: BTreeMap::from([(0, units)]), ..Free::default() }
    }

    /// `n` units (one at least) from the first free run that has them.
    fn take(&mut self, n: u32) -> Option<u32> {
        let from = if from_known() { self.none_before[n.ilog2() as usize] } else { 0 };
        let mut longest = 0;
        let found = self.runs.range(from..).find(|&(_, &len)| {
            let fits = len >= n;
            if !fits {
                longest = longest.max(len);
            }
            fits
        });
        let found = found.map(|(&first, &len)| (first, len));
        // Of the lengths no run passed on the way has: in front of `from` there is none of them either.
        let end = found.map_or(u32::MAX, |f| f.0);
        for (c, before) in self.none_before.iter_mut().enumerate().skip(n.ilog2() as usize) {
            if 1 << c > longest {
                *before = (*before).max(end);
            }
        }
        let (first, len) = found?;
        self.runs.remove(&first);
        if len > n {
            self.runs.insert(first + n, len - n);
        }
        Some(first)
    }

    /// Units `[first, first + n)` free again, joined with their neighbours.
    fn give(&mut self, mut first: u32, mut n: u32) {
        let runs = &mut self.runs;
        if let Some((&a, &len)) = runs.range(..first).next_back()
            && a + len == first
        {
            runs.remove(&a);
            first = a;
            n += len;
        }
        if let Some(&len) = runs.get(&(first + n)) {
            runs.remove(&(first + n));
            n += len;
        }
        runs.insert(first, n);
        for before in &mut self.none_before[..=n.ilog2() as usize] {
            *before = (*before).min(first);
        }
    }
}

static SAID_SLOTS: std::sync::Once = std::sync::Once::new();
static SAID_BUFFER: std::sync::Once = std::sync::Once::new();
static SAID_UPLOAD: std::sync::Once = std::sync::Once::new();
static SAID_REFILL: std::sync::Once = std::sync::Once::new();
static SAID_UNREADABLE: std::sync::Once = std::sync::Once::new();

fn said_once(once: &'static std::sync::Once, text: &'static str) {
    once.call_once(|| tracing::warn!("{text}"));
}

/// The title creates buffer object `object` (its vtable `vtable`, bind
/// `bind`) over `len` bytes of memory at `system` (`gbuf_create_resource`,
/// replaced by the front end). Memory in the arena gets a piece: its
/// address, which the object's +0x38 holds from now on, its bytes as they
/// are now on their way up. None for memory outside the arena, and
/// (counted) when the card or the range has no room, or there is no upload
/// memory for the bytes: the buffer is then served from title memory as any
/// other.
pub fn make(object: usize, vtable: usize, system: usize, len: usize, bind: u16) -> Option<u64> {
    if RANGE[1].load(Relaxed) == 0 {
        return None;
    }
    if !crate::pager::in_arena(system, len.max(1)) {
        // The object was made before, over memory in the arena, and not
        // ended since: that piece is not its any more.
        if let Some(s) = state().as_mut()
            && let Some(old) = s.by_object.get(&object).copied()
        {
            s.release(old);
            add(REMADE, 1);
        }
        return None;
    }
    let _zone = larp_tracy::zone!("pieces: made");
    #[cfg(feature = "diagnostics")]
    let began = std::time::Instant::now();
    let kind = kind_of(vtable);
    let plen = (len as u64).max(1).next_multiple_of(UNIT);
    let settled_drop;
    let (address, id) = {
        let mut g = state();
        let s = g.get_or_insert_with(State::default);
        settled_drop = s.settle();
        // The same object made again with no end between: its piece is
        // not the title's any more.
        if let Some(&old) = s.by_object.get(&object) {
            s.release(old);
            add(REMADE, 1);
        }
        // Only the overlap counters and their diagnostic records need this index walk.
        let meeting = if cfg!(feature = "diagnostics") { s.meeting(system, system + len.max(1)) } else { Vec::new() };
        if !meeting.is_empty() {
            add(OVER_LIVE, 1);
            let twice: usize = meeting
                .iter()
                .filter_map(|a| s.pieces.get(a))
                .map(|p| (system + len).min(p.system + p.used).saturating_sub(system.max(p.system)))
                .max()
                .unwrap_or(0);
            add(OVER_BYTES, twice as u64);
            #[cfg(feature = "diagnostics")]
            for old in &meeting {
                if let Some(p) = s.pieces.get(old) {
                    made_over(*old, p, s.next_id, object, vtable, system, len, bind);
                }
            }
        }
        let Some((slot, offset, span)) = s.room(plen) else {
            add(REFUSED, 1);
            return None;
        };
        let address = slot_address(slot) + offset;
        s.next_id += 1;
        let id = s.next_id;
        LATEST.store(id, Relaxed);
        s.pieces.insert(
            address,
            Piece {
                id,
                slot,
                offset,
                len: plen,
                system,
                used: len,
                object,
                bind,
                kind,
                written: false,
                refilled: false,
                span,
                #[cfg(feature = "diagnostics")]
                bound: false,
            },
        );
        for part in system / REACH..=(system + len.max(1) - 1) / REACH {
            s.by_system.entry(part).or_default().push(address);
        }
        s.by_object.insert(object, address);
        (address, id)
    };
    if !settled_drop.is_empty() {
        crate::host::reap_now(0, settled_drop);
    }
    add(MADE + kind as usize, 1);
    #[cfg(feature = "diagnostics")]
    made_bind(bind, kind, vtable);
    let given = handed_out(&Owed { address, id, system, len, at: 0 }, |bytes| {
        wait_for_room(bytes.len as u64);
        send(bytes)
    });
    if given.is_some() {
        add(MADE_BYTES, len as u64);
    }
    #[cfg(feature = "diagnostics")]
    add(MADE_US, began.elapsed().as_micros() as u64);
    given
}

/// The address of the piece just made for `bytes`, all it holds, once `send`
/// has queued them. With no upload memory for them the piece is released and
/// nobody gets its address: its space still holds what lay there before.
fn handed_out(bytes: &Owed, send: impl FnOnce(&Owed) -> bool) -> Option<u64> {
    if bytes.len == 0 || send(bytes) {
        return Some(bytes.address);
    }
    add(NO_UPLOAD, 1);
    said_once(&SAID_UPLOAD, "pieces: no upload memory for a new piece's bytes; the buffer is served from title memory (said once; counted)");
    unmade(bytes.address);
    None
}

/// The piece made at `address` was not used after all (the title's
/// creation failed after it): released at once.
pub fn unmade(address: u64) {
    let mut g = state();
    if let Some(s) = g.as_mut() {
        s.release(address);
    }
}

/// The title ends buffer object `object`, whose memory is at `system`
/// (`gbuf_release`, before it runs): its piece is released. An object in
/// the arena with no piece is counted (one refused a piece, or one over a
/// piece's address: the compute graph's).
pub fn ended(object: usize, system: usize) {
    if RANGE[1].load(Relaxed) == 0 {
        return;
    }
    let mut g = state();
    let Some(s) = g.as_mut() else { return };
    match s.by_object.get(&object).copied() {
        Some(address) => {
            s.release(address);
            add(ENDED, 1);
        }
        None if crate::pager::in_arena(system, 1) => add(ENDED_NO_PIECE, 1),
        None => {}
    }
}

/// Bytes that go up: `len` of the system copy at `system`, to `at` bytes into
/// the piece `id` at `address`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Owed {
    address: u64,
    id: u64,
    system: usize,
    len: usize,
    at: u64,
}

/// `len` bytes of the system copy at `system`, written again since the piece
/// was made, go up to `at` bytes into the piece `id` at `address`, queued for the next submission; dropped if the
/// piece is gone by then. With no upload memory to be had they are owed.
fn go_up(address: u64, id: u64, system: usize, len: usize, at: u64) {
    if len == 0 {
        return;
    }
    wait_for_room(len as u64);
    let bytes = Owed { address, id, system, len, at };
    if !send(&bytes) {
        add(NO_UPLOAD, 1);
        said_once(&SAID_REFILL, "pieces: no upload memory for a piece's bytes written again; they go up with a later submission (said once; counted)");
        let mut owed = OWED.lock().unwrap_or_else(|e| e.into_inner());
        if !owed.contains(&bytes) {
            owed.push(bytes);
        }
        HAS_OWED.store(true, Ordering::Release);
    }
}

/// `len` bytes of title memory at `system` go up to `at` of `to`, a buffer of `crate::trees`,
/// with the pieces' own copies: ahead of the next submission's lists and behind the mapping of its
/// memory. False, and nothing goes, with no upload memory or where they cannot be read.
pub(crate) fn raise(to: &ID3D12Resource, at: u64, system: usize, len: usize) -> bool {
    let Some((from, offset, data)) = upload(len as u64) else { return false };
    // SAFETY: the upload memory cut for these `len` bytes.
    let into = unsafe { std::slice::from_raw_parts_mut(data, len) };
    if !crate::host::read_title(system as *const u8, into) {
        return false;
    }
    let _g = state();
    WAITING.fetch_add(len as u64, Relaxed);
    queue(crate::host::CopyUp { class: crate::host::CopyClass::Pieces, to: to.clone(), from, offset, at, len: len as u64 });
    true
}

/// Fills `into` by `read`; zeros, all of it, if that does not take the whole:
/// not what the upload memory held before. Whether it did.
fn fill_upload(into: &mut [u8], read: impl FnOnce(&mut [u8]) -> bool) -> bool {
    let whole = read(into);
    if !whole {
        into.fill(0);
    }
    whole
}

/// Queues `bytes`, counted by the caller already ([`State::bytes`]), for the
/// next submission; given up if their piece is gone. False with no upload
/// memory: no longer counted then.
fn send(bytes: &Owed) -> bool {
    let &Owed { address, id, system, len, at } = bytes;
    let Some((buffer, offset, data)) = upload(len as u64) else {
        release_room(state(), len as u64);
        return false;
    };
    // SAFETY: the upload memory cut for these `len` bytes.
    let into = unsafe { std::slice::from_raw_parts_mut(data, len) };
    let whole = fill_upload(into, |into| crate::host::read_title(system as *const u8, into));
    if !whole {
        add(UNREADABLE, 1);
        said_once(&SAID_UNREADABLE, "pieces: a system copy could not be read; zeros went up in its place (said once; counted)");
    }
    let fullest = if whole && at == 0 {
        fullest::fullest(into, |to, from| crate::host::read_title((system + from) as *const u8, to))
    } else {
        None
    };
    let mut g = state();
    let s = g.get_or_insert_with(State::default);
    let Some(to) = s.pieces.get(&address).filter(|p| p.id == id).and_then(|p| Some((s.buffers.get(&p.slot)?.resource.clone(), p.offset)))
    else {
        release_room(g, len as u64);
        return true;
    };
    let (to, offset_in) = to;
    // The copy of the bytes first, then the number: a list that finds the number is sent behind
    // the copy.
    queue(crate::host::CopyUp {
        class: crate::host::CopyClass::Pieces,
        to,
        from: buffer,
        offset,
        at: offset_in + at,
        len: len as u64,
    });
    s.fullest_of(address, id, len, fullest);
    true
}

/// Of `owed`, what is still owed: those `wants` says no to are given up, the
/// others sent in their order until `send` finds no memory.
fn pay(owed: Vec<Owed>, wants: impl Fn(&Owed) -> bool, mut send: impl FnMut(&Owed) -> bool) -> Vec<Owed> {
    let mut left = owed.into_iter().filter(|o| wants(o));
    let mut still = Vec::new();
    for bytes in left.by_ref() {
        if !send(&bytes) {
            still.push(bytes);
            break;
        }
    }
    still.extend(left);
    still
}

/// Sends what is owed, ahead of the submission about to start, as far as
/// upload memory may be asked for and is had. Not what a program was declared
/// to write since: that is the card's.
fn pay_owed() {
    let owed = std::mem::take(&mut *OWED.lock().unwrap_or_else(|e| e.into_inner()));
    let n = owed.len();
    let still = pay(
        owed,
        |o| state().as_ref().is_some_and(|s| s.pieces.get(&o.address).is_some_and(|p| p.id == o.id && !p.written)),
        |o| {
            // (Counted with no wait for room: the submission that makes room is this one.)
            WAITING.fetch_add(o.len as u64, Relaxed);
            send(o)
        },
    );
    if still.len() < n {
        tracing::info!("pieces: bytes that had no upload memory went up with a later submission: {}, {} still owed", n - still.len(), still.len());
    }
    let mut owed = OWED.lock().unwrap_or_else(|e| e.into_inner());
    // (Those owed since come after.)
    owed.splice(0..0, still);
    HAS_OWED.store(!owed.is_empty(), Ordering::Release);
}

/// Waits, if upload bytes over the bound wait for a submission, until one
/// took them (at most a second, counted); then counts `len` with them.
fn wait_for_room(len: u64) {
    let mut g = state();
    let busy = || {
        let bytes = WAITING.load(Relaxed);
        bytes > 0 && bytes + len > MOST
    };
    if busy() {
        add(WAITS, 1);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while busy() {
            let left = until.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                add(WAIT_TIMEOUTS, 1);
                break;
            }
            // (In short waits: a submission that takes the copies without this lock can say so
            // between the look and the wait.)
            let left = if taken_apart() { left.min(DRAINED_LOOK) } else { left };
            g = DRAINED.wait_timeout(g, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
    WAITING.fetch_add(len, Relaxed);
    drop(g);
}

/// A copy of `len` bytes counted by [`wait_for_room`] is given up (no
/// upload memory, or its piece gone): its bytes go, under `g` (the table's
/// lock), and a making waiting for room is woken once the lock is let go.
/// Left unwoken, it slept out its whole second (from ka1qux/clancy-larp
/// dfe0e1a).
fn release_room(g: std::sync::MutexGuard<'_, Option<State>>, len: u64) {
    fewer(len);
    drop(g);
    DRAINED.notify_all();
}

/// The copies waiting for the submission about to start (`Host::pieces_send`,
/// ahead of its lists).
pub(crate) fn take() -> Vec<crate::host::CopyUp> {
    if HAS_OWED.load(Ordering::Acquire) {
        pay_owed();
    }
    if !HAS_COPIES.load(Ordering::Acquire)
        && NEXT_REST.load(Ordering::Acquire) > crate::host::submissions().1
        && !unsent::some_ready()
    {
        return Vec::new();
    }
    // Where another thread is in the table its freed spaces are settled by a later submission, or by
    // the next making: nothing is late but their being free.
    let mut g = if taken_apart() {
        match STATE.try_lock() {
            Ok(g) => Some(g),
            Err(std::sync::TryLockError::Poisoned(e)) => Some(e.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        }
    } else {
        Some(state())
    };
    let settled_drop = g.as_mut().and_then(|g| g.as_mut()).map(State::settle).unwrap_or_default();
    let copies = {
        let mut queued = QUEUED.lock().unwrap_or_else(|e| e.into_inner());
        HAS_COPIES.store(false, Ordering::Release);
        std::mem::take(&mut *queued)
    };
    // Only the bytes of the copies taken go: those of copies still being
    // read into upload memory stay counted until they are queued or given up.
    let taken: u64 = copies.iter().map(|c| c.len).sum();
    fewer(taken);
    drop(g);
    if !settled_drop.is_empty() {
        crate::host::reap_now(0, settled_drop);
    }
    if taken != 0 {
        DRAINED.notify_all();
    }
    copies
}

/// The title finished writing a vertex copy whose vertex buffer uses `len`
/// bytes at `system` (`crate::streamed::filled`): those bytes of its pieces
/// go up again.
pub(crate) fn filled(system: usize, len: usize) {
    if RANGE[1].load(Relaxed) == 0 || len == 0 {
        return;
    }
    let found = {
        let mut g = state();
        let Some(s) = g.as_mut() else { return };
        s.written_again(system, len)
    };
    if found.is_empty() {
        add(FILLS_NO_PIECE, 1);
    }
    for (address, id, from, n, at) in found {
        go_up(address, id, from, n, at);
        add(FILLS, 1);
        add(FILL_BYTES, n as u64);
    }
}

/// The streaming allocator takes the memory `[system, system + len)` back
/// (`crate::pager`): the pieces whose system copies meet it are released.
pub(crate) fn released(system: usize, len: usize) {
    if RANGE[1].load(Relaxed) == 0 {
        return;
    }
    let mut g = state();
    let Some(s) = g.as_mut() else { return };
    for address in s.meeting(system, system + len.max(1)) {
        s.release(address);
        add(RELEASED, 1);
    }
}

/// The host copy object of the buffer that holds `address`, a piece's
/// address (`crate::shadow` `found`, before anything else); None outside the
/// range or in a slot with no buffer.
#[track_caller]
pub(crate) fn answer(address: u64) -> Option<Arc<Shadow>> {
    if !holds(address, 1) {
        return None;
    }
    let shadow = SHADOWS.read().unwrap_or_else(|e| e.into_inner()).get(slot_of(address) as usize)?.clone();
    #[cfg(feature = "diagnostics")]
    {
        ANSWERED.note(std::panic::Location::caller(), 1);
        if let Some(s) = state().as_mut()
            && let Some(address) = s.at(address).map(|(a, _)| *a)
            && let Some(p) = s.pieces.get_mut(&address)
        {
            p.bound = true;
        }
    }
    shadow
}

/// Diagnostics: an address of the arena reached the card with no piece
/// behind it (`crate::shadow` `found`): answered as any title memory, and
/// counted with its asker.
#[cfg(feature = "diagnostics")]
pub(crate) fn arena_asked(address: u64, at: &'static std::panic::Location<'static>) {
    ARENA_ASKERS.note(at, 1);
    let mut first = FIRST_ARENA.lock().unwrap_or_else(|e| e.into_inner());
    if first.len() < 8 && !first.contains(&(address >> 16)) {
        first.push(address >> 16);
    }
}

/// The system copy of piece address `address`: where the CPU finds the
/// bytes the piece was made from. None for an address with no live piece.
pub fn system(address: u64) -> Option<u64> {
    if !holds(address, 1) {
        return None;
    }
    let g = state();
    let (a, p) = g.as_ref()?.at(address)?;
    Some(p.system as u64 + (address - a))
}

/// Who reads at an address it was given ([`readable`]).
#[derive(Clone, Copy)]
pub(crate) enum Reader {
    /// A fill of constants or of a list's scratch memory (`HostList::defer_fill`).
    Fill = 0,
    /// A table's constant view off 256 bytes inside a piece (`crate::draw`).
    Constants = 1,
    /// Rectangle expansion (`crate::draw`).
    Rects = 2,
    /// The ray-tracing input's vertex header (`crate::rt`).
    Header = 3,
    /// The packed indices of format 53 (`crate::bvh`).
    PackedIndices = 4,
    /// A `Map` of a resource object at a piece (`crate::resource`).
    Map = 5,
}

#[cfg(feature = "diagnostics")]
const READERS: [&str; 6] = ["fills", "constant views", "rectangles", "vertex headers", "packed indices", "maps"];

/// Where the layer reads `[at, at + len)` (an address it was given): a
/// piece's system copy for a piece's address (counted by reader, and apart
/// where a program was declared to write the piece: its bytes on the card
/// are not the system copy's), else `at`.
pub(crate) fn readable(at: u64, len: u64, reader: Reader) -> u64 {
    if !holds(at, len) {
        return at;
    }
    let g = state();
    let Some((a, p)) = g.as_ref().and_then(|s| s.at(at)) else {
        add(READ_NO_PIECE, 1);
        return at;
    };
    add(READS + reader as usize, 1);
    if p.written {
        add(READS_WRITTEN + reader as usize, 1);
    }
    p.system as u64 + (at - a)
}

/// The bytes of a piece's system copy, for a reader that must not get
/// another owner's: the title gives the memory back whenever it likes, and the
/// streaming allocator hands it out again. Read at the call, while the title
/// still names the piece, never at the submission.
pub(crate) struct Source {
    /// The piece's address, and which making it is.
    address: u64,
    id: u64,
    from: usize,
    /// The bytes from there to the piece's end.
    room: usize,
}

/// The piece at `at`, for [`Source::read`]. None (counted) with no live piece
/// there, and with `unwritten` for one a program was declared to write (its
/// bytes on the card are not the system copy's).
pub(crate) fn source(at: u64, reader: Reader, unwritten: bool) -> Option<Source> {
    let g = state();
    let Some((&a, p)) = g.as_ref().and_then(|s| s.at(at)) else {
        add(READ_NO_PIECE, 1);
        return None;
    };
    if p.written && unwritten {
        return None;
    }
    add(READS + reader as usize, 1);
    if p.written {
        add(READS_WRITTEN + reader as usize, 1);
    }
    let into = at - a;
    Some(Source {
        address: a,
        id: p.id,
        from: p.system + into as usize,
        room: p.len.max(UNIT).saturating_sub(into) as usize,
    })
}

/// The number of the piece made last, without the table's lock: a [`Source`] with a higher one is of a piece made since.
pub(crate) fn latest() -> u64 {
    LATEST.load(Relaxed)
}

/// Whether the pieces of all `sources` are there still.
pub(crate) fn all_there<'a>(mut sources: impl Iterator<Item = &'a Source>) -> bool {
    let g = state();
    g.as_ref().is_some_and(|s| sources.all(|p| s.pieces.get(&p.address).is_some_and(|now| now.id == p.id)))
}

impl Source {
    /// Whether its piece was the last one made at `latest` or an older one ([`latest`]).
    pub(crate) fn by(&self, latest: u64) -> bool {
        self.id <= latest
    }

    /// The bytes from where it was asked for to the piece's end.
    pub(crate) fn room(&self) -> usize {
        self.room
    }

    /// [`Source::read`] from `at` bytes on.
    pub(crate) fn read_at(&self, at: usize, into: &mut [u8]) -> bool {
        let at = at.min(self.room);
        Source { from: self.from + at, room: self.room - at, ..*self }.read(into)
    }

    /// Fills `into` from the system copy, with zeros past the piece's end.
    /// False, and all zeros, if a byte cannot be read or the piece is gone.
    ///
    /// The piece is looked for once more after the copy: it is released
    /// ([`released`]) before its memory is taken back, both under the
    /// allocator's lock, so a piece still there says that the memory was its
    /// own throughout. No lock is held over the copy, which may wait for the
    /// allocator.
    pub(crate) fn read(&self, into: &mut [u8]) -> bool {
        self.read_by(into, |from, into| crate::host::read_title(from, into))
    }

    fn read_by(&self, into: &mut [u8], copy: impl FnOnce(*const u8, &mut [u8]) -> bool) -> bool {
        let n = into.len().min(self.room);
        let (bytes, past) = into.split_at_mut(n);
        past.fill(0);
        let whole = copy(self.from as *const u8, bytes)
            && state().as_ref().is_some_and(|s| s.pieces.get(&self.address).is_some_and(|p| p.id == self.id));
        if !whole {
            into.fill(0);
        }
        whole
    }
}

/// A fill of `into` from title address `at` where that is a piece's: made now
/// (zeros with the piece gone). False for any other address: nothing done.
pub(crate) fn fill(at: u64, into: &mut [u8]) -> bool {
    if !holds(at, into.len() as u64) {
        return false;
    }
    match source(at, Reader::Fill, false) {
        Some(source) => {
            source.read(into);
        }
        None => into.fill(0),
    }
    true
}

/// Shaders were declared to write `[address, address + len)`, piece
/// addresses (`Shadow::gpu_writes`): the piece is the GPU's from now on.
/// Counted by asker, kind and bind.
#[track_caller]
pub(crate) fn gpu_written(address: u64, len: u64) {
    let mut g = state();
    let Some(s) = g.as_mut() else { return };
    // Whether a piece is there or not: the list may run long after it is released.
    if holds(address, 1) {
        let slot = slot_of(address);
        if let Some(sparse) = s.buffers.get(&slot).and_then(|b| b.sparse.as_ref()) {
            sparse.wrote(address - slot_address(slot), len);
        }
    }
    let Some(a) = s.at(address).map(|(a, _)| *a) else {
        add(WRITES_NO_PIECE, 1);
        return;
    };
    let Some(p) = s.pieces.get_mut(&a) else { return };
    p.written = true;
    fullest::unknown(a);
    #[cfg(feature = "diagnostics")]
    {
        WRITERS.note(std::panic::Location::caller(), 1);
        add(WRITES + p.kind as usize, 1);
        add(WRITE_BYTES, len);
        let bind = p.bind;
        drop(g);
        let mut binds = WRITE_BINDS.lock().unwrap_or_else(|e| e.into_inner());
        *binds.entry(bind).or_default() += 1;
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = len;
}

/// A write the layer would make itself at a piece's address.
#[derive(Clone, Copy)]
pub(crate) enum Refused {
    /// The ray-tracing post-build size (`crate::rt`).
    PostBuild = 0,
    /// A list's write of a value (`crate::list` `defer_write_on`).
    ListWrite = 1,
    /// A title copy made in memory, to or from a piece (`crate::host`
    /// `copy_mapped`).
    TitleCopy = 2,
}

const REFUSALS: [&str; 3] = ["post-build sizes", "list writes", "title copies in memory"];

/// A write at a piece's address is refused: counted, the first of each
/// kind said.
pub(crate) fn refused(what: Refused, at: u64, len: u64) {
    add(REFUSED_WRITES + what as usize, 1);
    static SAID: [std::sync::Once; 3] = [const { std::sync::Once::new() }; 3];
    SAID[what as usize].call_once(|| {
        tracing::warn!(
            at = format_args!("{at:#x}"),
            len,
            "pieces: a write of the layer's own at a piece's address is refused ({}; said once per kind, counted)",
            REFUSALS[what as usize]
        )
    });
}

/// A write of ours into title memory the layer makes for the card's work.
#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy)]
pub(crate) enum Ours {
    /// A list's bottom-of-pipe write (`crate::queue`).
    BottomOfPipe = 0,
    /// A title copy carried out in memory (`crate::host` `copy_mapped`).
    TitleCopy = 1,
}

/// Diagnostics: a write of ours into `[at, at + len)` that meets a live
/// piece's system copy is counted (none expected: the piece does not see
/// it).
#[cfg(feature = "diagnostics")]
pub(crate) fn ours(at: usize, len: usize, kind: Ours) {
    if RANGE[1].load(Relaxed) == 0 || !crate::pager::in_arena(at, len.max(1)) {
        return;
    }
    let meets = state().as_ref().is_some_and(|s| !s.meeting(at, at + len.max(1)).is_empty());
    if meets {
        add(OURS + kind as usize, 1);
    }
}

/// The compute graph's source object `object` (`gbuf_uav_alias_slot_create_q`,
/// replaced by the front end) asks for `size` bytes over its buffer: its
/// piece's address, the memory the title's new buffer is made at. None
/// (counted) for a source with no piece; a size past the piece's end is
/// counted and the piece's address given.
pub fn alias_source(object: usize, size: u64) -> Option<u64> {
    if RANGE[1].load(Relaxed) == 0 {
        return None;
    }
    let g = state();
    let s = g.as_ref()?;
    let Some(&address) = s.by_object.get(&object) else {
        add(ALIAS_NO_PIECE, 1);
        return None;
    };
    if s.at(address).is_some_and(|(a, p)| address - a + size > p.len) {
        add(ALIAS_PAST_END, 1);
    }
    Some(address)
}

/// Diagnostics: the ray-tracing input reads the 32 bytes before the vertex
/// buffer at `vb` from `header` (`crate::rt`): counted when `vb` is a
/// piece's and the header lies outside that piece (the format's header is
/// shorter than the input reads).
pub(crate) fn header(header: u64, vb: u64) {
    if !cfg!(feature = "diagnostics") || !holds(vb, 1) {
        return;
    }
    let g = state();
    let Some(s) = g.as_ref() else { return };
    let same = match (s.at(header), s.at(vb)) {
        (Some((a, _)), Some((b, _))) => a == b,
        _ => false,
    };
    if !same {
        add(HEADER_OUTSIDE, 1);
    }
}

// ---- counts (diagnostics) ----

mod at {
    pub(super) const MADE: usize = 0; // by kind, 3
    pub(super) const MADE_BYTES: usize = 3;
    #[cfg(feature = "diagnostics")]
    pub(super) const MADE_US: usize = 4;
    pub(super) const OVER_LIVE: usize = 5;
    pub(super) const REFUSED: usize = 6;
    pub(super) const NO_SLOT: usize = 7;
    pub(super) const NO_BUFFER: usize = 8;
    pub(super) const LARGE_MADE: usize = 9;
    pub(super) const OWN_MADE: usize = 10;
    pub(super) const RELEASED: usize = 11;
    pub(super) const SETTLED: usize = 12;
    pub(super) const FILLS: usize = 13;
    pub(super) const FILL_BYTES: usize = 14;
    pub(super) const FILLS_NO_PIECE: usize = 15;
    #[cfg(feature = "diagnostics")]
    pub(super) const FILLED_BOUND: usize = 16;
    pub(super) const NO_UPLOAD: usize = 17;
    pub(super) const UNREADABLE: usize = 18;
    pub(super) const WAITS: usize = 19;
    pub(super) const WAIT_TIMEOUTS: usize = 20;
    pub(super) const READS: usize = 21; // by reader, 6
    pub(super) const READS_WRITTEN: usize = 27; // by reader, 6
    pub(super) const READ_NO_PIECE: usize = 33;
    #[cfg(feature = "diagnostics")]
    pub(super) const WRITES: usize = 34; // by kind, 3
    #[cfg(feature = "diagnostics")]
    pub(super) const WRITE_BYTES: usize = 37;
    pub(super) const WRITES_NO_PIECE: usize = 38;
    pub(super) const REFUSED_WRITES: usize = 39; // by kind, 3
    #[cfg(feature = "diagnostics")]
    pub(super) const OURS: usize = 42; // by kind, 2
    pub(super) const ALIAS_NO_PIECE: usize = 44;
    pub(super) const ALIAS_PAST_END: usize = 45;
    pub(super) const HEADER_OUTSIDE: usize = 46;
    #[cfg(feature = "diagnostics")]
    pub(super) const VERTEX_CONSTANT: usize = 47;
    pub(super) const UPLOADED: usize = 48;
    pub(super) const UPLOADED_BYTES: usize = 49;
    pub(super) const REMADE: usize = 50;
    pub(super) const OVER_BYTES: usize = 51;
    pub(super) const ENDED: usize = 52;
    pub(super) const ENDED_NO_PIECE: usize = 53;
    pub(super) const COPY_WAITS: usize = 54;
    pub(super) const RECTS_GONE: usize = 55;
    pub(super) const COUNTS: usize = 56;
}
use at::*;

static FRAME: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];

#[inline]
fn add(i: usize, n: u64) {
    #[cfg(feature = "diagnostics")]
    FRAME[i].fetch_add(n, Relaxed);
    #[cfg(not(feature = "diagnostics"))]
    let _ = (i, n, &FRAME);
}

/// The copy queue was told to wait for tile mappings of the pieces'
/// buffers before a submission's copies (`Host::copies_behind_tiles`).
pub(crate) fn copies_waited() {
    add(COPY_WAITS, 1);
}

/// The rectangle expansion found a piece's system copy gone
/// (`crate::draw`): its vertices were zeroed.
pub(crate) fn rects_gone() {
    add(RECTS_GONE, 1);
}

/// The copies a submission sent up (`Host::pieces_send`).
pub(crate) fn sent(copies: &[crate::host::CopyUp]) {
    add(UPLOADED, copies.len() as u64);
    add(UPLOADED_BYTES, copies.iter().map(|c| c.len).sum());
}

/// Counts by where in our code they were asked: the place (a `&'static
/// Location` as an address, 0 while free) and its count. No lock.
#[cfg(feature = "diagnostics")]
struct Askers([(AtomicUsize, AtomicU64); 32]);

#[cfg(feature = "diagnostics")]
impl Askers {
    const fn new() -> Askers {
        Askers([const { (AtomicUsize::new(0), AtomicU64::new(0)) }; 32])
    }

    fn note(&self, at: &'static std::panic::Location<'static>, n: u64) {
        let key = std::ptr::from_ref(at) as usize;
        for slot in &self.0 {
            let held = slot.0.load(Relaxed);
            let ours = held == key
                || (held == 0 && slot.0.compare_exchange(0, key, Relaxed, Relaxed).map_or_else(|now| now == key, |_| true));
            if ours {
                slot.1.fetch_add(n, Relaxed);
                return;
            }
        }
    }

    /// The counts since the last take, largest first, as "where n".
    fn take(&self, frames: f64) -> (f64, String) {
        let mut v: Vec<(String, u64)> = self
            .0
            .iter()
            .filter_map(|slot| {
                let (key, n) = (slot.0.load(Relaxed), slot.1.swap(0, Relaxed));
                // SAFETY: a key is the address of the `&'static Location` it was stored from.
                (key != 0 && n > 0).then(|| (unsafe { &*(key as *const std::panic::Location<'static>) }.to_string(), n))
            })
            .collect();
        v.sort_by(|x, y| y.1.cmp(&x.1));
        let all = v.iter().map(|a| a.1).sum::<u64>() as f64 / frames;
        let named = v.iter().take(8).map(|(at, n)| format!("{at} {:.1}", *n as f64 / frames)).collect::<Vec<_>>().join(", ");
        (all, named)
    }
}

#[cfg(feature = "diagnostics")]
static ANSWERED: Askers = Askers::new();
#[cfg(feature = "diagnostics")]
static ARENA_ASKERS: Askers = Askers::new();
#[cfg(feature = "diagnostics")]
static WRITERS: Askers = Askers::new();
/// The first 64 KiB blocks of the arena asked for with no piece since the
/// last line.
#[cfg(feature = "diagnostics")]
static FIRST_ARENA: Mutex<Vec<u64>> = Mutex::new(Vec::new());
/// Pieces made by bind bit, since the last line.
#[cfg(feature = "diagnostics")]
static BIND_BITS: [AtomicU64; 16] = [const { AtomicU64::new(0) }; 16];
/// Shader writes declared by the piece's bind, since the last line.
#[cfg(feature = "diagnostics")]
static WRITE_BINDS: Mutex<BTreeMap<u16, u64>> = Mutex::new(BTreeMap::new());
/// The classes of the pieces of kind "other" seen, each named once.
#[cfg(feature = "diagnostics")]
static OTHER_CLASSES: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// Diagnostics, since the start: buffer objects made over bytes of a live
/// piece, by whether the bytes are the first object's exactly or only meet
/// them, and by whether the first object's header is still as it was made.
#[cfg(feature = "diagnostics")]
static OVER: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// The first of them, named.
#[cfg(feature = "diagnostics")]
static OVER_NAMED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Diagnostics: buffer object `object` is made over bytes of the live
/// piece `old` at `address`: counted by what the two are, the first 24
/// named with the title's chain at the second making. A live piece's
/// object was not ended by the title (`ended`); whether it is still there
/// is read from its header: its memory (+0x18) the piece's system copy
/// and, unless it is a constant buffer (whose +0x38 is a view record), its
/// +0x38 the piece's address. A header that changed is a placed object
/// whose chunk was used again with no end.
#[cfg(feature = "diagnostics")]
#[allow(clippy::too_many_arguments)]
fn made_over(address: u64, old: &Piece, made: u64, object: usize, vtable: usize, system: usize, len: usize, bind: u16) {
    let word = |at: usize| {
        let mut held = [0u8; 8];
        crate::host::read_title((old.object + at) as *const u8, &mut held).then(|| u64::from_le_bytes(held))
    };
    let as_made = word(0x18) == Some(old.system as u64) && (old.bind & 4 != 0 || word(0x38) == Some(address));
    let same_bytes = old.system == system && old.used == len;
    let case = usize::from(!same_bytes) * 2 + usize::from(!as_made);
    OVER[case].fetch_add(1, Relaxed);
    static NAMED: AtomicU64 = AtomicU64::new(0);
    if NAMED.fetch_add(1, Relaxed) < 24 {
        OVER_NAMED.lock().unwrap_or_else(|e| e.into_inner()).push(format!(
            "first: object {:#x} {:?} bind {:#x} memory {:#x}+{:#x} made {} makings ago, its header {}; second: \
             object {object:#x} {:?} bind {bind:#x} memory {system:#x}+{len:#x}; by {}",
            old.object,
            old.kind,
            old.bind,
            old.system,
            old.used,
            made.saturating_sub(old.id),
            if as_made { "as it was made" } else { "changed" },
            kind_of(vtable),
            crate::writers::chain_text(&crate::writers::title_chain()),
        ));
    }
}

/// Diagnostics: a piece made with bind `bind`: counted by bit; one with a
/// vertex or index bit and the constant-buffer bit (its +0x38 a record,
/// which the rewritten loads would bind as an address) is named once; a
/// class of kind "other" is named once.
#[cfg(feature = "diagnostics")]
fn made_bind(bind: u16, kind: Kind, vtable: usize) {
    for (bit, n) in BIND_BITS.iter().enumerate() {
        if bind >> bit & 1 != 0 {
            n.fetch_add(1, Relaxed);
        }
    }
    if bind & 3 != 0 && bind & 4 != 0 {
        add(VERTEX_CONSTANT, 1);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                bind = format_args!("{bind:#x}"),
                vtable = format_args!("{vtable:#x}"),
                "pieces: a buffer with a vertex or index bind and the constant-buffer bit has a piece; its +0x38 is a \
                 view record, which the root view loads take for an address (said once; counted)"
            )
        });
    }
    if kind == Kind::Other {
        let mut seen = OTHER_CLASSES.lock().unwrap_or_else(|e| e.into_inner());
        if !seen.contains(&vtable) {
            seen.push(vtable);
            tracing::debug!(
                vtable = format_args!("{vtable:#x}"),
                bind = format_args!("{bind:#x}"),
                "pieces: a piece of a buffer object of another class than placed buffers and vertex buffers (said once \
                 per class)"
            );
        }
    }
}

/// The frame lines (diagnostics), with the range open.
#[cfg(feature = "diagnostics")]
pub(crate) fn report(frames: f64) {
    if RANGE[1].load(Relaxed) == 0 {
        return;
    }
    let c: [u64; COUNTS] = std::array::from_fn(|i| FRAME[i].swap(0, Relaxed));
    let per = |i: usize| c[i] as f64 / frames;
    let mb = |i: usize| c[i] as f64 / 1e6 / frames;
    let (live, live_bytes, large, own, resting, waiting) = state().as_ref().map_or((0, 0, 0, 0, 0, 0), |s| {
        (
            s.pieces.len(),
            s.pieces.values().map(|p| p.len).sum::<u64>(),
            s.buffers.values().filter(|b| b.free.is_some()).count(),
            s.buffers.values().filter(|b| b.free.is_none()).count(),
            s.resting.len() + s.held.len(),
            WAITING.load(Relaxed),
        )
    });
    tracing::debug!(
        "  pieces per frame: made {:.2} placed, {:.2} vertex copies, {:.2} other ({:.2} MB, {:.2} ms on the making \
         threads); vertex copies' fills {:.2} ({:.3} MB), fills with no piece {:.2}; copies sent up {:.2} ({:.2} MB); \
         released by the allocator {:.2}, at their object's end {:.2} (ends of objects in the arena with no piece \
         {:.2}), at their object's making again {:.2}; spaces free again once the submissions started at their \
         release finished {:.2}; buffer objects made over bytes a live piece has {:.2} ({:.3} MB of such bytes); large \
         buffers made {:.3}, own buffers made {:.3}; now \
         {live} pieces ({} MB), {large} large buffers, {own} own buffers, {resting} spaces waiting, {:.1} MB up \
         waiting; refused (served from title memory) {}: no slot {}, no buffer {}; upload memory refused {}, reads \
         not all there {}, waits for upload memory {:.2} ({:.2} gave up after 1 s)",
        per(MADE),
        per(MADE + 1),
        per(MADE + 2),
        mb(MADE_BYTES),
        c[MADE_US] as f64 / 1e3 / frames,
        per(FILLS),
        mb(FILL_BYTES),
        per(FILLS_NO_PIECE),
        per(UPLOADED),
        mb(UPLOADED_BYTES),
        per(RELEASED),
        per(ENDED),
        per(ENDED_NO_PIECE),
        per(REMADE),
        per(SETTLED),
        per(OVER_LIVE),
        mb(OVER_BYTES),
        per(LARGE_MADE),
        per(OWN_MADE),
        live_bytes >> 20,
        waiting as f64 / 1e6,
        c[REFUSED],
        c[NO_SLOT],
        c[NO_BUFFER],
        c[NO_UPLOAD],
        c[UNREADABLE],
        per(WAITS),
        per(WAIT_TIMEOUTS),
    );
    let n = crate::sparse::counts(crate::sparse::Class::Geometry);
    let mib = |b: u64| b as f64 / (1 << 20) as f64;
    // What the live pieces would hold with memory in steps of each size:
    // the steps any piece lies on (the pieces are in address order).
    const STEPS: [u64; 4] = [64 << 10, 256 << 10, 1 << 20, 4 << 20];
    let on_steps: [u64; 4] = state().as_ref().map_or([0; 4], |s| {
        let mut held = [0u64; 4];
        let mut next = [0u64; 4];
        for (&address, p) in &s.pieces {
            for (i, step) in STEPS.iter().enumerate() {
                let first = (address / step).max(next[i]);
                let end = (address + p.len).div_ceil(*step);
                if end > first {
                    held[i] += (end - first) * step;
                    next[i] = end;
                }
            }
        }
        held
    });
    tracing::debug!(
        "  pieces, the large buffers as reserved buffers with memory where pieces lie (tiled resources tier {}; from \
         tier 2): {} alive ({:.0} MB reserved, {:.1} MB with memory in {} chunks mapped); per frame: chunks mapped \
         {:.2}, unmapped {:.2}, the copy queue told to wait for mappings {:.2}; since the start: pieces refused for \
         want of a chunk's memory {} (expected 0), large buffers made whole instead {}; the live pieces lie on {:.0} \
         MB in steps of 64 KiB, {:.0} of 256 KiB, {:.0} of 1 MiB, {:.0} of 4 MiB (own buffers with them)",
        n.tier,
        n.buffers,
        mib(n.reserved),
        mib(n.held),
        n.mapped,
        n.maps as f64 / frames,
        n.unmaps as f64 / frames,
        per(COPY_WAITS),
        n.refused,
        n.whole,
        mib(on_steps[0]),
        mib(on_steps[1]),
        mib(on_steps[2]),
        mib(on_steps[3]),
    );
    let (answered, answerers) = ANSWERED.take(frames);
    let (arena, arena_askers) = ARENA_ASKERS.take(frames);
    let first: Vec<u64> = std::mem::take(&mut *FIRST_ARENA.lock().unwrap_or_else(|e| e.into_inner()));
    tracing::debug!(
        "  pieces per frame, lookups answered from pieces {answered:.0} ({answerers}; a bind kept by a draw's memo or \
         a staged view asks once); arena addresses with no piece \
         answered as title memory {arena:.1} ({arena_askers}; the first blocks: {})",
        first.iter().map(|b| format!("{:#x}", b << 16)).collect::<Vec<_>>().join(", "),
    );
    let (writes, writers) = WRITERS.take(frames);
    let binds: BTreeMap<u16, u64> = std::mem::take(&mut *WRITE_BINDS.lock().unwrap_or_else(|e| e.into_inner()));
    tracing::debug!(
        "  pieces per frame, shader writes declared into pieces {writes:.2} ({writers}; {:.2} MB), by kind {}, by bind \
         {}; into the range with no piece {:.2}",
        mb(WRITE_BYTES),
        KINDS.iter().enumerate().map(|(i, k)| format!("{k} {:.2}", per(WRITES + i))).collect::<Vec<_>>().join(", "),
        binds.iter().map(|(b, n)| format!("{b:#x} {:.2}", *n as f64 / frames)).collect::<Vec<_>>().join(", "),
        per(WRITES_NO_PIECE),
    );
    tracing::debug!(
        "  pieces per frame, the layer's reads at a piece's address, from its system copy: {}; of pieces a program was \
         declared to write (the card's bytes differ): {}; at an address of the range with no piece {:.2}; rectangles \
         whose system copy was gone at submission (not drawn) {:.2}; writes of ours refused (expected 0): {}; \
         writes of ours into a live piece's system copy (expected 0): bottom-of-pipe \
         {:.2}, title copies {:.2}",
        READERS.iter().enumerate().map(|(i, r)| format!("{r} {:.2}", per(READS + i))).collect::<Vec<_>>().join(", "),
        READERS
            .iter()
            .enumerate()
            .map(|(i, r)| format!("{r} {:.2}", per(READS_WRITTEN + i)))
            .collect::<Vec<_>>()
            .join(", "),
        per(READ_NO_PIECE),
        per(RECTS_GONE),
        REFUSALS.iter().enumerate().map(|(i, r)| format!("{r} {:.2}", per(REFUSED_WRITES + i))).collect::<Vec<_>>().join(", "),
        per(OURS),
        per(OURS + 1),
    );
    let bits: Vec<String> = BIND_BITS
        .iter()
        .enumerate()
        .filter_map(|(bit, n)| {
            let n = n.swap(0, Relaxed);
            (n > 0).then(|| format!("{:#x} {:.2}", 1u32 << bit, n as f64 / frames))
        })
        .collect();
    tracing::debug!(
        "  pieces per frame, the title's premises: pieces made by bind bit {}; with a vertex or index bit and the \
         constant-buffer bit {:.2} (expected 0); vertex copies filled again after a lookup answered from them {:.2} (expected 0); \
         ray-tracing vertex headers outside the vertex buffer's piece {:.2}; compute graph sources with no piece \
         {:.2}, asking past their piece's end {:.2}",
        if bits.is_empty() { "none".to_owned() } else { bits.join(", ") },
        per(VERTEX_CONSTANT),
        per(FILLED_BOUND),
        per(HEADER_OUTSIDE),
        per(ALIAS_NO_PIECE),
        per(ALIAS_PAST_END),
    );
    let over: Vec<u64> = OVER.iter().map(|n| n.load(Relaxed)).collect();
    if over.iter().any(|&n| n > 0) {
        tracing::debug!(
            "  pieces, buffer objects made over bytes of a live piece since the start: over the same bytes, the first \
             object's header as it was made {}, changed {}; over other bytes that meet them, as it was made {}, \
             changed {}",
            over[0],
            over[1],
            over[2],
            over[3],
        );
        for line in std::mem::take(&mut *OVER_NAMED.lock().unwrap_or_else(|e| e.into_inner())).iter() {
            tracing::debug!("  pieces, a buffer object made over bytes of a live piece: {line}");
        }
    }
}

#[cfg(test)]
mod chunk_tests {
    use super::{LARGE, chunk_for};
    use crate::cardmem::CardSize::{Gb4, Gb6, Gb8, Larger};

    #[test]
    fn smaller_cards_map_geometry_in_smaller_chunks_unless_asked() {
        assert_eq!([Gb4, Gb6, Gb8, Larger].map(|size| chunk_for(None, size) >> 20), [1, 1, 2, 4]);
        for size in [Gb4, Gb6, Gb8, Larger] {
            assert_eq!(["0.25", "1", " 2 ", "4"].map(|v| chunk_for(Some(v), size) >> 18), [1, 4, 8, 16]);
            // No size of ours: as if not set.
            for other in ["", "0", "3", "64", "big"] {
                assert_eq!(chunk_for(Some(other), size), chunk_for(None, size));
            }
            // A large buffer is whole chunks of whole tiles.
            assert!(LARGE.is_multiple_of(chunk_for(None, size)) && chunk_for(None, size).is_multiple_of(64 << 10));
        }
    }
}

#[cfg(test)]
mod held_tests {
    use super::{Rest, State};

    /// A space held for lists rests once the last of them was sent, for the submissions started by
    /// then; one held for a later list stays.
    #[test]
    fn a_held_space_rests_from_when_its_lists_were_sent() {
        let mut s = State::default();
        for (last, unit) in [(4, 1), (4, 2), (9, 3)] {
            s.held.push_back((last, Rest::Units(0, unit, 1, None)));
        }
        s.sent_before(3, 20);
        s.sent_before(4, 21);
        assert_eq!((s.held.len(), s.resting.len()), (3, 0), "the fourth list is not sent");
        s.sent_before(6, 22);
        assert_eq!(s.resting.iter().map(|r| r.0).collect::<Vec<_>>(), [22, 22]);
        s.sent_before(u64::MAX, 25);
        assert!(s.held.is_empty());
        assert_eq!(s.resting.iter().map(|r| r.0).collect::<Vec<_>>(), [22, 22, 25]);
    }
}

#[cfg(test)]
pub(crate) mod source_tests {
    use super::{Kind, LARGE, Piece, RANGE, REACH, Reader, State, UNIT, fill, released, source, state};
    use std::sync::atomic::Ordering::Relaxed;

    /// A piece at `address` whose system copy is `memory`.
    pub(crate) fn place(address: u64, id: u64, memory: &[u8]) {
        let system = memory.as_ptr() as usize;
        let mut g = state();
        let s = g.get_or_insert_with(State::default);
        s.pieces.insert(
            address,
            Piece {
                id,
                slot: u32::MAX,
                offset: 0,
                len: UNIT.max(memory.len() as u64),
                system,
                used: memory.len(),
                object: 0,
                bind: 0,
                kind: Kind::Other,
                written: false,
                refilled: false,
                span: None,
                #[cfg(feature = "diagnostics")]
                bound: false,
            },
        );
        for part in system / REACH..=(system + memory.len() - 1) / REACH {
            s.by_system.entry(part).or_default().push(address);
        }
    }

    /// Where the tests' pieces lie: the one below takes the first address, others are to stay [`UNIT`]s behind it.
    pub(crate) fn range() -> u64 {
        const BASE: u64 = 0x6000_0000_0000;
        RANGE[0].store(BASE, Relaxed);
        RANGE[1].store(LARGE, Relaxed);
        BASE
    }

    /// The tests' range at `base` (0: none any more).
    pub(crate) fn range_at(base: u64) -> u64 {
        RANGE[0].store(base, Relaxed);
        RANGE[1].store(if base == 0 { 0 } else { LARGE }, Relaxed);
        base
    }

    #[test]
    fn a_read_never_gets_the_bytes_of_the_memorys_next_owner() {
        const BASE: u64 = 0x6000_0000_0000;
        range();
        let mut memory = vec![0x33u8; UNIT as usize];
        let (start, len) = (memory.as_ptr() as usize, memory.len());
        let mut into = [0xaau8; 64];

        // A fill is made at the call: the memory may go right after it.
        place(BASE, 1 << 41, &memory);
        assert!(fill(BASE + 16, &mut into));
        released(start, len);
        memory.fill(0x44);
        assert_eq!(into, [0x33; 64]);
        // With no piece there any more: zeros.
        assert!(fill(BASE + 16, &mut into));
        assert_eq!(into, [0; 64]);

        // Given back and written by the next owner between look and copy.
        memory.fill(0x33);
        place(BASE, 2 << 41, &memory);
        let of = source(BASE + 16, Reader::Rects, false).unwrap();
        released(start, len);
        memory.fill(0x44);
        into.fill(0xaa);
        assert!(!of.read(&mut into));
        assert_eq!(into, [0; 64]);
        // The next owner's own piece at the same address is not the one meant.
        place(BASE, 3 << 41, &memory);
        assert!(!of.read(&mut into));
        // Given back while the copy runs.
        let of = source(BASE, Reader::Constants, true).unwrap();
        assert!(!of.read_by(&mut into, |_, into| {
            into.fill(0x44);
            released(start, len);
            true
        }));
        assert_eq!(into, [0; 64]);

        // Alive throughout: its bytes, and zeros past its end.
        place(BASE, 4 << 41, &memory);
        let of = source(BASE + UNIT - 32, Reader::Constants, true).unwrap();
        assert!(of.read(&mut into));
        assert_eq!((into[..32].to_vec(), into[32..].to_vec()), (vec![0x44; 32], vec![0; 32]));
        // Written by a program: not for a reader that wants the card's bytes.
        super::gpu_written(BASE, 16);
        assert!(source(BASE, Reader::Constants, true).is_none() && source(BASE, Reader::Rects, false).is_some());
        released(start, len);

        // The number of a mesh's fullest group stands from the making, and ends with every way its
        // bytes can change.
        let known = || super::fullest::number(BASE).map(|n| n.corners(0, 384));
        memory.fill(0);
        let made = |id: u64, count: Option<u8>| {
            place(BASE, id, &memory);
            assert_eq!(known(), None, "nothing is known of a piece just made");
            state().as_ref().unwrap().fullest_of(BASE, id, memory.len(), count);
        };
        made(5 << 41, None);
        assert_eq!(known(), None, "no mesh's header");
        released(start, len);
        made(6 << 41, Some(70));
        assert_eq!(known(), Some(210));
        // Released; what goes up late for it is nobody's.
        released(start, len);
        assert_eq!(known(), None);
        state().as_ref().unwrap().fullest_of(BASE, 6 << 41, memory.len(), Some(70));
        assert_eq!(known(), None);
        // Another mesh in its place.
        made(7 << 41, Some(9));
        assert_eq!(known(), Some(27));
        // Bytes of the piece before, or a part of this one's, say nothing of it.
        state().as_ref().unwrap().fullest_of(BASE, 6 << 41, memory.len(), Some(70));
        state().as_ref().unwrap().fullest_of(BASE, 7 << 41, memory.len() - 16, Some(70));
        assert_eq!(known(), Some(27));
        // Written on the card, anywhere in it, a copy's too: for good.
        super::gpu_written(BASE + 40, 4);
        assert_eq!(known(), None);
        state().as_ref().unwrap().fullest_of(BASE, 7 << 41, memory.len(), Some(9));
        assert_eq!(known(), None);
        released(start, len);
        // Written again by the title, before its new bytes are read: for good.
        made(8 << 41, Some(9));
        assert_eq!(known(), Some(27));
        assert_eq!(state().as_mut().unwrap().written_again(start + 32, 8).len(), 1);
        assert_eq!(known(), None);
        state().as_ref().unwrap().fullest_of(BASE, 8 << 41, memory.len(), Some(9));
        assert_eq!(known(), None);
        released(start, len);
        // A view that begins inside of it; one at its start says nothing; not an address within.
        made(9 << 41, Some(128));
        super::fullest::viewed(BASE, 0);
        assert_eq!(known(), Some(384));
        assert!(super::fullest::number(BASE + 128).is_none() && super::fullest::number(BASE + UNIT).is_none());
        super::fullest::viewed(BASE, 4);
        assert_eq!(known(), None);
        released(start, len);

        // Other memory is no piece's: left to the caller.
        into.fill(0xaa);
        assert!(!fill(memory.as_ptr() as u64, &mut into));
        assert_eq!(into, [0xaa; 64]);
        RANGE[1].store(0, Relaxed);
    }
}

#[cfg(test)]
mod free_tests {
    use super::{Free, UNITS};
    use std::collections::BTreeMap;

    /// The search from the start, as it was.
    fn first_fit(runs: &BTreeMap<u32, u32>, n: u32) -> Option<u32> {
        runs.iter().find(|&(_, &len)| len >= n).map(|(&first, _)| first)
    }

    #[test]
    fn a_piece_lies_where_the_search_from_the_start_puts_it() {
        assert!(super::from_known(), "on unless turned off");
        let mut seed = 0x1234_5678_9abc_def1u64;
        let mut random = |below: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 16) as u32 % below
        };
        let (mut full, mut passed, mut walked) = (0, 0u64, 0u64);
        for units in [UNITS, 5000, 64] {
            let mut free = Free::whole(units);
            let mut live: Vec<(u32, u32)> = Vec::new();
            for round in 0..20_000 {
                // Filled and emptied by turns.
                let making = random(100) < if round / 2500 % 2 == 0 { 70 } else { 40 };
                if making {
                    let order = random(units.ilog2());
                    let n = 1 + random(1 << order);
                    let at = first_fit(&free.runs, n);
                    walked += free.runs.range(..at.unwrap_or(u32::MAX)).count() as u64;
                    passed += free.runs.range(free.none_before[n.ilog2() as usize]..at.unwrap_or(u32::MAX)).count() as u64;
                    assert_eq!(free.take(n), at, "round {round}, {n} units");
                    match at {
                        Some(at) => live.push((at, n)),
                        None => full += 1,
                    }
                } else if !live.is_empty() {
                    let (at, n) = live.swap_remove(random(live.len() as u32) as usize);
                    free.give(at, n);
                }
            }
            for (at, n) in live {
                free.give(at, n);
            }
            assert_eq!(free.runs, BTreeMap::from([(0, units)]));
        }
        assert!(full > 100, "full {full} times");
        assert!(passed * 3 < walked, "runs passed over: {passed}, from the start {walked}");
        println!("runs passed over: {passed}, from the start {walked}");
    }
}

#[cfg(test)]
mod owed_tests {
    use super::{HAS_OWED, Kind, OWED, Owed, Piece, REACH, State, UNIT, fill_upload, handed_out, pay, state};

    /// A piece whose bytes had no upload memory is nobody's: no address is given
    /// for it, nothing finds it, and nothing is owed to it.
    #[test]
    fn a_piece_is_handed_out_only_once_its_bytes_are_on_their_way() {
        let (address, id, system, object) = (0x7000_0000_0000u64, 1 << 40, 0x5000_0000_0000usize, 0x1234_5678usize);
        let bytes = Owed { address, id, system, len: 256, at: 0 };
        let place = || {
            let mut g = state();
            let s = g.get_or_insert_with(State::default);
            s.pieces.insert(
                address,
                Piece {
                    id,
                    slot: u32::MAX,
                    offset: 0,
                    len: UNIT,
                    system,
                    used: 256,
                    object,
                    bind: 0,
                    kind: Kind::Other,
                    written: false,
                    refilled: false,
                    span: None,
                    #[cfg(feature = "diagnostics")]
                    bound: false,
                },
            );
            s.by_system.entry(system / REACH).or_default().push(address);
            s.by_object.insert(object, address);
        };
        let there = || {
            let g = state();
            let s = g.as_ref().unwrap();
            (s.pieces.contains_key(&address), s.by_object.contains_key(&object), !s.meeting(system, system + 256).is_empty())
        };
        place();
        assert_eq!(handed_out(&bytes, |_| false), None);
        assert_eq!(there(), (false, false, false));
        assert!(!OWED.lock().unwrap().contains(&bytes) && !HAS_OWED.load(std::sync::atomic::Ordering::Acquire));
        // With upload memory it is the title's.
        place();
        assert_eq!(handed_out(&bytes, |b| *b == bytes), Some(address));
        assert_eq!(there(), (true, true, true));
        super::unmade(address);
        assert_eq!(there(), (false, false, false));
    }

    #[test]
    fn what_cannot_be_read_goes_up_as_zeros() {
        let mut into = [0xabu8; 8];
        assert!(!fill_upload(&mut into, |into| {
            into[..3].copy_from_slice(&[1, 2, 3]);
            false
        }));
        assert_eq!(into, [0; 8]);
        assert!(fill_upload(&mut into, |into| {
            into.fill(7);
            true
        }));
        assert_eq!(into, [7; 8]);
    }

    /// A submission takes the copies while a making has the table, in their order, and one that waits
    /// for room goes on once they are gone.
    #[test]
    fn copies_are_taken_while_a_making_holds_the_table() {
        use super::{MOST, WAITING, fewer, queue, take, wait_for_room};
        use std::sync::atomic::Ordering::Relaxed;
        assert!(super::taken_apart(), "on unless turned off");
        let _one = crate::softdevice::one();
        let buffer = crate::rt::software_buffer();
        let before = WAITING.load(Relaxed);
        let copy = |at: u64| crate::host::CopyUp {
            class: crate::host::CopyClass::Pieces,
            to: buffer.clone(),
            from: buffer.clone(),
            offset: 0,
            at,
            len: MOST / 2,
        };
        for at in [1, 2, 3] {
            WAITING.fetch_add(MOST / 2, Relaxed);
            queue(copy(at));
        }
        std::thread::scope(|scope| {
            let table = state();
            let (tell, told) = std::sync::mpsc::channel();
            scope.spawn(move || tell.send(take().iter().map(|c| c.at).collect::<Vec<_>>()));
            let taken = told.recv_timeout(std::time::Duration::from_secs(20));
            drop(table);
            assert_eq!(taken.expect("it waits for the table"), [1, 2, 3]);
        });
        assert_eq!(WAITING.load(Relaxed), before);
        assert!(take().is_empty());
        // Full: a making waits, and is let on by a take that has not the table's lock.
        WAITING.fetch_add(MOST, Relaxed);
        std::thread::scope(|scope| {
            let making = scope.spawn(|| {
                let began = std::time::Instant::now();
                wait_for_room(256);
                began.elapsed()
            });
            std::thread::sleep(std::time::Duration::from_millis(100));
            fewer(MOST);
            assert!(making.join().unwrap() < std::time::Duration::from_millis(900), "it slept its second out");
        });
        fewer(256);
        assert_eq!(WAITING.load(Relaxed), before);
    }

    fn owed(id: u64) -> Owed {
        Owed { address: id << 20, id, system: 0, len: 256, at: 0 }
    }

    #[test]
    fn what_had_no_upload_memory_is_sent_once_there_is_some() {
        let all: Vec<Owed> = (1..=4).map(owed).collect();
        // None to be had: one ask, all still owed, in their order.
        let mut asks = 0;
        let still = pay(all.clone(), |_| true, |_| {
            asks += 1;
            false
        });
        assert_eq!((asks, still), (1, all.clone()));
        // Memory for two, and one piece gone meanwhile.
        let mut sent = Vec::new();
        let still = pay(all.clone(), |o| o.id != 2, |o| {
            let had = sent.len() < 2;
            if had {
                sent.push(o.id);
            }
            had
        });
        assert_eq!(sent, [1, 3]);
        assert_eq!(still, [owed(4)]);
        // Enough for the rest: nothing is owed.
        assert!(pay(still, |_| true, |_| true).is_empty());
        assert!(pay(all, |_| false, |_| unreachable!()).is_empty());
    }
}
