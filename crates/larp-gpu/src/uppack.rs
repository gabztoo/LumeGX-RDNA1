//! Copies of uploaded buffer objects (`crate::shadow` `uploaded_copy`)
//! packed into small heaps (`LARP_PACK_UPLOADED=0`: each a committed buffer
//! of its own).
//!
//! The title keeps some thousands of these objects, most of a few KB, and
//! D3D12 places a buffer on 64 KiB alone. Two ways:
//! - **on lines of its own** (`LARP_SHARE_UPLOADED=0`, and the default without
//!   card memory of its own, as graphics in the processor): each copy a buffer placed in a heap of 256 KiB, its bytes at the start;
//! - **parts of one buffer** (`LARP_SHARE_UPLOADED=1`, and the default on
//!   cards with memory of their own): a buffer of 4 MiB for many, each copy's bytes `Copy::base` bytes in, behind those of the
//!   copy before it. Never with `LARP_ROOT_END=0` (see *Past the end*).
//!
//! **One buffer, not one each over the same line.** Until 23 December 2026
//! such copies were buffers of their own that overlapped in a line of 64 KiB,
//! their bytes apart. D3D12 forbids it: "only a single overlapping resource
//! can be used at a time" (`CreatePlacedResource`), and what is invalidated
//! "cannot go any smaller than resource alignment granularities", 64 KiB for
//! a buffer.
//!
//! **What a view may ask.** Bytes begin on [`GRID`] of their buffer, a
//! multiple of 256 (constant views, root views), of 16 (raw views, which
//! structured views are made as) and of every typed element's size, 12 among
//! them. So a view that was on an element of a copy still is, on cards
//! without views by byte offset too. A buffer ends with what is its copy's:
//! a sized view is cut there and never shows a neighbour.
//!
//! **Past the end.** A root view has no end on the host, and the title binds
//! some to objects shorter than what the program reads. On lines of its own
//! a copy has zeros there, to the line's end; stale or foreign bytes there
//! draw wrong. So [`ZEROS`] more bytes behind each copy are its own, and
//! zero: past every offset the title's programs with root views name (the
//! furthest is 2,960 bytes). A read at an offset the program computes may
//! go further: `LARP_ROOT_END` ends those of root buffers with the copy.
//! Those of root constants, 64 KiB at most, it does not: no program of the
//! title's reads any (its 25,889 programs, 23 December 2026), and a bind of a
//! part as such is counted ([`root_constants`]).
//!
//! **End of a buffer.** A root constant view is read 64 KiB deep wherever it
//! begins, so the last 64 KiB of a shared buffer are nobody's: past them is no
//! memory.
//!
//! **One writer.** One buffer may be read anywhere while one queue writes
//! elsewhere in it: "any number of read operations and up to one write
//! operation concurrently as long as the read regions do not intersect the
//! write regions" (Enhanced Barriers, "Single-Queue Simultaneous Access"),
//! also from one queue while others read. The copy queue is that writer, and
//! the lists only read. A program found to write such a copy takes its object
//! out of the class ([`shader_writes`]); from then on, before the list with
//! that write is sent, the bytes of shared copies go up on the graphics queue
//! (`crate::host` `on_graphics`), behind all that both queues run. That list
//! may read other parts of the buffer, which a buffer with a resource state
//! forbids: with `LARP_PARTS_STATELESS=1` it is made without one
//! (`crate::host` `parts_buffer`), and only barriers over all memory order it.
//! Off, as no run seen so far has a program that writes one.
//!
//! **Used again.** A copy holds its place: on lines of its own by private
//! data the host releases when it destroys the buffer; as a part by a
//! [`Hold`], which the copy has (`crate::shadow`), and with it every list
//! that uses the copy, and every view slot that shows it
//! (`crate::descriptor::host` `Shown`). The layer lets those go once the
//! submissions that name them have finished (`crate::host::retire`), at once
//! if none runs; a list recorded and not sent yet, or a view table waiting
//! for one, may name the bytes still. So a place that comes back rests until
//! a submission started after that has finished and [`FRAMES`] frames have
//! begun ([`Rest`]). That is what covers those who keep the buffer alone: a
//! root view and a table's constants, whose list holds the copy, and a copy
//! numbered for reads by address (`crate::memory`), whose number holds it and
//! is made null at the look after it is taken back. A shared buffer goes once its last place has rested, but
//! for one kept empty.
//!
//! **Zeroed.** A copy of title memory must read as zeros until its bytes
//! are up (`crate::heaps` module comment). A place used before holds the old
//! copy's bytes, and that is no matter where the new copy's own go up ahead
//! of the first list that can name it; the first upload writes zeros behind
//! them to the end of the place (`Shadow::sent_bytes`). Where there is no upload memory for
//! them, the copy is made again on bytes no copy held
//! (`crate::shadow::lookup`): a heap is zeroed when it is made, and what lies
//! past all it ever handed out is so still. Copies that do
//! not share all start on such bytes.
//!
//! **Fallback.** A size this does not pack, a heap or placement the host
//! refuses, or private data refused: the caller commits as before,
//! counted.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_DESC, D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, ID3D12Heap,
    ID3D12Resource,
};
use windows::core::{GUID, HRESULT, IUnknown, Interface};

use crate::caps::Switch;

/// A heap's bytes where each copy has lines of its own: what this driver gives a committed resource of 64 KiB.
const HEAP: u64 = 256 << 10;
/// The bytes of a buffer copies share; its last [`LINE`] is given to none.
const SHARED: u64 = 4 << 20;
/// A buffer's placement alignment.
const LINE: u64 = 64 << 10;
/// What a copy's bytes begin on in their buffer: 256, and whole 12-byte elements.
const GRID: u64 = 768;
/// The zeros behind a copy's bytes that are the copy's too (module comment).
const ZEROS: u64 = 3 << 10;
/// What a copy's bytes end on: a constant view's step.
const TAIL: u64 = 256;
/// The largest copy packed: a larger one gains nothing.
const MOST: u64 = HEAP - LINE;

const fn heap_bytes(share: bool) -> u64 {
    if share { SHARED } else { HEAP }
}

const _: () = assert!(GRID.is_multiple_of(TAIL) && GRID.is_multiple_of(12) && GRID.is_multiple_of(16));

/// Copies packed and alive, their bytes, the bytes of heaps alive, copies
/// committed instead (fallbacks of an enabled run).
static COUNT: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Frames that begin before a place that came back is another copy's: more than a list or a view
/// table waits between its recording and its submission.
const FRAMES: u64 = 4;

/// Submissions started and finished, frames begun.
#[derive(Clone, Copy, Debug)]
struct Clock {
    started: u64,
    finished: u64,
    frame: u64,
}

impl Clock {
    fn now() -> Clock {
        let (started, finished) = crate::host::submissions();
        Clock { started, finished, frame: crate::frame::current() }
    }
}

/// A place that came back, kept until submission `after` has finished and frame `frame` has begun.
struct Rest {
    piece: Piece,
    after: u64,
    frame: u64,
}

/// Whether uploaded copies are packed (on by default; `LARP_PACK_UPLOADED=0` commits each).
pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = !std::env::var_os("LARP_PACK_UPLOADED").is_some_and(|v| v == "0");
        if on {
            tracing::info!(
                "uploaded copies: packed in {} KiB (LARP_PACK_UPLOADED), {}",
                heap_bytes(shares()) >> 10,
                if shares() { "parts of one buffer (LARP_SHARE_UPLOADED)" } else { "each on 64 KiB of its own, used once" }
            );
        }
        on
    })
}

/// Whether packed copies are parts of one buffer (`LARP_SHARE_UPLOADED`): by the card, once ([`chosen`]).
fn shares() -> bool {
    SHARES.on(|| chosen(None).on)
}

pub(crate) static SHARES: crate::memsaves::Choice = crate::memsaves::Choice::new();

/// `LARP_SHARE_UPLOADED`: `auto`, on cards with memory of their own; `1`, on any; `0`. Never where root buffers have no
/// end (`LARP_ROOT_END=0`): a read past a copy would find a neighbour. `caps`: none where the card is not known yet.
pub(crate) fn chosen(caps: Option<&crate::caps::Caps>) -> crate::caps::Resolved {
    chosen_for(Switch::from_env_or("LARP_SHARE_UPLOADED", Switch::Auto), caps, larp_shader::emit::root_end())
}

/// `LARP_PARTS_STATELESS=1` (off): the shared buffers are made without a resource state (*One writer*).
/// (Those of `crate::ownedslab` and `crate::budgets` always are.)
pub(crate) fn stateless() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_PARTS_STATELESS").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!("uploaded copies: the buffers they are parts of have no resource state (LARP_PARTS_STATELESS)");
        }
        on
    })
}

fn chosen_for(asked: Switch, caps: Option<&crate::caps::Caps>, root_end: bool) -> crate::caps::Resolved {
    let auto = match caps {
        None => (false, "the card is not known"),
        Some(caps) if crate::memsaves::own_memory(caps) => (true, "a card with memory of its own"),
        Some(_) => (false, "no card memory of its own, or it does not tell"),
    };
    crate::memsaves::choose("LARP_SHARE_UPLOADED", asked, auto, (!root_end).then_some("LARP_ROOT_END=0"))
}

/// Since the start: binds of parts as root constants (views with no end; no program reads one),
/// copies too large to be a part, and copies out of a part through a buffer of the list's, as they
/// began off 512 bytes.
static APART: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
/// What the parts alive would take on lines of 64 KiB of their own.
static LINES: AtomicU64 = AtomicU64::new(0);

pub(crate) fn root_constants() {
    APART[0].fetch_add(1, Relaxed);
}

/// How many since the start, those of `crate::ownedslab`'s parts among them.
pub(crate) fn read_as_root_constants() -> u64 {
    APART[0].load(Relaxed)
}

pub(crate) fn detour() {
    APART[2].fetch_add(1, Relaxed);
}

/// At the end of a load: what the parts save, and what is none and why.
pub(crate) fn say() {
    if !enabled() || !shares() {
        return;
    }
    let [parts, _, _, committed] = COUNT.each_ref().map(|c| c.load(Relaxed));
    let [constants, large, detours] = APART.each_ref().map(|c| c.load(Relaxed));
    let buffers: u64 =
        SHARED_BUFFERS.lock().unwrap_or_else(|e| e.into_inner()).0.iter().flatten().map(|b| b.bytes).sum();
    tracing::info!(
        "small uploaded copies after the load (LARP_SHARE_UPLOADED): {parts} alive would take {} MB on 64 KiB each, the \
         buffers they are parts of take {} MB. Since the start: {constants} read as root \
         constants (should be 0); with a place of their own: {large} larger than {} KiB, {committed} for want of memory; copies out of a part through \
         another buffer (off 512 bytes): {detours}",
        LINES.load(Relaxed) >> 20,
        buffers >> 20,
        MOST >> 10,
    );
}

/// A program wrote a copy of the class ([`shader_writes`]).
static WRITTEN: AtomicBool = AtomicBool::new(false);

/// A list is recorded in which shaders may write a copy that is a part of a shared buffer: the copy
/// queue writes none from here on (module comment).
pub(crate) fn shader_writes() {
    if !WRITTEN.swap(true, Relaxed) {
        tracing::info!("uploaded copies: a program writes one that shares its buffer: their bytes go up on the graphics queue from here on");
    }
}

pub(crate) fn written() -> bool {
    WRITTEN.load(Relaxed)
}

/// Where a copy goes in a heap: its buffer from `line` on, with the copy's bytes in that from
/// `base` to `width` (of a shared buffer, from its start: `line` is 0); `next`: the heap's first byte not handed out after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Spot {
    line: u64,
    base: u64,
    width: u64,
    next: u64,
}

/// The place of a copy of `len` bytes in a heap handed out up to `next`, or in
/// a buffer others are parts of if `share`. `None` if it does not fit, or is over [`MOST`].
fn fit(next: u64, len: u64, share: bool) -> Option<Spot> {
    if len == 0 || len > MOST {
        return None;
    }
    let (line, base) = if share {
        (0, next.next_multiple_of(GRID))
    } else {
        (next.next_multiple_of(LINE), 0)
    };
    let width = base + if share { (len + ZEROS).next_multiple_of(TAIL) } else { len.next_multiple_of(LINE) };
    let end = line + width;
    let last = heap_bytes(share) - if share { LINE } else { 0 };
    (end <= last).then_some(Spot { line, base, width, next: end })
}

/// Bytes of a heap a copy holds: from the first not another's to its last.
#[derive(Clone, Copy, Debug)]
struct Piece {
    heap: usize,
    from: u64,
    to: u64,
}

/// A heap, or a shared buffer: the bytes from `next` on were never handed out, those of `free` (in order, apart) were and came back.
struct Heap<H> {
    heap: H,
    bytes: u64,
    next: u64,
    free: Vec<(u64, u64)>,
    alive: u32,
}

/// The heaps by number (none: the next heap's), and the places that rest, in the order they came back.
struct Pack<H>(Vec<Option<Heap<H>>>, VecDeque<Rest>);

impl<H: Clone> Pack<H> {
    const fn new() -> Self {
        Pack(Vec::new(), VecDeque::new())
    }

    /// A copy's place back, to rest from `now` on.
    fn rest(&mut self, piece: Piece, now: Clock) {
        self.1.push_back(Rest { piece, after: now.started + 1, frame: now.frame + FRAMES });
    }

    /// The places that have rested by `now` free again; the heaps to release (with no lock held).
    fn wake(&mut self, now: Clock) -> Vec<H> {
        let mut gone = Vec::new();
        while let Some(r) = self.1.front().filter(|r| now.finished >= r.after && now.frame >= r.frame) {
            let piece = r.piece;
            self.1.pop_front();
            gone.extend(self.put_back(piece));
        }
        gone
    }

    /// A place for `len` bytes, in the first heap that has one: among the bytes that came back, or
    /// (all there is if `zeroed`) those never handed out.
    fn take(&mut self, len: u64, share: bool, zeroed: bool) -> Option<(H, Spot, Piece)> {
        for (n, h) in self.0.iter_mut().enumerate() {
            let Some(h) = h else { continue };
            let back = if zeroed { None } else {
                h.free.iter().enumerate().find_map(|(i, &(from, to))| {
                    fit(from, len, share).filter(|s| s.next <= to).map(|s| (i, from, to, s))
                })
            };
            let (from, spot) = if let Some((i, from, to, spot)) = back {
                if spot.next == to {
                    h.free.remove(i);
                } else {
                    h.free[i].0 = spot.next;
                }
                (from, spot)
            } else if let Some(spot) = fit(h.next, len, share) {
                (std::mem::replace(&mut h.next, spot.next), spot)
            } else {
                continue;
            };
            h.alive += 1;
            return Some((h.heap.clone(), spot, Piece { heap: n, from, to: spot.next }));
        }
        None
    }

    fn add(&mut self, heap: H, bytes: u64) {
        COUNT[2].fetch_add(bytes, Relaxed);
        let heap = Some(Heap { heap, bytes, next: 0, free: Vec::new(), alive: 0 });
        match self.0.iter_mut().find(|h| h.is_none()) {
            Some(place) => *place = heap,
            None => self.0.push(heap),
        }
    }

    /// A place back, free at once; the heap to release (with no lock held), if that was its last copy and
    /// another heap is empty already.
    fn put_back(&mut self, piece: Piece) -> Option<H> {
        let h = self.0[piece.heap].as_mut().expect("a heap stays while it has a copy");
        let at = h.free.partition_point(|&(from, _)| from < piece.from);
        h.free.insert(at, (piece.from, piece.to));
        if h.free.get(at + 1).is_some_and(|next| next.0 == piece.to) {
            h.free[at].1 = h.free.remove(at + 1).1;
        }
        if at > 0 && h.free[at - 1].1 == piece.from {
            h.free[at - 1].1 = h.free.remove(at).1;
        }
        h.alive -= 1;
        if h.alive > 0 || self.0.iter().flatten().filter(|h| h.alive == 0).count() < 2 {
            return None;
        }
        self.0[piece.heap].take().map(|h| {
            COUNT[2].fetch_sub(h.bytes, Relaxed);
            h.heap
        })
    }
}

/// [`Pack::take`], from a heap made by `make` where none has room. The heap is made with no lock held.
fn take<H: Clone>(
    pack: &Mutex<Pack<H>>,
    now: Clock,
    len: u64,
    share: bool,
    zeroed: bool,
    make: impl FnOnce() -> Option<H>,
) -> Option<(H, Spot, Piece)> {
    fit(0, len, share)?;
    let lock = || pack.lock().unwrap_or_else(|e| e.into_inner());
    let (gone, got) = {
        let mut pack = lock();
        (pack.wake(now), pack.take(len, share, zeroed))
    };
    drop(gone);
    if got.is_some() {
        return got;
    }
    let heap = make()?;
    let mut pack = lock();
    pack.add(heap, heap_bytes(share));
    pack.take(len, share, zeroed)
}

/// The heaps of copies on lines of their own.
static PACK: Mutex<Pack<ID3D12Heap>> = Mutex::new(Pack::new());
/// The shared buffers.
static SHARED_BUFFERS: Mutex<Pack<ID3D12Resource>> = Mutex::new(Pack::new());

/// A copy's place, counted until this is dropped: then it goes back, a part of a shared buffer to
/// rest first, one on lines of its own not to be given out again (only its heap goes).
pub(crate) struct Hold {
    piece: Piece,
    shared: bool,
    bytes: u64,
    number: u64,
    /// Of a part: what it would take on lines of its own.
    lines: u64,
    _true: crate::truebytes::Counted,
}

impl Hold {
    fn new(piece: Piece, shared: bool, len: u64, bytes: u64) -> Hold {
        COUNT[0].fetch_add(1, Relaxed);
        COUNT[1].fetch_add(bytes, Relaxed);
        let _true = crate::truebytes::count(crate::truebytes::Of::Uploaded, len, bytes);
        let lines = if shared { len.next_multiple_of(LINE) } else { 0 };
        LINES.fetch_add(lines, Relaxed);
        static NUMBERS: AtomicU64 = AtomicU64::new(1);
        Hold { piece, shared, bytes, number: NUMBERS.fetch_add(1, Relaxed), lines, _true }
    }
}

impl Hold {
    /// Its number: no other's, before or after.
    pub(crate) fn number(&self) -> u64 {
        self.number
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        COUNT[0].fetch_sub(1, Relaxed);
        COUNT[1].fetch_sub(self.bytes, Relaxed);
        LINES.fetch_sub(self.lines, Relaxed);
        if self.shared {
            SHARED_BUFFERS.lock().unwrap_or_else(|e| e.into_inner()).rest(self.piece, Clock::now());
        } else {
            let heap = PACK.lock().unwrap_or_else(|e| e.into_inner()).put_back(self.piece);
            // (With no lock held.)
            drop(heap);
        }
    }
}

/// A packed copy: its buffer, and where its bytes begin there.
pub(crate) struct Copy {
    pub(crate) buffer: ID3D12Resource,
    pub(crate) base: u64,
    /// Of a part of a shared buffer: the bytes from `base` on that are the copy's alone, and its place,
    /// held by all that name it. None for one on lines of its own, which has zeros behind its bytes
    /// from the start and whose buffer holds its place.
    pub(crate) part: Option<(u64, Arc<Hold>)>,
}

/// A copy of `len` bytes in a heap or a buffer of the pack's, holding its place;
/// `zeroed`: on zeros, else what is there may be an old copy's bytes. `None`
/// for the caller to commit one (counted as a fallback when packing is on
/// and the size is one it packs).
pub(crate) fn copy(len: u64, zeroed: bool) -> Option<Copy> {
    if !enabled() {
        return None;
    }
    let share = shares();
    if fit(0, len, share).is_none() {
        APART[1].fetch_add(u64::from(share && len > MOST), Relaxed);
        return None;
    }
    let placed = if share { part(len, zeroed) } else { place(len) };
    if placed.is_none() {
        COUNT[3].fetch_add(1, Relaxed);
    }
    placed
}

pub(crate) fn part(len: u64, zeroed: bool) -> Option<Copy> {
    // (Zeroed by the host, as a heap is.)
    let make = || {
        let may = crate::shortmem::may_ask(crate::shortmem::Of::Card, SHARED);
        let whole = || {
            let (host, pool) = (crate::host::host()?, crate::hostmem::Pool::Copies);
            if stateless() { host.parts_buffer(pool, SHARED) } else { host.uav_buffer(pool, SHARED) }
        };
        let buffer = may.then(whole).flatten()?;
        crate::host::name(&buffer, || "uploaded copies, parts of one buffer".to_owned());
        Some(buffer)
    };
    let (buffer, spot, piece) = take(&SHARED_BUFFERS, Clock::now(), len, true, zeroed, make)?;
    let room = spot.width - spot.base;
    Some(Copy { buffer, base: spot.base, part: Some((room, Arc::new(Hold::new(piece, true, len, room)))) })
}

fn place(len: u64) -> Option<Copy> {
    let host = crate::host::host()?;
    let (heap, spot, piece) = take(&PACK, Clock::now(), len, false, true, || make(host))?;
    let hold = Hold::new(piece, false, len, spot.width);
    let buffer = host.uav_buffer_from(&heap, spot.line, spot.width)?;
    let holder = Box::into_raw(Box::new(Holder { methods: &METHODS, refs: AtomicU32::new(1), _hold: hold }));
    // SAFETY: a COM object of ours, its first field its method table; the
    // `IUnknown` made here owns the reference it was made with.
    let holder = unsafe { IUnknown::from_raw(holder.cast()) };
    // SAFETY: a plain call on a live buffer; the host takes a reference of
    // its own, and releases it when it destroys the buffer. Refused, `buffer`
    // goes with this call and then `holder`, which gives the place back.
    unsafe { buffer.SetPrivateDataInterface(&KEY, &holder) }.ok()?;
    Some(Copy { buffer, base: spot.base, part: None })
}

fn heap_desc() -> D3D12_HEAP_DESC {
    D3D12_HEAP_DESC {
        SizeInBytes: HEAP,
        Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
        Alignment: 0,
        // Not D3D12_HEAP_FLAG_CREATE_NOT_ZEROED: the heap starts zeroed.
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    }
}

fn make(host: &crate::host::Host) -> Option<ID3D12Heap> {
    let desc = heap_desc();
    let mut heap: Option<ID3D12Heap> = None;
    let _made = crate::slowframes::making();
    // SAFETY: plain creation.
    let made = unsafe { host.device.CreateHeap(&desc, &mut heap) };
    let Some(heap) = made.as_ref().ok().and(heap) else {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::warn!(error = ?made.err(), "uploaded copies: no heap to pack them in: committed (said once)"));
        return None;
    };
    crate::made::at("heap of uploaded copies", desc.SizeInBytes);
    crate::hostmem::heap(crate::hostmem::Pool::Copies, &heap);
    crate::host::name(&heap, || "uploaded copies, packed".to_owned());
    Some(heap)
}

/// For the card's line: copies packed and alive, their bytes, the bytes of
/// the heaps that hold them, copies committed instead; `None` when off.
pub(crate) fn counts() -> Option<[u64; 4]> {
    enabled().then(|| COUNT.each_ref().map(|c| c.load(Relaxed)))
}

/// A packed copy's hold of its place: private data of the buffer, a minimal
/// COM object (its first field the table of `IUnknown`'s three methods)
/// whose last release, as the host destroys the buffer, lets its [`Hold`] go.
#[repr(C)]
struct Holder {
    methods: &'static Methods,
    refs: AtomicU32,
    _hold: Hold,
}

#[repr(C)]
struct Methods {
    query: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

static METHODS: Methods = Methods { query: Holder::query, add_ref: Holder::add_ref, release: Holder::release };

/// The key of a [`Holder`] in a buffer's private data.
const KEY: GUID = GUID::from_u128(0x6a1d_93e4_27bf_4c05_8e3a_d14c_59f2_0b87);

impl Holder {
    unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
        if out.is_null() {
            return windows::Win32::Foundation::E_POINTER;
        }
        // SAFETY: the caller's pointers; `this` is a live `Holder`.
        unsafe {
            if !iid.is_null() && *iid == IUnknown::IID {
                Holder::add_ref(this);
                *out = this;
                return windows::Win32::Foundation::S_OK;
            }
            *out = std::ptr::null_mut();
        }
        windows::Win32::Foundation::E_NOINTERFACE
    }

    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        // SAFETY: a live `Holder`.
        unsafe { &*this.cast::<Holder>() }.refs.fetch_add(1, Relaxed) + 1
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        // SAFETY: a live `Holder`.
        let left = unsafe { &*this.cast::<Holder>() }.refs.fetch_sub(1, std::sync::atomic::Ordering::AcqRel) - 1;
        if left == 0 {
            // SAFETY: the last reference: made by `Box::into_raw` in `place`.
            drop(unsafe { Box::from_raw(this.cast::<Holder>()) });
        }
        left
    }
}

/// For tests of the card by its own device: the adapter with the most memory, said.
#[cfg(test)]
pub(crate) fn largest_card(
    factory: &windows::Win32::Graphics::Dxgi::IDXGIFactory4,
) -> windows::Win32::Graphics::Dxgi::IDXGIAdapter {
    // SAFETY: plain queries.
    let of = |a: &windows::Win32::Graphics::Dxgi::IDXGIAdapter| unsafe { a.GetDesc() }.expect("an adapter");
    // SAFETY: as above.
    let all = (0..).map_while(|n| unsafe { factory.EnumAdapters(n) }.ok());
    let card = all.max_by_key(|a| of(a).DedicatedVideoMemory).expect("an adapter");
    eprintln!("on {}", String::from_utf16_lossy(&of(&card).Description).trim_end_matches('\0'));
    card
}

#[cfg(test)]
mod tests;
