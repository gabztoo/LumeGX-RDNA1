//! Host buffers cut from heaps of ours, for the buffers a frame makes and
//! lets go.
//!
//! A committed buffer is an allocation of the graphics kernel's on
//! Microsoft's runtime (`crate::made`): made and freed every frame by the
//! hundred, they keep the card at paging work. A placed buffer is a piece of
//! a heap that stays: making one maps nothing, and letting it go gives its
//! piece back for the next. vkd3d-proton cuts its buffers so by itself.
//!
//! A piece is whole multiples of 64 KiB, the alignment D3D12 places a
//! buffer on; it is given back when the host destroys the buffer, by a
//! private-data object of the buffer's that the host releases then (as
//! `crate::host`'s `Gone`). The layer lets a buffer go only once the
//! submissions that name it have finished (`crate::host::retire`, a list's
//! reset), so a piece is never taken again while the card may use it.
//!
//! What a piece holds when it is taken again is what the buffer before it
//! held: a committed buffer starts zeroed, a placed one does not. So only
//! buffers whose taker writes every byte it reads later are cut here: upload
//! memory the CPU fills, read-back buffers a copy fills, ray tracing's
//! structures, scratch, decoded inputs, instance arrays and compacted sizes
//! (zeroed by their maker), and a list's indirect arguments. Host copies of
//! title memory, which are read where nothing was written, stay committed
//! (the fed graphics heap's is placed over a heap of its own, new and
//! zeroed: `Host::uav_buffer_in_heap`).
//!
//! A piece may also be taken with no buffer in it ([`Tiles`]): the memory
//! that tiles of a reserved buffer are mapped to, ray tracing's structure
//! memory and positions' pool (`crate::sparse`), whose takers write every
//! byte before it is read too.
//!
//! **Heaps go back.** A piece is taken from the fullest heap that has room
//! for it, so that pieces gather in few heaps and the others empty. A heap
//! with every piece free is released, but for one spare of each kind kept
//! empty for the next buffers: made and let go every frame, they would
//! otherwise make and release a heap at the boundary, also while the card's
//! use is past the layer's target, where it stays on a small card. So
//! memory the reserved buffers give back is the card's again, but for one
//! heap. In the PC's memory a few more empty ones wait [`KEEP_MS`] for the
//! next burst ([`goes`]): uploads come in bursts of several heaps, a second or
//! two apart, and with one spare each burst made its heaps anew. A heap's number stays its own while it lives (pieces name it); a released
//! one's number is taken by the next heap made. Releasing is safe once every
//! piece is free: a buffer's piece is given back when the host destroys the
//! buffer, and a [`Tiles`] only once no tile is mapped to it and no
//! submission may use it.
//!
//! **Streamed models' memory** can have heaps of its own on a small card, of 2 MiB
//! (`LARP_MODEL_HEAPS=1`, [`models`]): a chunk of a model that stays holds that, not 32.
//!
//! **Made ahead** (`LARP_UPLOAD_HEAPS_AHEAD=1`, [`ahead`]): [`FLOOR`] empty upload heaps stand ready
//! however long nothing asks for them, and a thread of ours makes the next as soon as a take leaves
//! fewer, so that whoever wants a buffer at a cut finds room.
//!
//! **The lock.** `POOLS` protects the table of heaps and their free pieces.
//! The driver call that makes a heap is made with no lock held; the heap is
//! installed under the lock afterwards, its number looked for again there.
//! Threads short of room at once share the heap one of them makes
//! ([`Table::take`]). A heap is released after the lock is let go ([`put_back`]).

mod ahead;
mod models;
pub(crate) use models::of_models;
#[cfg(test)]
pub(crate) use models::let_all_go as let_model_heaps_go;

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

/// A heap's size, and the largest buffer cut from one (larger ones are
/// committed, as before).
const HEAP: u64 = 128 << 20;
const MOST: u64 = 32 << 20;
/// What a buffer is placed on (`D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT`).
const STEP: u64 = 64 << 10;

/// The size of the card's heaps on a small card ([`card_heap_for`]). A heap
/// goes back only once every piece in it is free, so a few long-lived pieces
/// (ray tracing's structures, positions' pool, a buffer the title keeps)
/// hold a whole heap: in heaps of 32 MiB they hold a quarter of what they
/// hold in heaps of 128. The price is four times the heaps for the same
/// pieces, each a kernel allocation made and released at a boundary; the
/// spare kept empty ("Heaps go back") is a quarter as large too. Still the
/// largest piece, so a buffer that was placed before is placed now.
const SMALL_HEAP: u64 = 32 << 20;
const _: () = assert!(SMALL_HEAP >= MOST && SMALL_HEAP.is_multiple_of(STEP) && HEAP.is_multiple_of(STEP));

/// The size of the card's heaps made from now on ([`settle`]): [`HEAP`]
/// until the host's budget is known.
static CARD_HEAP: AtomicU64 = AtomicU64::new(HEAP);

/// The size of the heaps in the PC's memory made from now on ([`settle`]):
/// [`SMALL_HEAP`]. One is made at whatever moment none has room, in play too,
/// and larp measured 50 to 80 ms for one of 128 MiB; Windows has to commit and
/// clear all of it. What is free in them (250 to 350 MB of a heap's three
/// kinds at 128) is commit missed elsewhere as well. Their count stays small:
/// all of the game's upload, read-back and shared pieces lie in 6 to 8.
static PC_HEAP: AtomicU64 = AtomicU64::new(SMALL_HEAP);

/// [`PC_HEAP`] for `LARP_SMALL_HEAPS` `switch`.
fn pc_heap_for(switch: crate::caps::Switch) -> u64 {
    if switch == crate::caps::Switch::Off { HEAP } else { SMALL_HEAP }
}

/// The card's heaps' size for `LARP_SMALL_HEAPS` `switch` and the layer's
/// budget of the card's memory at the start, `budget` bytes (0: not known):
/// `auto` takes [`SMALL_HEAP`] under `crate::cardmem::SMALL_CARD`, `1` on
/// any card, `0` never (every heap [`HEAP`], as before).
fn card_heap_for(switch: crate::caps::Switch, budget: u64) -> u64 {
    use crate::caps::Switch;
    match switch {
        Switch::Off => HEAP,
        Switch::On => SMALL_HEAP,
        Switch::Auto if budget != 0 && budget < crate::cardmem::SMALL_CARD => SMALL_HEAP,
        Switch::Auto => HEAP,
    }
}

/// Whether a piece of `len` bytes (whole steps) is cut from a heap of ours:
/// at most [`MOST`], which every heap holds; a larger buffer is committed.
fn placed(len: u64) -> bool {
    len <= MOST
}

/// The size of a heap of `kind` made for a piece of `len` bytes, the card's
/// heaps being `card` bytes and the PC's `pc`: never smaller than the piece.
fn heap_for(kind: Kind, len: u64, card: u64, pc: u64) -> u64 {
    if kind == Kind::Card { card } else { pc }.max(len)
}

/// Settles the card's heaps' size by the layer's budget of the card's
/// memory at the start (`budget`, the lower of the system's and the
/// launch's), once the host's device is made; said in the host's block.
pub(crate) fn settle(budget: u64) {
    let switch = crate::caps::Switch::from_env_or("LARP_SMALL_HEAPS", crate::caps::Switch::Auto);
    let size = card_heap_for(switch, budget);
    CARD_HEAP.store(size, Ordering::Relaxed);
    let pc = pc_heap_for(switch);
    PC_HEAP.store(pc, Ordering::Relaxed);
    crate::caps::said(
        "heaps of placed buffers in the PC's memory of 32 MB, not 128 (LARP_SMALL_HEAPS)",
        "LARP_SMALL_HEAPS",
        pc == SMALL_HEAP,
        "on every PC, 0 for 128",
    );
    crate::caps::said(
        "card heaps of placed buffers of 32 MB, not 128 (LARP_SMALL_HEAPS)",
        "LARP_SMALL_HEAPS",
        size == SMALL_HEAP,
        &format!(
            "a budget of {} MB, {} {} MB",
            budget >> 20,
            if budget != 0 && budget < crate::cardmem::SMALL_CARD { "under" } else { "not under" },
            crate::cardmem::SMALL_CARD >> 20
        ),
    );
}

/// Whether the card's heaps are the small ones ([`settle`]): the streamed textures' follow
/// (`crate::texheap::block`).
pub(crate) fn small() -> bool {
    CARD_HEAP.load(Ordering::Relaxed) == SMALL_HEAP
}

/// Where a buffer's memory is and how it is reached.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Kind {
    /// The card's memory; shaders may write it.
    Card = 0,
    /// Upload memory, mapped for writing.
    Upload = 1,
    /// Read-back memory.
    ReadBack = 2,
    /// System memory the CPU maps (write-back) and shaders read and write
    /// (`Host::shared_buffer`'s).
    Shared = 3,
    /// The card's memory, for the chunks of streamed models ([`of_models`]).
    Models = 4,
}

/// How many [`Kind`]s there are.
const KINDS: usize = 5;

impl Kind {
    /// Where its heaps lie, for `crate::hostmem`.
    fn place(self) -> crate::hostmem::Place {
        place_of(self as usize)
    }
}

/// [`Kind::place`] of the kind numbered `kind`.
fn place_of(kind: usize) -> crate::hostmem::Place {
    if kind == Kind::Card as usize || kind == Kind::Models as usize { crate::hostmem::Place::Card } else { crate::hostmem::Place::Pc }
}

struct Heap<H = ID3D12Heap> {
    heap: H,
    /// Its bytes ([`heap_for`]): heaps of two sizes may live together.
    size: u64,
    /// Free pieces: offset to length, none touching another.
    free: BTreeMap<u64, u64>,
    /// Their bytes.
    free_bytes: u64,
    /// When it was last left empty ([`now_ms`]); means nothing while a piece
    /// is taken.
    emptied: u64,
}

impl<H> Heap<H> {
    fn empty(&self) -> bool {
        self.free_bytes == self.size
    }
}

/// How long an empty heap in the PC's memory waits for the next burst.
const KEEP_MS: u64 = 10_000;

/// The most bytes of empty heaps in the PC's memory kept so, over the three
/// kinds, beside the one spare of each. With heaps of 32 MiB the most that lies
/// empty is so 96 + 160 = 256 MiB of commit, for [`KEEP_MS`]; the spares alone
/// were 384 with heaps of 128. With the commit left low it is none
/// (`crate::commitmem::tight`), and the spares go too ([`let_go_empty`]).
const KEPT_MOST: u64 = 160 << 20;

/// Milliseconds on a clock of this module's.
fn now_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

/// An empty heap, for [`goes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Empty {
    kind: usize,
    number: usize,
    size: u64,
    /// [`Heap::emptied`].
    since: u64,
}

/// Which of the empty heaps are released at `now`, `most` bytes being kept
/// beside the spares. The heap of each kind emptied last is its spare and
/// stays. Of the others the card's go at once; the PC's once they were empty
/// for [`KEEP_MS`], and before that, longest empty first, while together they
/// are over `most`. The `floor` upload heaps emptied last stay as spares do ([`ahead`]).
fn goes(mut empty: Vec<Empty>, now: u64, most: u64, floor: usize) -> Vec<Empty> {
    // Latest first.
    empty.sort_by_key(|e| std::cmp::Reverse(e.since));
    let mut spares = [1; KINDS];
    spares[Kind::Upload as usize] = floor.max(1);
    let mut kept = 0;
    empty.retain(|e| {
        if spares[e.kind] > 0 {
            spares[e.kind] -= 1;
            return false;
        }
        let stays = e.kind != Kind::Card as usize
            && now.saturating_sub(e.since) < KEEP_MS
            && kept + e.size <= most;
        if stays {
            kept += e.size;
        }
        !stays
    });
    empty
}

/// Takes the empty heaps that go now ([`goes`]) out of `pools`, for
/// [`release`] once the lock is let go. (Not the models': [`models`] has its own rule and thread.)
fn take_going(pools: &mut [Pool; KINDS]) -> Vec<(usize, Heap)> {
    let empty: Vec<Empty> = pools
        .iter()
        .enumerate()
        .filter(|&(kind, _)| kind != Kind::Models as usize)
        .flat_map(|(kind, pool)| {
            pool.heaps.iter().enumerate().filter_map(move |(number, h)| {
                let h = h.as_ref().filter(|h| h.empty())?;
                Some(Empty { kind, number, size: h.size, since: h.emptied })
            })
        })
        .collect();
    if empty.len() < 2 {
        return Vec::new();
    }
    let most = if crate::commitmem::tight() { 0 } else { KEPT_MOST };
    goes(empty, now_ms(), most, ahead::floor())
        .into_iter()
        .filter_map(|e| Some((e.kind, pools[e.kind].heaps[e.number].take()?)))
        .collect()
}

/// Once a second: the empty heaps that waited long enough are released.
pub(crate) fn second() {
    models::second();
    let gone = take_going(&mut pools());
    for (kind, h) in gone {
        release(kind, h);
    }
    ahead::second();
}

/// A heap a thread is making ([`Table::take`]).
struct Making {
    id: u64,
    /// The bytes of it that nobody waits for yet.
    left: u64,
}

struct Pool<H = ID3D12Heap> {
    /// By number; `None`: released, the number free for the next heap made.
    heaps: Vec<Option<Heap<H>>>,
    /// The heaps in the making, and the number of the last one begun.
    making: Vec<Making>,
    made: u64,
    /// Makings no heap came of, and the threads waiting for one now.
    failed: u64,
    waiting: u32,
    /// Said once: no more heaps of this kind can be made. (Not after one
    /// refused for want of memory: another is asked for by the rule of
    /// `crate::shortmem`, and buffers are committed meanwhile; from Larp-Navi
    /// 5174005.)
    refused: bool,
}
// SAFETY: `H` is a D3D12 heap, free-threaded (a number in the tests).
unsafe impl<H> Send for Pool<H> {}

impl<H> Pool<H> {
    const fn new() -> Self {
        Pool { heaps: Vec::new(), making: Vec::new(), made: 0, failed: 0, waiting: 0, refused: false }
    }
}

/// The heaps by [`Kind`], and for each what a take waits on for a heap in the
/// making or a piece given back.
struct Table<H = ID3D12Heap> {
    pools: Mutex<[Pool<H>; KINDS]>,
    changed: [Condvar; KINDS],
    /// [`MAKER_WAIT`] and [`WAITS_MOST`], but in a test that counts who waits.
    waits: [Duration; 2],
}

impl<H> Table<H> {
    const fn new() -> Self {
        Table { pools: Mutex::new([const { Pool::new() }; KINDS]), changed: [const { Condvar::new() }; KINDS], waits: [MAKER_WAIT, WAITS_MOST] }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, [Pool<H>; KINDS]> {
        self.pools.lock().unwrap_or_else(|e| e.into_inner())
    }
}

static POOLS: Table = Table::new();

/// Buffers placed, buffers given back, pieces lost (a buffer that took no
/// private data), heaps released, heaps made.
static COUNT: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

fn pools() -> std::sync::MutexGuard<'static, [Pool; KINDS]> {
    POOLS.lock()
}

/// How long a take waits for one heap another thread makes, and for such heaps
/// altogether: then it makes its own.
const MAKER_WAIT: Duration = Duration::from_millis(250);
const WAITS_MOST: Duration = Duration::from_millis(500);

/// Takes that waited for a heap in the making, their waits together and the
/// longest, in us.
static WAITED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

impl<H: Clone> Pool<H> {
    /// A piece of `len` bytes of the fullest heap that has room (module
    /// comment, "Heaps go back"), first fit within it.
    fn cut(&mut self, len: u64) -> Option<(H, usize, u64)> {
        let (_, i, at, n) = self
            .heaps
            .iter()
            .enumerate()
            .filter_map(|(i, h)| {
                let h = h.as_ref()?;
                let (&at, &n) = h.free.iter().find(|&(_, &n)| n >= len)?;
                Some((h.free_bytes, i, at, n))
            })
            .min_by_key(|&(free, ..)| free)?;
        let h = self.heaps[i].as_mut()?;
        h.free.remove(&at);
        if n > len {
            h.free.insert(at + len, n - len);
        }
        h.free_bytes -= len;
        Some((h.heap.clone(), i, at))
    }

    /// The heaps of `size` bytes or more with nothing in them, and those in the making that nobody has asked a part of.
    fn ready(&self, size: u64) -> usize {
        self.heaps.iter().flatten().filter(|h| h.empty() && h.size >= size).count() + self.making.iter().filter(|m| m.left >= size).count()
    }

    fn has_room(&self, len: u64) -> bool {
        self.heaps.iter().flatten().any(|h| h.free.values().any(|&n| n >= len))
    }

    /// `heap` of `size` bytes put in the first free number, with a piece of
    /// `len` bytes cut from its start: the number.
    fn install(&mut self, heap: H, size: u64, len: u64) -> usize {
        let mut free = BTreeMap::new();
        if size > len {
            free.insert(len, size - len);
        }
        // (All of it free where nothing is cut: a heap made ahead.)
        let made = Heap { heap, size, free, free_bytes: size - len, emptied: 0 };
        match self.heaps.iter().position(Option::is_none) {
            Some(i) => {
                self.heaps[i] = Some(made);
                i
            }
            None => {
                self.heaps.push(Some(made));
                self.heaps.len() - 1
            }
        }
    }
}

/// A heap in the making ([`Pool::making`]); however the making ends, those who
/// wait for it are told.
struct Maker<'a, H> {
    table: &'a Table<H>,
    kind: usize,
    id: u64,
}

impl<H> Drop for Maker<'_, H> {
    fn drop(&mut self) {
        let mut pools = self.table.lock();
        let pool = &mut pools[self.kind];
        // (Still there: no heap came of it.)
        if let Some(i) = pool.making.iter().position(|m| m.id == self.id) {
            pool.making.swap_remove(i);
            pool.failed += 1;
        }
        drop(pools);
        self.table.changed[self.kind].notify_all();
    }
}

impl<H: Clone> Table<H> {
    /// A piece of `len` bytes of a heap of `kind`; where none has room, of one
    /// of `size` bytes that `make` makes, called with no lock held.
    ///
    /// Threads that find no room at the same moment do not make a heap each,
    /// which the system would make one after another, the last thread waiting
    /// for all: one makes it, and those whose pieces fit in what it leaves
    /// wait ([`MAKER_WAIT`], [`WAITS_MOST`] in all) and look again
    /// when it is there, or when a piece came back meanwhile. One whose piece
    /// does not fit makes its own at once. `None` where no heap could be made,
    /// also for those who waited for it.
    fn take(&self, kind: usize, len: u64, size: u64, make: impl FnOnce() -> Option<H>) -> Option<(H, usize, u64)> {
        let mut pools = self.lock();
        let failed = pools[kind].failed;
        // The time waited, and the heap that took too long: it is not waited
        // for again. (Another waiter may take the room this one waited for.)
        let (mut waited, mut slow) = (Duration::ZERO, 0);
        loop {
            let pool = &mut pools[kind];
            if let Some(piece) = pool.cut(len) {
                return Some(piece);
            }
            if pool.refused || pool.failed != failed {
                return None;
            }
            let most = self.waits[0].min(self.waits[1].saturating_sub(waited));
            let Some(m) = pool.making.iter_mut().find(|m| !most.is_zero() && m.id != slow && m.left >= len) else {
                break;
            };
            m.left -= len;
            let id = m.id;
            pool.waiting += 1;
            let began = Instant::now();
            loop {
                let left = most.saturating_sub(began.elapsed());
                if left.is_zero() {
                    slow = id;
                    break;
                }
                pools = self.changed[kind].wait_timeout(pools, left).unwrap_or_else(|e| e.into_inner()).0;
                let pool = &pools[kind];
                if pool.has_room(len) || !pool.making.iter().any(|m| m.id == id) {
                    break;
                }
            }
            let pool = &mut pools[kind];
            pool.waiting -= 1;
            if let Some(m) = pool.making.iter_mut().find(|m| m.id == id) {
                m.left += len;
            }
            let took = began.elapsed();
            waited += took;
            let us = took.as_micros() as u64;
            crate::slowframes::waited_for_a_heap(took);
            WAITED[0].fetch_add(1, Ordering::Relaxed);
            WAITED[1].fetch_add(us, Ordering::Relaxed);
            WAITED[2].fetch_max(us, Ordering::Relaxed);
        }
        let pool = &mut pools[kind];
        pool.made += 1;
        let id = pool.made;
        pool.making.push(Making { id, left: size - len });
        drop(pools);
        let maker = Maker { table: self, kind, id };
        let heap = make()?;
        let mut pools = self.lock();
        let pool = &mut pools[kind];
        pool.making.retain(|m| m.id != id);
        let number = pool.install(heap.clone(), size, len);
        drop(pools);
        drop(maker);
        Some((heap, number, 0))
    }

    /// Makes one heap of `kind` for those to come, if fewer than `floor` stand empty or are in the
    /// making for nobody; whether one came. It is in the making for every take meanwhile
    /// ([`Self::take`]), told `make` as whether somebody waits for it. Where none comes of it,
    /// those who waited look again and make their own: it says nothing about theirs.
    fn put_ahead(&self, kind: usize, size: u64, floor: usize, make: impl FnOnce(&dyn Fn() -> bool) -> Option<H>) -> bool {
        let id = {
            let mut pools = self.lock();
            let pool = &mut pools[kind];
            if pool.refused || pool.ready(size) >= floor {
                return false;
            }
            pool.made += 1;
            let id = pool.made;
            pool.making.push(Making { id, left: size });
            id
        };
        let heap = make(&|| self.lock()[kind].waiting != 0);
        let came = heap.is_some();
        let mut pools = self.lock();
        let pool = &mut pools[kind];
        pool.making.retain(|m| m.id != id);
        if let Some(heap) = heap {
            let number = pool.install(heap, size, 0);
            if let Some(h) = &mut pool.heaps[number] {
                h.emptied = now_ms();
            }
        }
        drop(pools);
        self.changed[kind].notify_all();
        came
    }
}

/// A piece of `len` bytes of a heap of `kind`: the heap, its number and the
/// offset ([`Table::take`]).
///
/// `POOLS` protects the table only: the heap is made with no lock held, so
/// that a creation (a driver call) never holds up the buffers the host gives
/// back ([`put_back`]) or another take that finds room. A heap is in `POOLS`
/// only once installed, so nothing cuts from it or releases it before.
#[track_caller]
fn take(device: &ID3D12Device, kind: Kind, len: u64) -> Option<(ID3D12Heap, usize, u64)> {
    let size = match kind {
        Kind::Models => models::heap_size(len),
        _ => heap_for(kind, len, CARD_HEAP.load(Ordering::Relaxed), PC_HEAP.load(Ordering::Relaxed)),
    };
    let at = std::panic::Location::caller();
    let piece = POOLS.take(kind as usize, len, size, || {
        match kind {
            Kind::Upload => ahead::missed(),
            Kind::Models => models::missed(),
            _ => {}
        }
        make_heap(device, kind, size, at)
    });
    match kind {
        Kind::Upload => ahead::taken(device),
        Kind::Models => models::changed(),
        _ => {}
    }
    piece
}

/// A heap of `size` bytes of `kind`, asked for by `at`; `None` where memory is
/// short or the host refuses it. Called with no lock held.
fn make_heap(
    device: &ID3D12Device,
    kind: Kind,
    size: u64,
    at: &'static std::panic::Location<'static>,
) -> Option<ID3D12Heap> {
    let _made = crate::slowframes::making();
    let of = if kind.place() == crate::hostmem::Place::Card { crate::shortmem::Of::Card } else { crate::shortmem::Of::Pc };
    if !crate::shortmem::may_ask(of, size) {
        return None;
    }
    let started = std::time::Instant::now();
    let made = create_heap(device, kind, size);
    say_slow(kind, size, started.elapsed());
    let heap = match made {
        Ok(heap) => heap,
        Err(e) if crate::shortmem::for_want_of_memory(&e) => {
            crate::shortmem::refused(of, size, &e);
            return None;
        }
        Err(e) => {
            let mut pools = pools();
            let pool = &mut pools[kind as usize];
            if !pool.refused {
                pool.refused = true;
                tracing::warn!(
                    kind = kind as usize,
                    error = ?e,
                    "no heap for placed buffers: buffers of this kind are committed from now on"
                );
            }
            return None;
        }
    };
    crate::shortmem::granted(of, size);
    count_heap(&heap, kind, size, at);
    Some(heap)
}

/// A heap made is in the books, whoever made it.
fn count_heap(heap: &ID3D12Heap, kind: Kind, size: u64, at: &'static std::panic::Location<'static>) {
    crate::made::at_place("heap of placed buffers", at, size);
    crate::hostmem::heap_of_pieces(kind.place(), size);
    COUNT[4].fetch_add(1, Ordering::Relaxed);
    crate::host::name(heap, || "a heap of placed buffers".into());
}

/// The driver's call.
fn create_heap(device: &ID3D12Device, kind: Kind, size: u64) -> windows::core::Result<ID3D12Heap> {
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: size,
        Properties: match kind {
            Kind::Card | Kind::Models => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Kind::Upload => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() },
            Kind::ReadBack => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
            Kind::Shared => D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_CUSTOM,
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                ..Default::default()
            },
        },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    };
    let mut heap: Option<ID3D12Heap> = None;
    // SAFETY: plain creation.
    unsafe { device.CreateHeap(&desc, &mut heap) }?;
    heap.ok_or_else(windows::core::Error::empty)
}

/// Says a heap that took the system long to make: whoever wanted a buffer waited for it.
fn say_slow(kind: Kind, size: u64, took: std::time::Duration) {
    static SAID: AtomicU32 = AtomicU32::new(0);
    if took.as_millis() >= 10 && SAID.fetch_add(1, Ordering::Relaxed) < 20 {
        tracing::info!(
            ms = took.as_millis() as u64,
            mb = size >> 20,
            kind = kind as usize,
            "a heap of placed buffers was slow to make (kind 0 on the card, 1 upload, 2 read-back, 3 shared, 4 models' on the card; said 20 times)"
        );
    }
}

/// Gives a placed buffer's piece back ([`put_back`]), counted.
fn give(kind: usize, heap: usize, at: u64, len: u64) {
    put_back(kind, heap, at, len);
    COUNT[1].fetch_add(1, Ordering::Relaxed);
}

/// A piece free again: joined with the free pieces beside it. A heap it
/// leaves empty is released or waits for the next buffers (module comment,
/// "Heaps go back").
fn put_back(kind: usize, heap: usize, at: u64, len: u64) {
    let (released, waiting, emptied) = {
        let mut pools = pools();
        let pool = &mut pools[kind];
        let Some(emptied) = pool.back(heap, at, len) else { return };
        let waiting = pool.waiting != 0;
        let gone = if emptied && kind != Kind::Models as usize { take_going(&mut pools) } else { Vec::new() };
        (gone, waiting, emptied)
    };
    if waiting {
        POOLS.changed[kind].notify_all();
    }
    if emptied && kind == Kind::Models as usize {
        models::changed();
    }
    for (kind, h) in released {
        release(kind, h);
    }
}

impl<H> Pool<H> {
    /// The piece of `len` bytes at `at` of heap number `heap` is free, joined with what is free
    /// beside it: whether that leaves the heap empty. None where there is no such heap.
    fn back(&mut self, heap: usize, mut at: u64, mut len: u64) -> Option<bool> {
        let h = self.heaps.get_mut(heap)?.as_mut()?;
        h.free_bytes += len;
        if let Some((&before, &n)) = h.free.range(..at).next_back()
            && before + n == at
        {
            h.free.remove(&before);
            at = before;
            len += n;
        }
        if let Some(&n) = h.free.get(&(at + len)) {
            h.free.remove(&(at + len));
            len += n;
        }
        h.free.insert(at, len);
        if h.empty() {
            h.emptied = now_ms();
        }
        Some(h.empty())
    }
}

/// A heap taken out of its pool, released by the host (counted): called with
/// no lock held.
fn release(kind: usize, h: Heap) {
    crate::hostmem::heap_of_pieces_gone(place_of(kind), h.size);
    COUNT[3].fetch_add(1, Ordering::Relaxed);
    crate::lastchanges::note(crate::lastchanges::Kind::HeapGone, h.size >> 10);
    drop(h);
}

/// Every empty heap released now, the spare of each kind too, while
/// Windows' commit left is low (`crate::commitmem`): the heaps and their
/// bytes. As safe as [`put_back`]'s release: an empty heap has no piece
/// taken, so no buffer and no [`Tiles`] lies in it. The next piece wanted
/// makes a heap again.
pub(crate) fn let_go_empty() -> [u64; 2] {
    let gone: Vec<(usize, Heap)> = {
        let mut pools = pools();
        let mut gone = Vec::new();
        for (kind, pool) in pools.iter_mut().enumerate() {
            for slot in &mut pool.heaps {
                if slot.as_ref().is_some_and(Heap::empty)
                    && let Some(h) = slot.take()
                {
                    gone.push((kind, h));
                }
            }
        }
        gone
    };
    let bytes = gone.iter().map(|(_, h)| h.size).sum();
    let heaps = gone.len() as u64;
    // Released outside the lock.
    for (kind, h) in gone {
        release(kind, h);
    }
    [heaps, bytes]
}

/// The piece a placed buffer lies in, given back when the host destroys the
/// buffer: private data of the buffer, a minimal COM object (its first
/// field the table of `IUnknown`'s three methods). Its bytes are counted in
/// `pool` (`crate::hostmem`) while it is taken.
#[repr(C)]
struct Piece {
    methods: &'static Methods,
    refs: AtomicU32,
    pool: crate::hostmem::Pool,
    kind: Kind,
    heap: usize,
    at: u64,
    len: u64,
}

#[repr(C)]
struct Methods {
    query: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

static METHODS: Methods = Methods { query: Piece::query, add_ref: Piece::add_ref, release: Piece::release };

/// The key of a [`Piece`] in a buffer's private data.
const KEY: GUID = GUID::from_u128(0x8f3a_2c51_6d0b_4e7a_9c14_5b2e_71d8_a6f3);

impl Piece {
    unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
        if out.is_null() {
            return windows::Win32::Foundation::E_POINTER;
        }
        // SAFETY: the caller's pointers; `this` is a live `Piece`.
        unsafe {
            if !iid.is_null() && *iid == IUnknown::IID {
                Piece::add_ref(this);
                *out = this;
                return windows::Win32::Foundation::S_OK;
            }
            *out = std::ptr::null_mut();
        }
        windows::Win32::Foundation::E_NOINTERFACE
    }

    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        // SAFETY: a live `Piece`.
        unsafe { &*this.cast::<Piece>() }.refs.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        // SAFETY: a live `Piece`.
        let left = unsafe { &*this.cast::<Piece>() }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
        if left == 0 {
            // SAFETY: the last reference: made by `Box::into_raw` in `buffer`.
            let piece = unsafe { Box::from_raw(this.cast::<Piece>()) };
            crate::hostmem::piece_back(piece.pool, piece.kind.place(), piece.len);
            give(piece.kind as usize, piece.heap, piece.at, piece.len);
        }
        left
    }
}

/// A buffer of `size` bytes of `kind` for `pool`, placed in a heap of ours,
/// starting in `state` with `flags`; `None` where it is too large for one
/// or no heap can be made (the caller makes a committed one, as before).
/// Its bytes are not zeroed.
#[track_caller]
pub(crate) fn buffer(
    device: &ID3D12Device,
    kind: Kind,
    pool: crate::hostmem::Pool,
    size: u64,
    state: D3D12_RESOURCE_STATES,
    flags: D3D12_RESOURCE_FLAGS,
) -> Option<ID3D12Resource> {
    let len = size.max(1).next_multiple_of(STEP);
    if !placed(len) {
        return None;
    }
    let (heap, number, at) = take(device, kind, len)?;
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a heap of ours and a piece of it nothing else lies in.
    let placed = unsafe { device.CreatePlacedResource(&heap, at, &desc, state, None, &mut made) };
    let Some(buffer) = placed.as_ref().ok().and(made) else {
        give(kind as usize, number, at, len);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                error = ?placed.err(),
                size,
                kind = kind as usize,
                "a buffer could not be placed in a heap of ours: committed instead (said once)"
            );
        });
        return None;
    };
    let piece = Box::into_raw(Box::new(Piece {
        methods: &METHODS,
        refs: AtomicU32::new(1),
        pool,
        kind,
        heap: number,
        at,
        len,
    }));
    // SAFETY: a COM object of ours, its first field its method table; the
    // `IUnknown` made here owns the reference it was made with.
    let unknown = unsafe { IUnknown::from_raw(piece.cast()) };
    // SAFETY: a plain call on a live buffer; the host takes a reference of
    // its own, and releases it when it destroys the buffer.
    if unsafe { buffer.SetPrivateDataInterface(&KEY, &unknown) }.is_err() {
        // The piece is given back when `unknown` goes, right here: keep it
        // out of the heap instead, so that nothing else is placed in it
        // while this buffer lives.
        std::mem::forget(unknown);
        COUNT[2].fetch_add(1, Ordering::Relaxed);
    }
    // Counted while taken; a lost piece stays counted, as it stays taken.
    crate::hostmem::piece(pool, kind.place(), len);
    COUNT[0].fetch_add(1, Ordering::Relaxed);
    crate::host::name_kind(&buffer, || format!("{pool:?}, placed, {size} bytes"));
    Some(buffer)
}

/// A piece of a heap of ours with no buffer placed in it: memory that tiles of a reserved
/// resource are mapped to (`crate::sparse`). Counted in its pool (`crate::hostmem`) while it is
/// held, and given back when it is dropped: its holder drops it only once no tile is mapped to
/// it and no submission that may use it is running, so a piece is never another buffer's while
/// the card may reach it through a mapping.
/// A piece that was one buffer's is another's only in a later submission: D3D12 needs no
/// aliasing barrier there ("the synchronization definition of ExecuteCommandLists is equivalent
/// to an aliasing barrier", `CreatePlacedResource`), and a buffer needs no initialization.
pub(crate) struct Tiles {
    heap: ID3D12Heap,
    number: usize,
    at: u64,
    len: u64,
    kind: Kind,
    pool: crate::hostmem::Pool,
}

// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for Tiles {}
// SAFETY: as above.
unsafe impl Sync for Tiles {}

impl Tiles {
    /// The heap it lies in.
    pub(crate) fn heap(&self) -> &ID3D12Heap {
        &self.heap
    }

    /// Its offset in the heap, in bytes (on 64 KiB, a tile's size).
    pub(crate) fn at(&self) -> u64 {
        self.at
    }
}

impl Drop for Tiles {
    fn drop(&mut self) {
        crate::hostmem::piece_back(self.pool, self.kind.place(), self.len);
        put_back(self.kind as usize, self.number, self.at, self.len);
    }
}

/// A piece of `len` bytes (whole 64 KiB tiles, at most the largest piece a buffer is cut from)
/// of a heap of `kind` for `pool`, with no buffer in it; `None` where it is larger or no heap
/// has room and none can be made.
pub(crate) fn tiles(device: &ID3D12Device, kind: Kind, pool: crate::hostmem::Pool, len: u64) -> Option<Tiles> {
    if len == 0 || !len.is_multiple_of(STEP) || !placed(len) {
        return None;
    }
    let (kind, (heap, number, at)) = match take(device, kind, len) {
        Some(piece) => (kind, piece),
        // (No heap for the models: what the others have free, before the caller goes without.)
        None if kind == Kind::Models => (Kind::Card, take(device, Kind::Card, len)?),
        None => return None,
    };
    crate::hostmem::piece(pool, kind.place(), len);
    Some(Tiles { heap, number, at, len, kind, pool })
}

/// For the line of `crate::made`: buffers placed and given back since the
/// start, pieces lost, heaps held, heaps released since the start.
pub(crate) fn counts() -> [u64; 5] {
    let heaps = pools().iter().map(|p| p.heaps.iter().flatten().count() as u64).sum();
    [
        COUNT[0].load(Ordering::Relaxed),
        COUNT[1].load(Ordering::Relaxed),
        COUNT[2].load(Ordering::Relaxed),
        heaps,
        COUNT[3].load(Ordering::Relaxed),
    ]
}

/// For the card's memory line (`crate::hostmem`): the heaps of placed
/// buffers held, their bytes on the card, the card's heaps' size, and the
/// heaps made and released since the start.
pub(crate) fn line() -> String {
    let (held, card) = {
        let pools = pools();
        let held = pools.iter().map(|p| p.heaps.iter().flatten().count()).sum::<usize>();
        let card = [Kind::Card, Kind::Models].iter().flat_map(|&k| pools[k as usize].heaps.iter().flatten()).map(|h| h.size).sum::<u64>();
        (held, card)
    };
    format!(
        "heaps of placed buffers {held} ({} MB on the card, card heaps of {} MB), {} made and {} released since the start; \
         waits for one another thread made {}, {} ms together, {} ms at most{}",
        card >> 20,
        CARD_HEAP.load(Ordering::Relaxed) >> 20,
        COUNT[4].load(Ordering::Relaxed),
        COUNT[3].load(Ordering::Relaxed),
        WAITED[0].load(Ordering::Relaxed),
        WAITED[1].load(Ordering::Relaxed) / 1000,
        WAITED[2].load(Ordering::Relaxed) / 1000,
        models::line(),
    )
}

#[cfg(test)]
mod size_tests {
    use super::*;
    use crate::caps::Switch;

    const MB: u64 = 1 << 20;

    #[test]
    fn small_cards_get_card_heaps_of_32_mb_by_default() {
        // An RX 5700 XT's budget (8 GB), a 6 GB card, a 10 GB card's (about 9 GB), a launch's 7 GB.
        for budget in [7_300 * MB, 5_800 * MB, 9_300 * MB, 7_168 * MB] {
            assert_eq!(card_heap_for(Switch::Auto, budget), SMALL_HEAP, "{} MB", budget >> 20);
        }
        // 10 GiB and over (12, 16, 32 GB cards), or no budget known: as before.
        for budget in [10 << 30, 11_200 * MB, 15_000 * MB, 31_000 * MB, 0] {
            assert_eq!(card_heap_for(Switch::Auto, budget), HEAP, "{} MB", budget >> 20);
        }
    }

    #[test]
    fn the_switch_forces_either_size() {
        assert_eq!(card_heap_for(Switch::Off, 7_300 * MB), HEAP);
        assert_eq!(card_heap_for(Switch::Off, 0), HEAP);
        assert_eq!(card_heap_for(Switch::On, 31_000 * MB), SMALL_HEAP);
        assert_eq!(card_heap_for(Switch::On, 0), SMALL_HEAP);
    }

    #[test]
    fn every_pc_gets_small_heaps_in_its_memory_unless_told_not_to() {
        assert_eq!([Switch::Auto, Switch::On, Switch::Off].map(pc_heap_for), [SMALL_HEAP, SMALL_HEAP, HEAP]);
        // A large card keeps its own of 128; the largest piece has room in either.
        for kind in [Kind::Upload, Kind::ReadBack, Kind::Shared] {
            for len in [STEP, MOST] {
                assert_eq!(heap_for(kind, len, HEAP, SMALL_HEAP), SMALL_HEAP);
            }
        }
        assert_eq!(heap_for(Kind::Card, STEP, HEAP, SMALL_HEAP), HEAP);
    }

    fn empty(kind: Kind, number: usize, size: u64, since: u64) -> Empty {
        Empty { kind: kind as usize, number, size, since }
    }

    fn numbers(gone: Vec<Empty>) -> Vec<usize> {
        let mut n: Vec<usize> = gone.iter().map(|e| e.number).collect();
        n.sort_unstable();
        n
    }

    #[test]
    fn the_cards_empty_heaps_go_at_once_but_for_the_spare() {
        let of = |number, since| empty(Kind::Card, number, SMALL_HEAP, since);
        assert_eq!(numbers(goes(vec![of(0, 5)], 1_000_000, KEPT_MOST, 0)), Vec::<usize>::new());
        assert_eq!(numbers(goes(vec![of(0, 5), of(1, 6), of(2, 4)], 6, KEPT_MOST, 0)), [0, 2]);
    }

    #[test]
    fn the_pcs_empty_heaps_wait_for_ten_seconds_within_their_cap() {
        let of = |number, since| empty(Kind::Upload, number, SMALL_HEAP, since);
        let all: Vec<Empty> = (0..8).map(|i| of(i, i as u64)).collect();
        // The spare (7) and five more; the longest empty go.
        assert_eq!(numbers(goes(all.clone(), 10, KEPT_MOST, 0)), [0, 1]);
        // After ten seconds all but the spare.
        assert_eq!(numbers(goes(all.clone(), 10 + KEEP_MS, KEPT_MOST, 0)), [0, 1, 2, 3, 4, 5, 6]);
        // With the commit left low none waits.
        assert_eq!(numbers(goes(all, 10, 0, 0)), [0, 1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn at_most_256_mb_lie_empty_in_the_pcs_memory() {
        let mut all = Vec::new();
        for kind in [Kind::Upload, Kind::ReadBack, Kind::Shared] {
            all.extend((0..20).map(|i| empty(kind, i, SMALL_HEAP, i as u64)));
        }
        let held = all.iter().map(|e| e.size).sum::<u64>();
        let gone = goes(all, 20, KEPT_MOST, 0).iter().map(|e| e.size).sum::<u64>();
        assert_eq!(held - gone, 256 * MB);
    }

    /// Bursts of uploads: at a moment in ms, so many heaps wanted at once
    /// beside those in use, all given back 200 ms later. The moments and
    /// numbers are those of the makings of 10 ms and more in a log of the
    /// first half minute of play.
    #[test]
    fn a_burst_finds_the_heaps_of_the_one_before() {
        const BURSTS: [(u64, usize); 8] =
            [(0, 1), (15_950, 3), (17_800, 3), (18_100, 6), (21_700, 1), (25_300, 4), (26_600, 1), (28_450, 1)];
        let made = |most: u64| {
            let (mut idle, mut made) = (Vec::<Empty>::new(), 0);
            for (at, wanted) in BURSTS {
                let gone = goes(idle.clone(), at, most, 0);
                idle.retain(|e| !gone.contains(e));
                let mut used = Vec::new();
                for _ in 0..wanted {
                    used.push(idle.pop().unwrap_or_else(|| {
                        made += 1;
                        empty(Kind::Upload, made, SMALL_HEAP, 0)
                    }));
                }
                for mut e in used {
                    e.since = at + 200;
                    idle.push(e);
                    let gone = goes(idle.clone(), at + 200, most, 0);
                    idle.retain(|e| !gone.contains(e));
                }
            }
            made
        };
        // One spare alone, as before: each burst makes all but one of its
        // heaps. With those that wait: the largest burst's, once.
        assert_eq!((made(0), made(KEPT_MOST)), (13, 6));
    }

    #[test]
    fn a_small_card_alone_leaves_the_pcs_heaps() {
        for kind in [Kind::Upload, Kind::ReadBack, Kind::Shared] {
            assert_eq!(heap_for(kind, STEP, SMALL_HEAP, HEAP), HEAP);
        }
        assert_eq!(heap_for(Kind::Card, STEP, SMALL_HEAP, HEAP), SMALL_HEAP);
        assert_eq!(heap_for(Kind::Card, STEP, HEAP, HEAP), HEAP);
    }

    #[test]
    fn the_largest_piece_still_gets_a_heap_and_larger_ones_are_committed() {
        // The largest piece fills a small heap whole.
        assert_eq!(heap_for(Kind::Card, MOST, SMALL_HEAP, HEAP), SMALL_HEAP);
        assert!(placed(MOST));
        // A heap is never smaller than the piece it is made for.
        assert_eq!(heap_for(Kind::Card, 64 * MB, SMALL_HEAP, HEAP), 64 * MB);
        // Past the largest piece nothing is cut from a heap, whatever its size: the caller
        // commits the buffer, as before (`buffer`, `tiles` refuse it before any heap is asked).
        assert!(!placed(MOST + STEP));
        assert!(!placed(128 * MB));
        assert!(placed(STEP));
    }
}

#[cfg(test)]
mod maker_tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc::channel;

    const MB: u64 = 1 << 20;
    const KIND: usize = Kind::Upload as usize;

    /// `n` threads take `len` bytes each, and no heap comes before each of them waits for one or makes one: the pieces, and
    /// how many heaps were made. By the count of those who wait, not by the clock: here nobody gives up waiting.
    fn at_once(n: usize, len: u64, comes: bool) -> (Vec<Option<(usize, u64)>>, u64) {
        let (mut table, made, all_in) = (Table::<u32>::new(), AtomicU64::new(0), AtomicBool::new(false));
        table.waits = [Duration::from_secs(3600); 2];
        let make = || {
            made.fetch_add(1, Ordering::Relaxed);
            let began = Instant::now();
            while !all_in.load(Ordering::Relaxed) {
                let pools = table.lock();
                if pools[KIND].making.len() + pools[KIND].waiting as usize == n {
                    all_in.store(true, Ordering::Relaxed);
                }
                drop(pools);
                assert!(began.elapsed() < Duration::from_secs(120), "one of them neither waits nor makes one");
                std::thread::sleep(Duration::from_millis(1));
            }
            comes.then_some(7)
        };
        let pieces = std::thread::scope(|s| {
            let threads: Vec<_> = (0..n).map(|_| s.spawn(|| table.take(KIND, len, SMALL_HEAP, make).map(|(_, number, at)| (number, at)))).collect();
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });
        let pools = table.lock();
        assert!(pools[KIND].making.is_empty() && pools[KIND].waiting == 0);
        (pieces, made.into_inner())
    }

    fn all_apart(pieces: &[Option<(usize, u64)>]) -> bool {
        let mut places: Vec<_> = pieces.iter().map(|p| p.expect("a piece")).collect();
        places.sort_unstable();
        places.windows(2).all(|p| p[0] != p[1])
    }

    #[test]
    fn eight_threads_short_of_room_make_one_heap() {
        let (pieces, made) = at_once(8, MB, true);
        assert!(all_apart(&pieces));
        assert_eq!(made, 1);
    }

    #[test]
    fn as_many_heaps_as_the_pieces_fill() {
        // Two of 16 MB fill one; six fill three.
        let (pieces, made) = at_once(6, 16 * MB, true);
        assert!(all_apart(&pieces));
        assert_eq!(made, 3);
        // Each fills one whole: nobody waits for another's.
        let (pieces, made) = at_once(4, SMALL_HEAP, true);
        assert!(all_apart(&pieces));
        assert_eq!(made, 4);
    }

    #[test]
    fn a_heap_that_cannot_be_made_is_asked_for_once() {
        let (pieces, made) = at_once(8, MB, false);
        assert!(pieces.iter().all(Option::is_none));
        assert_eq!(made, 1);
    }

    #[test]
    fn nobody_waits_without_end_and_a_piece_given_back_ends_the_wait() {
        let table = &Table::<u32>::new();
        let (began, begun) = channel();
        let (finish, finished) = channel::<()>();
        std::thread::scope(|s| {
            let slow = s.spawn(move || {
                table.take(KIND, MB, SMALL_HEAP, || {
                    began.send(()).unwrap();
                    finished.recv().unwrap();
                    Some(1)
                })
            });
            begun.recv().unwrap();
            // The first maker hangs: the next makes its own after its wait.
            let start = Instant::now();
            let (heap, number, _) = table.take(KIND, SMALL_HEAP - MB, SMALL_HEAP, || Some(2)).unwrap();
            assert_eq!(heap, 2);
            assert!(start.elapsed() >= MAKER_WAIT && start.elapsed() < MAKER_WAIT * 8);
            // That heap is full but for 1 MB. One that wants 2 waits, and gets
            // what is given back while the first maker still hangs.
            let waits = s.spawn(move || table.take(KIND, 2 * MB, SMALL_HEAP, || Some(3)));
            while table.lock()[KIND].waiting == 0 && !waits.is_finished() {
                std::thread::yield_now();
            }
            {
                let mut pools = table.lock();
                let h = pools[KIND].heaps[number].as_mut().unwrap();
                h.free = BTreeMap::from([(0, SMALL_HEAP)]);
                h.free_bytes = SMALL_HEAP;
            }
            table.changed[KIND].notify_all();
            assert_eq!(waits.join().unwrap().unwrap().0, 2);
            finish.send(()).unwrap();
            assert_eq!(slow.join().unwrap().unwrap().0, 1);
        });
    }

    #[test]
    fn a_maker_that_panics_leaves_no_making_behind() {
        let table = &Table::<u32>::new();
        let ended = std::thread::scope(|s| s.spawn(move || table.take(KIND, MB, SMALL_HEAP, || panic!("on purpose"))).join());
        assert!(ended.is_err());
        assert!(table.lock()[KIND].making.is_empty());
        assert_eq!(table.take(KIND, MB, SMALL_HEAP, || Some(4)), Some((4, 0, 0)));
    }
}

#[cfg(test)]
mod ahead_tests {
    use super::*;

    const UP: usize = Kind::Upload as usize;

    fn ahead(table: &Table<u32>, floor: usize) -> bool {
        table.put_ahead(UP, SMALL_HEAP, floor, |_| Some(9))
    }

    #[test]
    fn as_many_stand_ready_as_the_floor_and_a_take_makes_none() {
        let table = Table::<u32>::new();
        assert_eq!([(); 4].map(|()| ahead(&table, 3)), [true, true, true, false]);
        let none = || -> Option<u32> { panic!("a heap made by the one who wants a buffer") };
        // A burst of three heaps' worth, and the next is made as soon as one is begun.
        assert!(table.take(UP, STEP, SMALL_HEAP, none).is_some());
        assert!(ahead(&table, 3) && !ahead(&table, 3));
        for _ in 0..3 {
            assert!(table.take(UP, MOST, SMALL_HEAP, none).is_some());
        }
        assert_eq!(table.lock()[UP].ready(SMALL_HEAP), 0);
        assert_eq!(table.lock()[UP].heaps.iter().flatten().map(|h| h.free_bytes).sum::<u64>(), SMALL_HEAP - STEP);
    }

    #[test]
    fn a_take_waits_for_the_one_in_the_making_and_makes_its_own_where_none_came() {
        for comes in [true, false] {
            let (table, own) = (Table::<u32>::new(), AtomicU32::new(0));
            let (begun, begins) = std::sync::mpsc::channel();
            std::thread::scope(|s| {
                let table = &table;
                s.spawn(move || {
                    table.put_ahead(UP, SMALL_HEAP, 1, |waited_for| {
                        begun.send(()).unwrap();
                        // (Until the take waits: then it hurries.)
                        let began = Instant::now();
                        while !waited_for() && began.elapsed() < Duration::from_secs(5) {
                            std::thread::yield_now();
                        }
                        assert!(waited_for());
                        comes.then_some(9)
                    })
                });
                begins.recv().unwrap();
                let piece = table.take(UP, STEP, SMALL_HEAP, || {
                    own.fetch_add(1, Ordering::Relaxed);
                    Some(5)
                });
                // A refusal ahead is no refusal of the buffer's.
                assert_eq!(piece.map(|p| p.0), Some(if comes { 9 } else { 5 }));
            });
            assert_eq!(own.load(Ordering::Relaxed), u32::from(!comes));
            let pools = table.lock();
            assert!(!pools[UP].refused && pools[UP].failed == 0 && pools[UP].making.is_empty());
        }
    }

    #[test]
    fn the_floor_stays_however_long_and_goes_with_no_room() {
        let all: Vec<Empty> = (0..6).map(|i| Empty { kind: UP, number: i, size: SMALL_HEAP, since: i as u64 }).collect();
        let gone = |now, most, floor| {
            let mut n: Vec<usize> = goes(all.clone(), now, most, floor).iter().map(|e| e.number).collect();
            n.sort_unstable();
            n
        };
        assert_eq!(gone(1_000_000, KEPT_MOST, 3), [0, 1, 2]);
        assert_eq!(gone(1_000_000, KEPT_MOST, 0), [0, 1, 2, 3, 4]);
        // The other kinds have the one spare they had.
        let back: Vec<Empty> = all.iter().map(|e| Empty { kind: Kind::ReadBack as usize, ..*e }).collect();
        assert_eq!(goes(back, 1_000_000, KEPT_MOST, 3).len(), 5);
    }
}
