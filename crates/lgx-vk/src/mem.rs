//! Title memory on the card: title addresses are GPU addresses.
//!
//! A reservation is a run of sparse buffers (each at most the card's max buffer size) created at the title's base
//! through a capture-replay address; commits bind 64 KiB pages, decommits unbind them. What backs the card's view
//! depends on the [`Placement`] the HLE picks from the reservation's class:
//!
//! | class | call | card view | CPU pages |
//! |---|---|---|---|
//! | G, C | `reserve(.., Host)` | the title's RAM pages, imported (identity) | the HLE's `VirtualAlloc` at the title VA |
//! | W (our address) | `alloc_rebar` | VRAM | the same VRAM mapped (ReBAR); the address returned is the title's |
//! | O, S | `reserve(.., Vram)` | VRAM | none (the VA stays reserved by the HLE) |
//! | X | none | | plain `VirtualAlloc` |
//!
//! The driver hands out its own GPU addresses where it likes (upward from 0x2_0000_0000 on the R9700, so into the
//! title's ranges once its images take tens of GiB). [`TitleMemory::claim`] takes a whole title window's GPU addresses
//! at start, before the driver can: reservations inside a claimed window use its pieces and never collide (V:
//! 256 GiB claimed in 40 ms, 32 GiB of driver allocations afterwards all outside).
//!
//! Host commits need the title pages committed by the HLE first (they are imported); decommit before the HLE releases
//! them. Nothing is watched: what has card memory beside the title's RAM ([`TitleMemory::shadow`]) is written by those
//! who are told of the title's writes.
//!
//! Readers (`buffer_at`, `resolve`) take no lock: they look at a table that is replaced when a
//! reservation comes or goes ([`map`]). The locks of the rest, in the order they are taken; none of them is held across
//! a call that makes, imports, binds or frees memory, or across a wait for the card:
//!
//! 1. `layout`: which reservations there are.
//! 2. A reservation's `state`: its commit records. A change first claims its range (`Reservation::claim`, which waits
//!    for a change of the same pages under way), then works without the lock, then puts the new records down.
//! 3. `vram`'s, `fresh`, `used`, `old`, `counters`: held for a few instructions.
//!
//! Beside these, for binds only: `fence` (one waited bind at a time, across the wait: only those who take memory away
//! come here), then the card queue's own lock, which every submission takes too, then `queued`: what is queued goes to
//! the driver ahead of any later bind, so binds of one page are made in the order they were asked for.

mod map;
mod records;
mod vram;

use crate::queues::Shared;
use crate::submit::Prologue;
use crate::{Device, Error, Result};
use ash::vk;
use map::{Area, Piece};
use records::{Commits, VramRange, runs};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock, TryLockError};
pub use vram::Page;
use vram::Vram;

pub use map::bit_words;

/// Sparse binding granularity (V: alignment 0x10000 on the R9700).
pub const PAGE: u64 = 0x1_0000;
/// The zeros are put under a claimed window in steps of this size, as reservations come to lie there: what stands for them
/// in the card's page tables takes 4 MiB a GiB, a whole gigabyte for a window of 256 GiB.
const FILL: u64 = 256 << 20;
/// Of a reservation this long the title uses a small part: its steps get the zeros as pages are committed in them.
const WIDE: u64 = 8 << 30;
/// The zeros under the empty pages of the heap view (under those of the claimed windows: [`vram::zeros`]).
const HEAP_ZEROS: u64 = 16 << 20;
/// Regions in one call to the driver, where many small binds go to it while the game runs: the card's queue is held
/// across a call.
const REGIONS: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Placement {
    /// The card reads the title's RAM pages in place.
    Host,
    /// GPU-only VRAM at the title address.
    Vram,
}

/// The addresses our own driver keeps memory under at all times (`vkGetMemoryCapsLGXD`, docs/memory.md of the driver):
/// what is bound there, else zeros of its own. Empty with any other driver, or if it does not.
fn driver_window(dev: &Device) -> (u64, u64) {
    #[repr(C)]
    #[derive(Default)]
    struct Caps {
        struct_bytes: u32,
        version: u32,
        flags: u32,
        reserved: u32,
        zeros: [u64; 2],
        placed_zero_bytes: u64,
        window: [u64; 2],
    }
    type Get = unsafe extern "system" fn(vk::Device, *mut Caps) -> vk::Result;
    // SAFETY: the name's function has this type (lgxd_memory.h), and is given a struct of the size it says.
    unsafe {
        let Some(f) = dev.instance.get_device_proc_addr(dev.raw.handle(), c"vkGetMemoryCapsLGXD".as_ptr()) else { return (0, 0) };
        let get: Get = std::mem::transmute::<unsafe extern "system" fn(), Get>(f);
        let mut caps = Caps { struct_bytes: size_of::<Caps>() as u32, ..Default::default() };
        if get(dev.raw.handle(), &mut caps) != vk::Result::SUCCESS || caps.version < 2 {
            return (0, 0);
        }
        (caps.window[0], caps.window[1])
    }
}

/// Every use the title makes of a buffer.
pub const USAGE: vk::BufferUsageFlags = vk::BufferUsageFlags::from_raw(
    vk::BufferUsageFlags::STORAGE_BUFFER.as_raw()
        | vk::BufferUsageFlags::UNIFORM_BUFFER.as_raw()
        | vk::BufferUsageFlags::UNIFORM_TEXEL_BUFFER.as_raw()
        | vk::BufferUsageFlags::STORAGE_TEXEL_BUFFER.as_raw()
        | vk::BufferUsageFlags::INDEX_BUFFER.as_raw()
        | vk::BufferUsageFlags::VERTEX_BUFFER.as_raw()
        | vk::BufferUsageFlags::INDIRECT_BUFFER.as_raw()
        | vk::BufferUsageFlags::TRANSFER_SRC.as_raw()
        | vk::BufferUsageFlags::TRANSFER_DST.as_raw()
        | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS.as_raw(),
);

/// Title RAM pages as the card's memory, freed with the last commit record that lies on them.
struct Import {
    dev: Arc<Device>,
    mem: vk::DeviceMemory,
    len: u64,
    /// The same bytes as a plain buffer to copy from and to, made at the first ask; `None` inside: the driver refused.
    buf: std::sync::OnceLock<Option<vk::Buffer>>,
    /// It is in `TitleMemory::used`.
    used: AtomicBool,
}

impl Import {
    fn buffer(&self) -> Option<vk::Buffer> {
        *self.buf.get_or_init(|| {
            let mut ext = vk::ExternalMemoryBufferCreateInfo::default().handle_types(vk::ExternalMemoryHandleTypeFlags::HOST_ALLOCATION_EXT);
            let info = vk::BufferCreateInfo::default().size(self.len).usage(vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST).shared().push_next(&mut ext);
            // SAFETY: our import, `len` bytes long.
            let made = unsafe { vram::buffer_over(&self.dev.raw, self.mem, &info) };
            made.inspect_err(|e| tracing::warn!(error = %e, len = self.len, "lgx mem: no buffer over title pages; they are not copied from")).ok()
        })
    }
}

impl Drop for Import {
    fn drop(&mut self) {
        // SAFETY: its last holder says the card is done with it.
        unsafe {
            if let Some(Some(b)) = self.buf.take() {
                self.dev.raw.destroy_buffer(b, None);
            }
            crate::ledger::free(&self.dev.raw, self.mem);
        }
    }
}

type Commit = records::Commit<Import>;

/// Card memory that stands under title addresses in place of RAM pages ([`TitleMemory::map_card`],
/// [`TitleMemory::shadow`]).
struct Local {
    mem: Arc<Import>,
    /// Where the CPU writes it, if not at the title addresses themselves: those are RAM.
    alias: Option<u64>,
}

struct Reservation {
    area: Arc<Area>,
    piece_len: u64,
    /// The GPU address of `pieces[0]` (below the base for a reservation in a claimed window).
    piece_base: u64,
    pieces: Vec<vk::Buffer>,
    /// The pieces are this reservation's own (else a claimed window's, kept on release).
    owned: bool,
    state: Mutex<State>,
    /// A claim was given up.
    done: Condvar,
}

struct State {
    /// None crosses a piece boundary.
    commits: Commits<Import>,
    /// Ranges being changed outside the lock.
    busy: Vec<(u64, u64)>,
    /// Released: a change that waited for it comes too late.
    gone: bool,
}

/// `[from, to)` of a reservation is its holder's to change.
struct Claim<'a> {
    of: &'a Reservation,
    range: (u64, u64),
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        lock(&self.of.state).busy.retain(|r| *r != self.range);
        self.of.done.notify_all();
    }
}

impl Reservation {
    fn new(area: Arc<Area>, piece_len: u64, piece_base: u64, pieces: Vec<vk::Buffer>, owned: bool) -> Arc<Self> {
        let state = Mutex::new(State { commits: Commits::new(), busy: Vec::new(), gone: false });
        Arc::new(Reservation { area, piece_len, piece_base, pieces, owned, state, done: Condvar::new() })
    }

    /// The buffer that shows `at`, and the address of its first byte.
    fn piece(&self, at: u64) -> (vk::Buffer, u64) {
        let i = (at - self.piece_base) / self.piece_len;
        (self.pieces[i as usize], self.piece_base + i * self.piece_len)
    }

    /// `[from, to)`, not empty, cut where one piece ends and the next begins: (start, length).
    fn by_piece(&self, from: u64, to: u64) -> impl Iterator<Item = (u64, u64)> {
        let mut at = from;
        std::iter::from_fn(move || {
            (at < to).then(|| {
                let end = (self.piece(at).1 + self.piece_len).min(to);
                let part = (at, end - at);
                at = end;
                part
            })
        })
    }

    /// Waits until nobody changes any of `[from, to)`, and takes it.
    fn claim(&self, from: u64, to: u64) -> Result<Claim<'_>> {
        let mut s = lock(&self.state);
        while s.busy.iter().any(|&(a, b)| a < to && from < b) {
            WAITS.fetch_add(1, Ordering::Relaxed);
            s = self.done.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        if s.gone {
            return Err(err(format!("{from:#x}: released meanwhile")));
        }
        s.busy.push((from, to));
        Ok(Claim { of: self, range: (from, to) })
    }

    /// The bind that shows `len` bytes of `mem` at `at`, inside one piece.
    fn bound(&self, at: u64, len: u64, mem: vk::DeviceMemory, offset: u64) -> (vk::Buffer, vk::SparseMemoryBind) {
        let (buffer, base) = self.piece(at);
        (buffer, vk::SparseMemoryBind::default().resource_offset(at - base).size(len).memory(mem).memory_offset(offset))
    }

    /// The bind that shows the memory of record `c`, which starts at `at`.
    fn show(&self, at: u64, c: &Commit) -> (vk::Buffer, vk::SparseMemoryBind) {
        let (mem, offset) = match (&c.card, &c.ram) {
            (Some(v), _) => (v.mem, v.offset),
            (None, Some((m, offset))) => (m.mem, *offset),
            (None, None) => (vk::DeviceMemory::null(), 0),
        };
        self.bound(at, c.len, mem, offset)
    }
}

/// What a reader's table is made from.
#[derive(Default)]
struct Layout {
    res: BTreeMap<u64, Arc<Reservation>>,
    rebar: BTreeMap<u64, Rebar>,
}

/// A title window whose GPU addresses were claimed at start: sparse pieces, nothing bound until commits.
struct Window {
    base: u64,
    len: u64,
    piece_len: u64,
    pieces: Vec<vk::Buffer>,
}

impl Window {
    /// `[from, to)` cut at the pieces: (the piece, the offset in it, bytes).
    fn by_piece(&self, from: u64, to: u64) -> Vec<(vk::Buffer, u64, u64)> {
        let (mut at, mut out) = (from, Vec::new());
        while at < to {
            let (k, offset) = ((at - self.base) / self.piece_len, (at - self.base) % self.piece_len);
            let n = (self.piece_len - offset).min(to - at);
            out.push((self.pieces[k as usize], offset, n));
            at += n;
        }
        out
    }
}

/// The starts of the steps ([`FILL`]) of a window at `window` that hold `[base, base + len)`.
fn steps(window: u64, base: u64, len: u64) -> impl Iterator<Item = u64> {
    ((base - window) / FILL..(base + len - window).div_ceil(FILL)).map(move |k| window + k * FILL)
}

/// A block of zeros on the card.
struct Zeros {
    mem: vk::DeviceMemory,
    buf: vk::Buffer,
}

/// `[offset, offset + len)` of `buf` over `mem` again and again, `size` bytes of it at a time; over nothing without it.
fn empty(buf: vk::Buffer, offset: u64, len: u64, zeros: Option<(vk::DeviceMemory, u64)>) -> Vec<(vk::Buffer, vk::SparseMemoryBind)> {
    let bind = |at: u64, n: u64| vk::SparseMemoryBind::default().resource_offset(at).size(n);
    let Some((mem, size)) = zeros else { return vec![(buf, bind(offset, len))] };
    (0..len.div_ceil(size)).map(|k| (buf, bind(offset + k * size, size.min(len - k * size)).memory(mem))).collect()
}

struct Rebar {
    area: Arc<Area>,
    mem: vk::DeviceMemory,
    pieces: Vec<vk::Buffer>,
    piece_len: u64,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Bytes at the start of a [`HeapView`] that are ours: nothing of the title's lies there.
pub const OWN: u64 = 1 << 20;

/// Title descriptor heaps seen a second time, as the memory shaders take descriptors from (VK_EXT_descriptor_heap): the
/// driver wants that in an address window of its own (at the title's address the card is lost) and in memory types of
/// its own. One sparse buffer over `[base, base + len)`, in which [`TitleMemory::show`] binds the RAM pages of a heap
/// the title makes; nothing is copied. A descriptor at title address `a` is `(a - base) / its size` slots in. Its
/// first [`OWN`] bytes are host memory of ours for descriptors the layer adds.
pub struct HeapView {
    pub base: u64,
    pub len: u64,
    /// Where the card sees it.
    pub address: u64,
    buf: vk::Buffer,
    /// The memory types it takes.
    types: u32,
    own: crate::HostBuffer,
    /// What lies under the pages not shown ([`TitleMemory::fill_empty`]): empty descriptors.
    zeros: Option<crate::HostBuffer>,
    /// The pages shown: by start, their length, how many heaps lie in them, and their memory.
    shown: Mutex<BTreeMap<u64, (u64, u32, Arc<Import>)>>,
}

impl HeapView {
    fn zeros(&self) -> Option<(vk::DeviceMemory, u64)> {
        self.zeros.as_ref().map(|z| (z.memory, HEAP_ZEROS))
    }

    /// Writes `bytes` at `at` of our own part. (Reads of the card's that run now see the old or the new ones.)
    pub fn put(&self, at: u64, bytes: &[u8]) {
        assert!(at + bytes.len() as u64 <= OWN);
        // SAFETY: inside the mapped buffer.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), self.own.ptr.cast::<u8>().add(at as usize), bytes.len()) };
    }

    /// Records the write of `bytes` (whole words) at `at` of our own part: the work before it in the queue reads the old
    /// ones, all after it the new.
    ///
    /// # Safety
    /// `cb` must be a recording command buffer of the device `d`, outside a pass.
    pub unsafe fn put_in_order(&self, d: &ash::Device, cb: vk::CommandBuffer, at: u64, bytes: &[u8]) {
        use vk::{AccessFlags2 as Access, PipelineStageFlags2 as Stage};
        assert!(at + bytes.len() as u64 <= OWN);
        crate::submit::barrier(d, cb, Stage::ALL_COMMANDS, Access::MEMORY_WRITE, Stage::ALL_TRANSFER, Access::TRANSFER_WRITE);
        // SAFETY: per the caller; inside the buffer, which lives as long as the memory it shows.
        unsafe { d.cmd_update_buffer(cb, self.own.buffer, at, bytes) };
        crate::submit::barrier(d, cb, Stage::ALL_TRANSFER, Access::TRANSFER_WRITE, Stage::ALL_COMMANDS, Access::MEMORY_READ | Access::MEMORY_WRITE);
    }

    /// Binds it for the resources and the samplers of the programs `cb` runs from here on.
    ///
    /// # Safety
    /// `cb` must be a recording command buffer of the device `heap` was loaded from.
    pub unsafe fn bind(&self, heap: &crate::ffi::HeapFns, cb: vk::CommandBuffer) {
        use crate::ffi;
        let b = ffi::BindHeap { s_type: ffi::ST_BIND_HEAP, p_next: std::ptr::null(), address: self.address, size: self.len, reserved_offset: 0, reserved_size: 0 };
        // SAFETY: per the caller; the buffer lives as long as the memory it shows.
        unsafe {
            (heap.bind_resources)(cb, &b);
            (heap.bind_samplers)(cb, &b);
        }
    }

}

/// Title pages and the card memory to show in their place ([`TitleMemory::show_card`]): 64 KiB pages, in one
/// reservation. The memory is the caller's.
#[derive(Clone, Copy, Debug)]
pub struct CardPages {
    pub at: u64,
    pub len: u64,
    pub memory: vk::DeviceMemory,
    pub offset: u64,
}

#[derive(Default, Debug, Clone, Copy)]
pub struct Counters {
    pub reservations: u64,
    pub collisions: u64,
    pub committed: u64,
    pub rebar: u64,
    /// Times a thread stood still for another's work on the reservations or on the same pages.
    pub waits: u64,
    /// Calls to the driver that bind pages, the binds in them, their time, and the longest.
    pub bind_calls: u64,
    pub binds: u64,
    pub bind_us: u64,
    pub longest_bind_us: u64,
}

/// Memory the title no longer has, and what the card may still copy from. Dropped, it goes: once the card is past
/// every submission made so far ([`TitleMemory::take_old`]).
pub struct Old {
    vram: Arc<Vram>,
    records: Vec<(u64, Commit)>,
    _imports: Vec<Arc<Import>>,
}

impl Drop for Old {
    fn drop(&mut self) {
        give(&self.vram, &self.records);
    }
}

/// The card memory of `records` is free again.
fn give(vram: &Vram, records: &[(u64, Commit)]) {
    records.iter().filter_map(|(_, c)| c.card).for_each(|v| vram.give(v));
}

fn bytes(records: &[(u64, Commit)]) -> u64 {
    records.iter().map(|(_, c)| c.len).sum()
}

type Bind = (vk::Buffer, vk::SparseMemoryBind);

// Fold only the tail. Repeated mappings of the same page must remain ordered.
fn append_bind(queue: &mut Vec<Bind>, next: Bind) {
    let (buf, b) = next;
    if let Some((prev, a)) = queue.last_mut()
        && *prev == buf && a.memory == b.memory && a.flags == b.flags
        && a.resource_offset.checked_add(a.size) == Some(b.resource_offset)
        && (a.memory == vk::DeviceMemory::null() || a.memory_offset.checked_add(a.size) == Some(b.memory_offset))
        && let Some(size) = a.size.checked_add(b.size)
    {
        a.size = size;
        return;
    }
    queue.push(next);
}

fn flush_queue<E>(queue: &Mutex<Vec<Bind>>, send: impl FnMut(&[Bind]) -> std::result::Result<(), E>) -> std::result::Result<(), E> {
    flush_queue_if(queue, || true, send).map(drop)
}

/// [`flush_queue`] if `ready`, which is asked under the queue's lock: nobody takes binds out between its answer and here.
fn flush_queue_if<E>(queue: &Mutex<Vec<Bind>>, ready: impl FnOnce() -> bool, mut send: impl FnMut(&[Bind]) -> std::result::Result<(), E>) -> std::result::Result<bool, E> {
    let mut work = {
        let mut q = lock(queue);
        if !ready() {
            return Ok(false);
        }
        std::mem::take(&mut *q)
    };
    let mut done = 0;
    while done < work.len() {
        let end = done + one_call(&work[done..]);
        if let Err(e) = send(&work[done..end]) {
            work.drain(..done);
            let mut later = lock(queue);
            work.append(&mut later);
            *later = work;
            return Err(e);
        }
        done = end;
    }
    if !work.is_empty() {
        work.clear();
        let mut later = lock(queue);
        if later.is_empty() {
            *later = work;
        }
    }
    Ok(true)
}

/// How many of `binds`, from the first on, go to the driver in one call: at most [`REGIONS`], and no page twice, as the
/// binds of a call are made in no given order.
fn one_call(binds: &[(vk::Buffer, vk::SparseMemoryBind)]) -> usize {
    let most = binds.len().min(REGIONS);
    let end = |b: &vk::SparseMemoryBind| b.resource_offset + b.size;
    let meet = |(a, x): &(vk::Buffer, vk::SparseMemoryBind), (b, y): &(vk::Buffer, vk::SparseMemoryBind)| a == b && x.resource_offset < end(y) && y.resource_offset < end(x);
    (1..most).find(|&k| binds[..k].iter().any(|b| meet(b, &binds[k]))).unwrap_or(most)
}

/// How a bind stands to what lies at its addresses.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    /// Nothing does.
    New,
    /// Other memory, kept until the bind is done.
    Over,
    /// Memory about to be freed: waited for on the CPU.
    Waited,
}

pub struct TitleMemory {
    dev: Arc<Device>,
    layout: Mutex<Layout>,
    map: map::Shared,
    windows: RwLock<Vec<Window>>,
    /// Pieces of windows shown a second time ([`TitleMemory::mirror`]), and the pieces that do.
    mirrors: RwLock<HashMap<vk::Buffer, vk::Buffer>>,
    heap: std::sync::OnceLock<HeapView>,
    zeros: std::sync::OnceLock<Zeros>,
    /// [`driver_window`]: no zeros of ours are put there.
    driver_zeros: (u64, u64),
    /// Where the steps ([`FILL`]) of the claimed windows start that have the zeros.
    filled: Mutex<BTreeSet<u64>>,
    /// By title address.
    local: RwLock<BTreeMap<u64, Local>>,
    vram: Arc<Vram>,
    /// Card memory handed to title pages since the last submission, zeroed ahead of the next. (Given back before that
    /// and handed out again it is here twice, which does no harm.)
    fresh: Mutex<Vec<VramRange>>,
    /// The RAM pages the card copies from, each once: held past their decommit, until the card has made the copies.
    used: Mutex<Vec<Arc<Import>>>,
    /// Records replaced, each with the value the bind timeline reaches once other memory lies in their place.
    old: Mutex<Vec<(u64, Vec<(u64, Commit)>)>>,
    /// Binds to send with the next ones, or ahead of the next submission ([`TitleMemory::flush_binds`]).
    queued: Mutex<Vec<(vk::Buffer, vk::SparseMemoryBind)>>,
    /// A bind went over other memory: those after it wait for those before them.
    over: AtomicBool,
    /// Times binds were taken out of `queued` ([`TitleMemory::take_binds`]), counted under its lock, and times such binds
    /// went to the driver, counted with the card's queue held: the same while none is on its way.
    taken: AtomicU64,
    sent: AtomicU64,
    fence: Mutex<vk::Fence>,
    counters: Mutex<Counters>,
}

unsafe impl Send for TitleMemory {}
unsafe impl Sync for TitleMemory {}

/// The bind timeline, one for the process's device (kept to the end): every bind signals it.
static BINDS: std::sync::OnceLock<crate::submit::Timeline> = std::sync::OnceLock::new();
/// [`Counters::waits`].
static WAITS: AtomicU64 = AtomicU64::new(0);
/// The last value a bind signals (0: none yet).
static BOUND: AtomicU64 = AtomicU64::new(0);

/// Called ahead of a bind sent at once: returns when all the work made before it is with the driver.
static AHEAD: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// From here on `f` is called ahead of every bind that is sent at once and may meet another at its pages: for a front end
/// that sends work, and the binds it took ([`TitleMemory::take_binds`]), from a thread of its own.
pub fn ahead_of_binds(f: fn()) {
    let _ = AHEAD.set(f);
}

fn bind_timeline(dev: &Arc<Device>) -> Result<&'static crate::submit::Timeline> {
    if let Some(t) = BINDS.get() {
        return Ok(t);
    }
    let t = crate::submit::Timeline::new(dev, 0)?;
    Ok(BINDS.get_or_init(|| t))
}

/// The wait a submission on the card carries so it runs after every page bind queued so far; `None` where all of them are
/// done. (Windows is handed each wait, one already over too.)
pub fn bound_wait() -> Option<vk::SemaphoreSubmitInfo<'static>> {
    let v = BOUND.load(Ordering::Acquire);
    let t = BINDS.get()?;
    (v > t.completed()).then(|| vk::SemaphoreSubmitInfo::default().semaphore(t.sem).value(v).stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS))
}

/// The end of the work handed over last to each of the card's queues: a page change waits for it, if set
/// ([`change_pages_behind`]).
static BEHIND: Mutex<[Option<(vk::Semaphore, u64)>; 2]> = Mutex::new([None; 2]);

/// The page changes sent from here on wait until the card has passed `value` of `sem`, which must be signalled by work
/// the driver has already, on the queue `card` ([`Device::card_queue`]).
pub fn change_pages_behind(card: usize, sem: vk::Semaphore, value: u64) {
    lock(&BEHIND)[card] = Some((sem, value));
}

/// Held while work is handed over, from the look at [`bound_wait`] until [`change_pages_behind`] names its end, and while
/// page changes are: a change sent in between would neither be waited for by that work nor wait for it. Taken ahead of the
/// card's queue.
static ORDER: Mutex<()> = Mutex::new(());

/// No page changes go to the driver while this is held: for the one who hands over work.
pub fn no_page_changes() -> std::sync::MutexGuard<'static, ()> {
    lock(&ORDER)
}

/// One page change as it went to the driver: the address, the bytes, and the memory shown there (0: none).
pub type Changed = (u64, u64, u64);

/// The last calls that changed pages, for a trail: when, the value signalled, and the changes.
static RECENT: Mutex<std::collections::VecDeque<(std::time::Instant, u64, Vec<Changed>)>> = Mutex::new(std::collections::VecDeque::new());
static KEEP_RECENT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// From here on the last page changes are kept ([`recent_binds`]).
pub fn keep_binds() {
    KEEP_RECENT.store(true, Ordering::Relaxed);
}

/// The page changes sent last, oldest first.
pub fn recent_binds() -> Vec<(std::time::Instant, u64, Vec<Changed>)> {
    lock(&RECENT).iter().cloned().collect()
}

/// Of the kept page changes those within `near` bytes of `at`, and the last `last` of all: one line each, newest first.
pub fn binds_near(at: u64, near: u64, last: usize) -> Vec<String> {
    near_lines(&recent_binds(), at, near, last, std::time::Instant::now())
}

fn near_lines(kept: &[(std::time::Instant, u64, Vec<Changed>)], at: u64, near: u64, last: usize, now: std::time::Instant) -> Vec<String> {
    let line = |what: &str, when: &std::time::Instant, value: u64, &(a, len, memory): &Changed| {
        let holds = if (a..a + len).contains(&at) { " <- the address" } else { "" };
        format!("{what} {:.1} ms ago, change {value}: {a:#x}+{len:#x} shows {memory:#x}{holds}", now.saturating_duration_since(*when).as_secs_f64() * 1e3)
    };
    let all = || kept.iter().rev().flat_map(|(when, value, changes)| changes.iter().map(move |c| (when, *value, c)));
    let close = all().filter(|(_, _, c)| at < c.0.saturating_add(c.1).saturating_add(near) && at.saturating_add(near) >= c.0);
    close.take(40).map(|(w, v, c)| line("near it", w, v, c)).chain(all().take(last).map(|(w, v, c)| line("last", w, v, c))).collect()
}

/// The last value of the bind timeline the card has passed.
pub fn bound_done() -> u64 {
    BINDS.get().map_or(0, |t| t.completed())
}

fn err(s: impl Into<String>) -> Error {
    Error::Mem(s.into())
}

/// Addresses nothing is mapped at while this lives (as far as they were free).
struct Barred(*mut c_void);

impl Barred {
    fn new(at: u64, len: u64) -> Barred {
        use windows_sys::Win32::System::Memory::{MEM_RESERVE, PAGE_NOACCESS, VirtualAlloc};
        // SAFETY: a new reservation of free addresses, or none.
        Barred(unsafe { VirtualAlloc(at as *const c_void, len as usize, MEM_RESERVE, PAGE_NOACCESS) })
    }
}

impl Drop for Barred {
    fn drop(&mut self) {
        use windows_sys::Win32::System::Memory::{MEM_RELEASE, VirtualFree};
        if !self.0.is_null() {
            // SAFETY: this one's own reservation, which nobody was given.
            unsafe { VirtualFree(self.0, 0, MEM_RELEASE) };
        }
    }
}

impl TitleMemory {
    pub fn new(dev: &Arc<Device>) -> Result<Arc<TitleMemory>> {
        let fence = unsafe { dev.raw.create_fence(&vk::FenceCreateInfo::default(), None)? };
        Ok(Arc::new(TitleMemory {
            dev: dev.clone(),
            layout: Mutex::default(),
            map: map::Shared::default(),
            windows: RwLock::new(Vec::new()),
            mirrors: RwLock::default(),
            heap: std::sync::OnceLock::new(),
            zeros: std::sync::OnceLock::new(),
            driver_zeros: driver_window(dev),
            filled: Mutex::default(),
            local: RwLock::default(),
            vram: Vram::new(dev),
            fresh: Mutex::default(),
            used: Mutex::default(),
            old: Mutex::default(),
            queued: Mutex::default(),
            over: AtomicBool::new(false),
            taken: AtomicU64::new(0),
            sent: AtomicU64::new(0),
            fence: Mutex::new(fence),
            counters: Mutex::default(),
        }))
    }

    /// The reservations. (Counted where it is waited for: nothing that takes long is done under it.)
    fn layout(&self) -> MutexGuard<'_, Layout> {
        match self.layout.try_lock() {
            Ok(l) => l,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) => {
                WAITS.fetch_add(1, Ordering::Relaxed);
                lock(&self.layout)
            }
        }
    }

    /// Readers see `l` from now on.
    fn publish(&self, l: &Layout) {
        let mut pieces = Vec::new();
        for r in l.res.values() {
            for (from, n) in r.by_piece(r.area.base, r.area.end()) {
                let (buffer, base) = r.piece(from);
                pieces.push(Piece { from, to: from + n, buffer, base, area: r.area.clone(), stays: !r.owned });
            }
        }
        for r in l.rebar.values() {
            for (k, &buffer) in r.pieces.iter().enumerate() {
                let from = r.area.base + k as u64 * r.piece_len;
                pieces.push(Piece { from, to: (from + r.piece_len).min(r.area.end()), buffer, base: from, area: r.area.clone(), stays: true });
            }
        }
        self.map.publish(pieces);
    }

    /// The reservation that holds all of `[at, at + len)`.
    fn reservation(&self, at: u64, len: u64) -> Result<Arc<Reservation>> {
        let l = self.layout();
        let r = l.res.range(..=at).next_back().map(|(_, r)| r).filter(|r| len <= r.area.end().saturating_sub(at));
        r.cloned().ok_or_else(|| err(format!("{at:#x}+{len:#x}: no reservation")))
    }

    /// From now on the pages of the heap view, and those of claimed windows where anything was ever reserved
    /// ([`TitleMemory::back_empty`]), that hold nothing of the title's show zeros of ours.
    /// A page with nothing bound reads as zeros too, but only to vector loads: a scalar load there loses the card, and
    /// which kind of load the driver makes is not ours to say. What a stray store leaves there stays, in every such page.
    /// Called before [`TitleMemory::claim`].
    pub fn fill_empty(&self) -> Result<()> {
        if !self.dev.caps.sparse_aliased {
            return Err(err("memory cannot lie under more than one page here"));
        }
        let d = &self.dev.raw;
        let (mem, buf) = vram::block(&self.dev, vram::zeros())?;
        // SAFETY: a recording command buffer over a buffer kept to the end; the fill is waited for.
        let zeros = unsafe {
            let once = crate::submit::Submitter::new(&self.dev)?;
            let c = once.begin()?;
            d.cmd_fill_buffer(c.cb, buf, 0, vram::zeros(), 0);
            once.submit_wait(c)?;
            Zeros { mem, buf }
        };
        self.zeros.set(zeros).map_err(|_| err("filled twice"))
    }

    fn zeros(&self) -> Option<(vk::DeviceMemory, u64)> {
        self.zeros.get().map(|z| (z.mem, vram::zeros()))
    }

    /// The zeros under the empty pages, to look at or to put back (tests).
    pub fn zeros_buffer(&self) -> Option<vk::Buffer> {
        self.zeros.get().map(|z| z.buf)
    }

    /// VRAM blocks taken from the driver for VRAM and split placements: (bytes taken, bytes handed out).
    pub fn vram_blocks(&self) -> (u64, u64) {
        self.vram.bytes()
    }

    /// Bytes of addresses that show card memory by the title's physical page, and the bytes of that memory.
    pub fn vram_shared(&self) -> (u64, u64) {
        self.vram.shared()
    }

    pub fn counters(&self) -> Counters {
        Counters { waits: WAITS.load(Ordering::Relaxed), ..*lock(&self.counters) }
    }

    /// A sparse buffer at GPU address `at` (capture replay); `host`: takes imported host memory.
    fn sparse_at(&self, at: u64, len: u64, host: bool) -> Result<vk::Buffer> {
        let d = &self.dev.raw;
        let mut cap = vk::BufferOpaqueCaptureAddressCreateInfo::default().opaque_capture_address(at);
        let mut ext = vk::ExternalMemoryBufferCreateInfo::default().handle_types(vk::ExternalMemoryHandleTypeFlags::HOST_ALLOCATION_EXT);
        // (Vertices and indices are read in place by the builds.)
        let trees = if self.dev.caps.position_fetch { vk::BufferUsageFlags::ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR } else { vk::BufferUsageFlags::empty() };
        let mut ci = vk::BufferCreateInfo::default()
            .size(len)
            .usage(USAGE | trees)
            .shared()
            // (Residency: a page nothing is bound to may be read, and holds zeros here, instead of losing the card.)
            .flags(vk::BufferCreateFlags::DEVICE_ADDRESS_CAPTURE_REPLAY | self.sparse())
            .push_next(&mut cap);
        if host {
            ci = ci.push_next(&mut ext);
        }
        // One capture-replay creation at a time: two threads creating at once was seen refused (I: a driver race).
        static CREATE: Mutex<()> = Mutex::new(());
        let _one = CREATE.lock().unwrap();
        let b = unsafe { d.create_buffer(&ci, None) }.map_err(|e| err(format!("GPU VA {at:#x}+{len:#x} refused: {e}")))?;
        let got = self.dev.buffer_address(b);
        if got != at {
            unsafe { d.destroy_buffer(b, None) };
            return Err(err(format!("GPU VA {at:#x} asked, {got:#x} given")));
        }
        Ok(b)
    }

    fn sparse(&self) -> vk::BufferCreateFlags {
        let aliased = if self.zeros.get().is_some() { vk::BufferCreateFlags::SPARSE_ALIASED } else { vk::BufferCreateFlags::empty() };
        vk::BufferCreateFlags::SPARSE_BINDING | vk::BufferCreateFlags::SPARSE_RESIDENCY | aliased
    }

    /// The wait a submission carries so it runs after every bind made so far (binds of new pages do not wait on the
    /// CPU: a bind queued behind the card's work held the title's allocator for as long as that work ran).
    pub fn bound(&self) -> Option<vk::SemaphoreSubmitInfo<'static>> {
        bound_wait()
    }

    /// Queues `binds` on the graphics queue, signalling the bind timeline; the value it reaches once they are done.
    fn bind(&self, binds: &[(vk::Buffer, vk::SparseMemoryBind)], order: Order) -> Result<u64> {
        if binds.is_empty() {
            return Ok(BOUND.load(Ordering::Acquire));
        }
        if order == Order::Over {
            self.over.store(true, Ordering::Release);
        }
        let ahead = || AHEAD.get().filter(|_| order != Order::New || self.over.load(Ordering::Acquire));
        if let Some(f) = ahead() {
            f();
        }
        // (Taken by those alone who wait: a bind of new pages does not stand behind another thread's wait.)
        let fence = (order == Order::Waited).then(|| lock(&self.fence));
        let signal = fence.as_deref().copied().unwrap_or_default();
        let value = {
            let mut alone = lock(&ORDER);
            let mut q = self.dev.gfx.raw.lock().unwrap();
            // (Older ones may have been taken since the call above: neither these nor those still queued may go ahead of
            // them. So many times at most: a sender that gave up sends none.)
            let mut tries = 0;
            while !flush_queue_if(&self.queued, || !self.on_their_way(), |part| self.send(*q, part, true, vk::Fence::null()).map(drop))? {
                let f = ahead().filter(|_| tries < 64);
                let Some(f) = f else {
                    tracing::error!(tries, "lgx mem: older page changes were taken and never sent; newer ones go ahead of them");
                    self.send_queued(*q)?;
                    break;
                };
                tries += 1;
                drop(q);
                drop(alone);
                f();
                alone = lock(&ORDER);
                q = self.dev.gfx.raw.lock().unwrap();
            }
            if order == Order::Over {
                self.send_parts(*q, binds)?
            } else {
                // (New pages too: the points of the calls must be signalled in their order.)
                self.send(*q, binds, true, signal)?
            }
        };
        if let Some(fence) = fence {
            // SAFETY: our fence, signalled by the call above.
            unsafe {
                self.dev.raw.wait_for_fences(&[*fence], true, u64::MAX)?;
                self.dev.raw.reset_fences(&[*fence])?;
            }
        }
        Ok(value)
    }

    /// Sends the queued binds, with the card's queue held. They stay queued if the driver refuses.
    fn send_queued(&self, q: vk::Queue) -> Result<()> {
        flush_queue(&self.queued, |part| self.send(q, part, true, vk::Fence::null()).map(drop))
    }

    /// Sends `binds` in as many calls as it takes ([`one_call`]), each behind the one before.
    fn send_parts(&self, q: vk::Queue, mut binds: &[(vk::Buffer, vk::SparseMemoryBind)]) -> Result<u64> {
        let mut value = 0;
        while !binds.is_empty() {
            let (now, rest) = binds.split_at(one_call(binds));
            value = self.send(q, now, true, vk::Fence::null())?;
            binds = rest;
        }
        Ok(value)
    }

    /// Sends the binds [`TitleMemory::show_card`] and [`TitleMemory::show_ram`] queued, at most [`REGIONS`] a call.
    /// Called ahead of every submission, which then waits for them ([`bound_wait`]).
    pub fn flush_binds(&self) -> Result<()> {
        // (Not whether any wait now: another thread may have taken them and be sending them. Behind the card's queue they
        // are sent, and `bound_wait` tells of them. None was ever queued without `over`.)
        if !self.over.load(Ordering::Acquire) {
            return Ok(());
        }
        let _order = lock(&ORDER);
        let q = self.dev.gfx.raw.lock().unwrap();
        self.send_queued(*q)
    }

    /// The queued binds, for the caller to send in their place among its submissions ([`TitleMemory::send_binds`]).
    pub fn take_binds(&self) -> Vec<(vk::Buffer, vk::SparseMemoryBind)> {
        if !self.over.load(Ordering::Acquire) {
            return Vec::new();
        }
        let mut queued = lock(&self.queued);
        if !queued.is_empty() {
            self.taken.fetch_add(1, Ordering::AcqRel);
        }
        std::mem::take(&mut *queued)
    }

    /// Whether binds were taken that the driver does not have yet.
    fn on_their_way(&self) -> bool {
        self.taken.load(Ordering::Acquire) != self.sent.load(Ordering::Acquire)
    }

    /// Sends binds of [`TitleMemory::take_binds`]; the next submission carries [`bound_wait`].
    pub fn send_binds(&self, binds: &[(vk::Buffer, vk::SparseMemoryBind)]) -> Result<()> {
        if binds.is_empty() {
            return Ok(());
        }
        let order = lock(&ORDER);
        let q = self.dev.gfx.raw.lock().unwrap();
        let sent = self.send_parts(*q, binds).map(drop);
        drop(q);
        drop(order);
        // (Refused ones as well: nobody is to wait for them.)
        self.sent.fetch_add(1, Ordering::AcqRel);
        sent
    }

    /// Tests: `n` page changes in one call, as [`TitleMemory::send_binds`] makes them, of pages nothing ever reads: they
    /// show card memory and RAM in turn. What the card does wrong with changes beside running work shows sooner.
    pub fn storm(&self, n: u32) -> Result<()> {
        const PAGES: u64 = 256;
        type Two = (vk::Buffer, crate::HostBuffer, crate::HostBuffer);
        static STORM: std::sync::OnceLock<Option<Two>> = std::sync::OnceLock::new();
        static TURN: AtomicU64 = AtomicU64::new(0);
        let make = || -> Result<Two> {
            let usage = vk::BufferUsageFlags::STORAGE_BUFFER;
            let mut ext = vk::ExternalMemoryBufferCreateInfo::default().handle_types(vk::ExternalMemoryHandleTypeFlags::HOST_ALLOCATION_EXT);
            let ci = vk::BufferCreateInfo::default().size(PAGES * PAGE).usage(usage | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS).flags(self.sparse()).shared().push_next(&mut ext);
            // SAFETY: a plain creation on a live device; kept to the end.
            let buf = unsafe { self.dev.raw.create_buffer(&ci, None)? };
            Ok((buf, crate::HostBuffer::new(&self.dev, PAGES * PAGE, usage, true)?, crate::HostBuffer::new(&self.dev, PAGES * PAGE, usage, false)?))
        };
        let Some((buf, card, ram)) = STORM.get_or_init(|| make().map_err(|e| tracing::error!(error = %e, "lgx mem: no pages for the storm")).ok()) else { return Ok(()) };
        let from = TURN.fetch_add(u64::from(n), Ordering::Relaxed);
        let one = |k: u64| {
            let (page, memory) = (k % PAGES * PAGE, if k / PAGES % 2 == 0 { card.memory } else { ram.memory });
            (*buf, vk::SparseMemoryBind::default().resource_offset(page).size(PAGE).memory(memory).memory_offset(page))
        };
        let binds: Vec<_> = (from..from + u64::from(n)).map(one).collect();
        let _order = lock(&ORDER);
        let q = self.dev.gfx.raw.lock().unwrap();
        self.send_parts(*q, &binds).map(drop)
    }

    fn queue(&self, binds: impl IntoIterator<Item = Bind>) {
        // (Told first: a bind made from here on must come after these.)
        self.over.store(true, Ordering::Release);
        let mut queue = lock(&self.queued);
        for bind in binds {
            append_bind(&mut queue, bind);
        }
    }

    /// The card sees `pages` in place of the title's RAM from the next submission on; the RAM stays committed below.
    /// Only queues. They must be committed, in a reservation that shows RAM ([`Placement::Host`]); those of `pages`
    /// before one that is refused are shown.
    ///
    /// The bind is ordered before the submissions after it and not behind those before it: work already on the card
    /// may see the pages either way. So if any of it reads them, the memory must hold their bytes by now. If none does
    /// (pages the title has just filled), a copy recorded into the next prologue is in time.
    pub fn show_card(&self, pages: &[CardPages]) -> Result<()> {
        for p in pages {
            let (at, to) = (p.at, p.at + p.len);
            let r = self.reservation(at, p.len)?;
            if p.len == 0 || (at | p.len | p.offset) & (PAGE - 1) != 0 || r.area.placement != Some(Placement::Host) {
                return Err(err(format!("show {at:#x}+{:#x} from card memory: not whole pages of RAM in place", p.len)));
            }
            let _claim = r.claim(at, to)?;
            if !lock(&r.state).commits.hold(at, to) {
                return Err(err(format!("show {at:#x}+{:#x} from card memory: not committed", p.len)));
            }
            self.queue(r.by_piece(at, to).map(|(s, n)| r.bound(s, n, p.memory, p.offset + (s - at))));
            r.area.set_moved(at, to, true);
        }
        Ok(())
    }

    /// The card sees the title's RAM in `ranges` (start, length; 64 KiB pages) again from the next submission on, where
    /// it is committed. Only queues, and ordered as [`TitleMemory::show_card`]: the RAM must hold the bytes, and the
    /// card memory may be used again once the card is past a submission made after the next [`TitleMemory::flush_binds`].
    pub fn show_ram(&self, ranges: &[(u64, u64)]) -> Result<()> {
        for &(at, len) in ranges {
            let r = self.reservation(at, len)?;
            if len == 0 || (at | len) & (PAGE - 1) != 0 || r.area.placement != Some(Placement::Host) {
                return Err(err(format!("show {at:#x}+{len:#x} from RAM: not whole pages of RAM in place")));
            }
            let _claim = r.claim(at, at + len)?;
            let binds = {
                let s = lock(&r.state);
                let ram = s.commits.within(at, at + len).filter_map(|(start, c, from, to)| c.ram.as_ref().map(|(m, o)| r.bound(from, to - from, m.mem, o + (from - start))));
                ram.collect::<Vec<_>>()
            };
            self.queue(binds);
            r.area.set_moved(at, at + len, false);
        }
        Ok(())
    }

    /// Whether the page of `at` shows card memory in place of the title's RAM ([`TitleMemory::show_card`]). It does not
    /// any more once the title has other pages there, or none: the caller's copy is of no use then. No lock.
    pub fn on_card(&self, at: u64) -> bool {
        self.map.read().at(at).is_some_and(|p| p.area.is_moved(at))
    }

    /// The title's RAM at `at` to copy from, whatever the card sees there: a buffer, the offset, and the bytes left.
    /// `None` where no RAM is committed. The buffer lives as long as the pages are committed, and past that until the
    /// card has made the copies recorded by then.
    pub fn title_source(&self, at: u64) -> Option<(vk::Buffer, u64, u64)> {
        let r = self.reservation(at, 1).ok()?;
        let (ram, offset, left) = {
            let s = lock(&r.state);
            let (start, c, ..) = s.commits.within(at, at + 1).next()?;
            let (ram, offset) = c.ram.as_ref()?;
            (ram.clone(), offset + (at - start), start + c.len - at)
        };
        let buffer = ram.buffer()?;
        self.use_import(ram);
        Some((buffer, offset, left))
    }

    /// Work about to be sent copies from `ram`.
    fn use_import(&self, ram: Arc<Import>) {
        if !ram.used.swap(true, Ordering::AcqRel) {
            lock(&self.used).push(ram);
        }
    }

    /// One call to the driver, with the card's queue held (values are signalled in queue order). `after`: the card
    /// makes these binds once those before them are done; it may take them out of order else.
    fn send(&self, q: vk::Queue, binds: &[(vk::Buffer, vk::SparseMemoryBind)], after: bool, fence: vk::Fence) -> Result<u64> {
        // (What is shown twice changes in both places at once.)
        let both: Vec<Bind> = {
            let mirrors = self.mirrors.read().unwrap();
            binds.iter().flat_map(|&(buf, b)| [Some((buf, b)), mirrors.get(&buf).map(|&m| (m, b))]).flatten().collect()
        };
        let bbi: Vec<_> = both.iter().map(|(buf, b)| vk::SparseBufferMemoryBindInfo::default().buffer(*buf).binds(std::slice::from_ref(b))).collect();
        let t = bind_timeline(&self.dev)?;
        let before = BOUND.load(Ordering::Acquire);
        let work = if after { *lock(&BEHIND) } else { [None; 2] };
        let (wait_for, wait_values): (Vec<_>, Vec<_>) = (after && before > 0).then_some((t.sem, before)).into_iter().chain(work.into_iter().flatten()).unzip();
        let v = [t.reserve()];
        let sems = [t.sem];
        let mut tl = vk::TimelineSemaphoreSubmitInfo::default().wait_semaphore_values(&wait_values).signal_semaphore_values(&v);
        let info = vk::BindSparseInfo::default().buffer_binds(&bbi).wait_semaphores(&wait_for).signal_semaphores(&sems).push_next(&mut tl);
        let asked = std::time::Instant::now();
        // SAFETY: live buffers, memory and semaphore; the caller holds the queue.
        unsafe { self.dev.raw.queue_bind_sparse(q, &[info], fence)? };
        BOUND.store(v[0], Ordering::Release);
        let us = asked.elapsed().as_micros() as u64;
        if KEEP_RECENT.load(Ordering::Relaxed) {
            use ash::vk::Handle;
            let of = |(buf, b): &Bind| (self.dev.buffer_address(*buf) + b.resource_offset, b.size, b.memory.as_raw());
            let mut recent = lock(&RECENT);
            recent.push_back((asked, v[0], binds.iter().map(of).collect()));
            if recent.len() > 1024 {
                recent.pop_front();
            }
        }
        let mut k = lock(&self.counters);
        k.bind_calls += 1;
        k.binds += both.len() as u64;
        k.bind_us += us;
        k.longest_bind_us = k.longest_bind_us.max(us);
        drop(k);
        Ok(v[0])
    }

    /// Claims the GPU addresses of the title window `[base, base + len)` (64 KiB pages) before the driver can use
    /// them; later reservations inside it take its pieces. Pieces accept imported host memory and VRAM alike (V).
    pub fn claim(&self, base: u64, len: u64) -> Result<()> {
        if !base.is_multiple_of(PAGE) || !len.is_multiple_of(PAGE) || len == 0 {
            return Err(err(format!("claim {base:#x}+{len:#x}: not in 64 KiB pages")));
        }
        let piece_len = self.dev.caps.max_buffer_size.min(1 << 31) & !(PAGE - 1);
        let mut pieces = Vec::new();
        let mut at = base;
        while at < base + len {
            let n = piece_len.min(base + len - at);
            match self.sparse_at(at, n, true) {
                Ok(b) => pieces.push(b),
                Err(e) => {
                    for b in pieces {
                        unsafe { self.dev.raw.destroy_buffer(b, None) };
                    }
                    self.counters.lock().unwrap().collisions += 1;
                    return Err(e);
                }
            }
            at += n;
        }
        self.windows.write().unwrap().push(Window { base, len, piece_len, pieces });
        Ok(())
    }

    /// Claims `[to, to + len)` as well, and shows there what the claimed window `[base, base + len)` shows, from now on: called
    /// before anything is bound in it.
    pub fn mirror(&self, base: u64, len: u64, to: u64) -> Result<()> {
        let of = |at: u64| self.windows.read().unwrap().iter().find(|w| (w.base, w.len) == (at, len)).map(|w| w.pieces.clone());
        let from = of(base).ok_or_else(|| err(format!("mirror {base:#x}+{len:#x}: not a window")))?;
        self.claim(to, len)?;
        let shown = of(to).expect("just claimed");
        self.mirrors.write().unwrap().extend(from.into_iter().zip(shown));
        Ok(())
    }

    /// Shows the first 4 GiB a second time, `high` times 4 GiB further up: the claimed window `g` in them as it is, zeros
    /// elsewhere and for a little before them (loads take offsets below 0 too). Before anything is bound in `g`.
    pub fn show_low(&self, g: &std::ops::Range<u64>, high: u8) -> Result<()> {
        let at = u64::from(high) << 32;
        for (from, to) in [(at - FILL, at + g.start), (at + g.end, at + (1 << 32))] {
            if from < to {
                self.claim(from, to - from)?;
                self.back_empty(from, to - from)?;
            }
        }
        self.mirror(g.start, g.end - g.start, at + g.start)
    }

    /// Whether the driver has zeros under all of `[base, base + len)` that holds nothing else ([`driver_window`]).
    fn driver_has_zeros(&self, base: u64, len: u64) -> bool {
        self.driver_zeros.0 <= base && base + len <= self.driver_zeros.1
    }

    /// Puts the zeros ([`TitleMemory::fill_empty`]) under the steps of a claimed window that hold `[base, base + len)`,
    /// where they are not yet; they stay when the reservation goes. For ranges not reserved yet: it would take the
    /// title's pages away. Binds made later, and submissions, come after it. [`TitleMemory::reserve`] does it too; a
    /// caller with a lock that the card's work needs calls it before.
    pub fn back_empty(&self, base: u64, len: u64) -> Result<()> {
        let Some(zeros) = self.zeros().filter(|_| !self.driver_has_zeros(base, len)) else { return Ok(()) };
        let windows = self.windows.read().unwrap();
        let Some(w) = windows.iter().find(|w| base >= w.base && base + len <= w.base + w.len) else { return Ok(()) };
        // (Held across the bind: who finds a step filled may bind over it.)
        let mut filled = lock(&self.filled);
        let new: Vec<u64> = steps(w.base, base, len).filter(|s| !filled.contains(s)).collect();
        if new.is_empty() {
            return Ok(());
        }
        let binds: Vec<_> = new.iter().flat_map(|&s| w.by_piece(s, (s + FILL).min(w.base + w.len))).flat_map(|(b, at, n)| empty(b, at, n, Some(zeros))).collect();
        self.bind(&binds, Order::New)?;
        filled.extend(new);
        Ok(())
    }

    /// [`TitleMemory::back_empty`] for all that is claimed of `[from, to)`: the gaps between reservations too.
    pub fn back_below(&self, from: u64, to: u64) -> Result<()> {
        let parts: Vec<(u64, u64)> = self.windows.read().unwrap().iter().map(|w| (w.base.max(from), (w.base + w.len).min(to))).filter(|(s, e)| s < e).collect();
        parts.into_iter().try_for_each(|(s, e)| self.back_empty(s, e - s))
    }

    /// [`TitleMemory::back_empty`] for a range about to be reserved: at once, or, of a wide one, step by step with its
    /// commits. (An address in a step where nothing was ever committed was never one of the title's.)
    pub fn back_reserved(&self, base: u64, len: u64) -> Result<()> {
        if len >= WIDE { Ok(()) } else { self.back_empty(base, len) }
    }

    /// Makes the [`HeapView`] over `[base, base + len)`, once.
    pub fn view_as_heap(&self, base: u64, len: u64) -> Result<&HeapView> {
        if !base.is_multiple_of(PAGE) || !len.is_multiple_of(PAGE) || len <= OWN {
            return Err(err(format!("heap view {base:#x}+{len:#x}: not in 64 KiB pages")));
        }
        let d = &self.dev.raw;
        let mut ext = vk::ExternalMemoryBufferCreateInfo::default().handle_types(vk::ExternalMemoryHandleTypeFlags::HOST_ALLOCATION_EXT);
        let usage = match &self.dev.buffer_route {
            Some(_) => vk::BufferUsageFlags::RESOURCE_DESCRIPTOR_BUFFER_EXT | vk::BufferUsageFlags::SAMPLER_DESCRIPTOR_BUFFER_EXT,
            None => vk::BufferUsageFlags::from_raw(crate::ffi::USAGE_DESCRIPTOR_HEAP),
        };
        let ci = vk::BufferCreateInfo::default().size(len).usage(usage | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS).flags(self.sparse()).shared().push_next(&mut ext);
        // SAFETY: a plain creation on a live device; the buffer is kept to the end.
        let (buf, types) = unsafe {
            let buf = d.create_buffer(&ci, None)?;
            (buf, d.get_buffer_memory_requirements(buf).memory_type_bits)
        };
        // (Descriptors the card reads all the time: in its own memory, where the view takes that. The CPU only writes there.)
        let mut own = crate::HostBuffer::new_among(&self.dev, OWN, usage, true, types)?;
        if !own.on_card() {
            tracing::warn!(types, "lgx mem: the layer's own descriptors are in RAM (the card reads them over the bus)");
        }
        own.bytes_mut().fill(0);
        let zeros = match self.zeros.get() {
            Some(_) => {
                let mut z = crate::HostBuffer::new(&self.dev, HEAP_ZEROS, usage, false)?;
                z.bytes_mut().fill(0);
                Some(z)
            }
            None => None,
        };
        let mut binds = vec![(buf, vk::SparseMemoryBind::default().size(OWN).memory(own.memory))];
        if let Some(z) = &zeros {
            binds.extend(empty(buf, OWN, len - OWN, Some((z.memory, HEAP_ZEROS))));
        }
        self.bind(&binds, Order::New)?;
        let address = self.dev.buffer_address(buf);
        self.heap.set(HeapView { base, len, address, buf, types, own, zeros, shown: Mutex::new(BTreeMap::new()) }).map_err(|_| err("a second heap view"))?;
        Ok(self.heap.get().expect("just set"))
    }

    /// Whether the layer's own descriptors at the start of the heap view are card memory.
    pub fn own_descriptors_on_card(&self) -> bool {
        self.heap.get().is_some_and(|v| v.own.on_card())
    }

    /// Shows the committed title pages that hold `[at, at + len)` in the heap view, until [`TitleMemory::hide`].
    /// The card's submissions wait for it ([`bound_wait`]).
    pub fn show(&self, at: u64, len: u64) -> Result<()> {
        let v = self.heap.get().ok_or_else(|| err("no heap view"))?;
        let (from, to) = (at & !(PAGE - 1), (at + len.max(1)).next_multiple_of(PAGE));
        if from < v.base + OWN || to > v.base + v.len {
            return Err(err(format!("{at:#x}+{len:#x} is outside the heap view")));
        }
        let mut shown = v.shown.lock().unwrap();
        // Pages another heap has shown already (two small heaps in one page) stay; the rest is imported in runs.
        let mut cur = from;
        while cur < to {
            if let Some((&s, e)) = shown.range_mut(..=cur).next_back()
                && s + e.0 > cur
            {
                e.1 += 1;
                cur = s + e.0;
                continue;
            }
            let end = shown.range(cur..to).next().map_or(to, |(&s, _)| s);
            for (at, n, local) in self.parts(cur, end - cur) {
                let (m, offset) = match local {
                    Some(l) => l,
                    None => (self.import_of(at, n, v.types)?, 0),
                };
                self.bind(&[(v.buf, vk::SparseMemoryBind::default().resource_offset(at - v.base).size(n).memory(m.mem).memory_offset(offset))], Order::New)?;
                shown.insert(at, (n, 1, m));
            }
            cur = end;
        }
        Ok(())
    }

    /// Undoes [`TitleMemory::show`] with the same range, before its pages go; the card no longer uses them.
    pub fn hide(&self, at: u64, len: u64) -> Result<()> {
        let Some(v) = self.heap.get() else { return Ok(()) };
        let (from, to) = (at & !(PAGE - 1), (at + len.max(1)).next_multiple_of(PAGE));
        let mut shown = v.shown.lock().unwrap();
        let first = shown.range(..=from).next_back().filter(|(s, e)| *s + e.0 > from).map_or(from, |(s, _)| *s);
        let starts: Vec<u64> = shown.range(first..to).map(|(s, _)| *s).collect();
        for s in starts {
            let e = shown.get_mut(&s).expect("listed above");
            e.1 -= 1;
            if e.1 > 0 {
                continue;
            }
            let (n, _, m) = shown.remove(&s).expect("listed above");
            self.bind(&empty(v.buf, s - v.base, n, v.zeros()), Order::Waited)?;
            // (Unbound, and the card is done with it, per the caller.)
            drop(m);
        }
        Ok(())
    }

    pub fn heap(&self) -> Option<&HeapView> {
        self.heap.get()
    }

    /// The claimed window holding `[base, base + len)`: its piece length, the first piece's address and the pieces.
    fn claimed(&self, base: u64, len: u64) -> Option<(u64, u64, Vec<vk::Buffer>)> {
        let w = self.windows.read().unwrap();
        let w = w.iter().find(|w| base >= w.base && base + len <= w.base + w.len)?;
        let (first, last) = ((base - w.base) / w.piece_len, (base + len - 1 - w.base) / w.piece_len);
        Some((w.piece_len, w.base + first * w.piece_len, w.pieces[first as usize..=last as usize].to_vec()))
    }

    /// The buffer that shows `at` in a claimed window, reserved or not, and the offset in it.
    pub fn window_at(&self, at: u64) -> Option<(vk::Buffer, u64)> {
        let (_, base, pieces) = self.claimed(at, 1)?;
        Some((pieces[0], at - base))
    }

    /// Reserves the card's view of `[base, base + len)` at the same GPU addresses. `base` and `len` in 64 KiB pages.
    /// A base that collides with the driver's own GPU VA is refused (counted in `collisions`).
    pub fn reserve(&self, base: u64, len: u64, placement: Placement) -> Result<()> {
        if !base.is_multiple_of(PAGE) || !len.is_multiple_of(PAGE) || len == 0 {
            return Err(err(format!("reserve {base:#x}+{len:#x}: not in 64 KiB pages")));
        }
        let area = Area::new(base, len, Some(placement));
        if let Some((piece_len, piece_base, pieces)) = self.claimed(base, len) {
            self.back_reserved(base, len)?;
            return self.add(Reservation::new(area, piece_len, piece_base, pieces, false));
        }
        let piece_len = self.dev.caps.max_buffer_size.min(1 << 31) & !(PAGE - 1);
        let host = placement == Placement::Host;
        let mut pieces = Vec::new();
        let mut at = base;
        while at < base + len {
            let n = piece_len.min(base + len - at);
            match self.sparse_at(at, n, host) {
                Ok(b) => pieces.push(b),
                Err(e) => {
                    self.destroy(&pieces);
                    lock(&self.counters).collisions += 1;
                    return Err(e);
                }
            }
            at += n;
        }
        let r = Reservation::new(area, piece_len, base, pieces, true);
        self.add(r.clone()).inspect_err(|_| self.destroy(&r.pieces))
    }

    fn add(&self, r: Arc<Reservation>) -> Result<()> {
        let mut l = self.layout();
        let base = r.area.base;
        if l.res.range(..r.area.end()).next_back().is_some_and(|(_, o)| o.area.end() > base) {
            return Err(err(format!("reserve {base:#x}: overlaps a reservation")));
        }
        l.res.insert(base, r);
        self.publish(&l);
        drop(l);
        lock(&self.counters).reservations += 1;
        Ok(())
    }

    fn destroy(&self, buffers: &[vk::Buffer]) {
        for b in buffers {
            // SAFETY: ours, and no work of the card's names it (not used yet, or released per the caller).
            unsafe { self.dev.raw.destroy_buffer(*b, None) };
        }
    }

    fn import(&self, at: u64, len: u64) -> Result<Arc<Import>> {
        self.import_of(at, len, u32::MAX)
    }

    fn import_of(&self, at: u64, len: u64, types: u32) -> Result<Arc<Import>> {
        Ok(self.held(self.import_as(at, len, types)?, len))
    }

    fn held(&self, mem: vk::DeviceMemory, len: u64) -> Arc<Import> {
        Arc::new(Import { dev: self.dev.clone(), mem, len, buf: std::sync::OnceLock::new(), used: AtomicBool::new(false) })
    }

    /// `[at, at + len)` cut where card memory stands in for RAM: (start, length, that memory and the offset in it).
    #[allow(clippy::type_complexity)]
    fn parts(&self, at: u64, len: u64) -> Vec<(u64, u64, Option<(Arc<Import>, u64)>)> {
        let local = self.local.read().unwrap_or_else(|e| e.into_inner());
        let (mut cur, end, mut out) = (at, at + len, Vec::new());
        while cur < end {
            let (n, m) = match local.range(..=cur).next_back().filter(|(s, l)| *s + l.mem.len > cur) {
                Some((s, l)) => (s + l.mem.len, Some((l.mem.clone(), cur - s))),
                None => (local.range(cur..).next().map_or(end, |(s, _)| *s), None),
            };
            out.push((cur, n.min(end) - cur, m));
            cur = n.min(end);
        }
        out
    }

    /// Mapped card memory of `len` bytes, and where the driver put it.
    fn mapped(&self, len: u64) -> Result<(Arc<Import>, u64)> {
        let t = self.dev.caps.rebar_type.ok_or_else(|| err("no ReBAR memory type"))?;
        let d = &self.dev.raw;
        let mut flags = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
        // SAFETY: plain creation on a live device; the memory is freed (and unmapped) with its last holder.
        unsafe {
            let info = vk::MemoryAllocateInfo::default().allocation_size(len).memory_type_index(t).push_next(&mut flags);
            let mem = crate::ledger::allocate(d, &self.dev.mem_props, &info, crate::ledger::Owner::Mapped)?;
            let mem = self.held(mem, len);
            let at = d.map_memory(mem.mem, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty())? as u64;
            Ok((mem, at))
        }
    }

    /// Card memory at `[at, at + len)` (64 KiB pages) for both sides: the CPU's mapping of it lies there, and
    /// reservations over it show it ([`Placement::Host`]). The driver chooses where a mapping goes: the caller leaves
    /// it no other free addresses, and asks for 32 MiB or more (less comes from a block it has mapped already). Refused where it still went elsewhere.
    pub fn map_card(&self, at: u64, len: u64) -> Result<()> {
        let (mem, got) = self.mapped(len)?;
        if got != at {
            return Err(err(format!("card memory asked at {at:#x} was mapped at {got:#x}")));
        }
        self.local.write().unwrap_or_else(|e| e.into_inner()).insert(at, Local { mem, alias: None });
        Ok(())
    }

    /// Takes back what [`TitleMemory::map_card`] put at `at`; nothing on the card shows it yet.
    pub fn unmap_card(&self, at: u64) -> bool {
        self.local.write().unwrap_or_else(|e| e.into_inner()).remove(&at).is_some()
    }

    /// Whether `at` is in memory of [`TitleMemory::map_card`]; the end of that memory.
    pub fn card_mapped(&self, at: u64) -> Option<u64> {
        let local = self.local.read().unwrap_or_else(|e| e.into_inner());
        local.range(..=at).next_back().filter(|(s, l)| l.alias.is_none() && *s + l.mem.len > at).map(|(s, l)| s + l.mem.len)
    }

    /// Whether what the card reads at `at` lies in the title's RAM, over the bus. `None`: no title address of the card's.
    pub fn reads_ram(&self, at: u64) -> Option<bool> {
        let map = self.map.read();
        let area = &map.at(at)?.area;
        if area.placement != Some(Placement::Host) || area.is_moved(at) {
            return Some(false);
        }
        let local = self.local.read().unwrap_or_else(|e| e.into_inner());
        Some(!local.range(..=at).next_back().is_some_and(|(s, l)| at < s + l.mem.len))
    }

    /// The card is to see memory of its own at `[at, at + len)` (64 KiB pages), the CPU its RAM. Every write there is
    /// told with [`TitleMemory::store`], or made at the address given back, where the CPU writes the card's memory. Called
    /// before the pages are committed on the card.
    pub fn shadow(&self, at: u64, len: u64) -> Result<u64> {
        let (mem, alias) = self.mapped(len)?;
        // SAFETY: a fresh mapping of `len` bytes.
        unsafe { std::ptr::write_bytes(alias as *mut u8, 0, len as usize) };
        self.local.write().unwrap_or_else(|e| e.into_inner()).insert(at, Local { mem, alias: Some(alias) });
        Ok(alias)
    }

    /// The CPU wrote `[at, at + len)`: the same bytes go to the card's memory, where a [`TitleMemory::shadow`] is.
    pub fn store(&self, at: u64, len: u64) {
        let local = self.local.read().unwrap_or_else(|e| e.into_inner());
        let Some((s, l)) = local.range(..=at).next_back() else { return };
        let Some(alias) = l.alias.filter(|_| at < s + l.mem.len) else { return };
        let len = len.min(s + l.mem.len - at);
        // SAFETY: inside the mapping; the RAM is the title's heap, just written by the caller.
        unsafe { std::ptr::copy_nonoverlapping(at as *const u8, (alias + (at - s)) as *mut u8, len as usize) };
    }

    /// Compares a [`TitleMemory::shadow`] with its RAM in steps of 32 bytes: `differs` gets the start of each that
    /// differs, what the card has there and what the RAM has. Slow (it reads card memory). `None`: no shadow at `at`.
    pub fn compare_shadow(&self, at: u64, mut differs: impl FnMut(u64, [u64; 4], [u64; 4])) -> Option<()> {
        self.each_shadowed(at, |at, theirs, ours| {
            if theirs != ours {
                differs(at, theirs, ours);
            }
        })
    }

    /// [`TitleMemory::compare_shadow`] for all steps, those that are the same too.
    pub fn each_shadowed(&self, at: u64, mut each: impl FnMut(u64, [u64; 4], [u64; 4])) -> Option<()> {
        let (alias, len) = {
            let local = self.local.read().unwrap_or_else(|e| e.into_inner());
            let l = local.get(&at)?;
            (l.alias?, l.mem.len)
        };
        for o in (0..len).step_by(32) {
            // SAFETY: inside the mapping and the RAM it shadows; both stay for the run.
            let (theirs, ours) = unsafe { (((alias + o) as *const [u64; 4]).read_volatile(), ((at + o) as *const [u64; 4]).read_volatile()) };
            each(at + o, theirs, ours);
        }
        Some(())
    }

    /// The host pages `[at, at + len)` as card memory of the first type of `types` they can be.
    fn import_as(&self, at: u64, len: u64, types: u32) -> Result<vk::DeviceMemory> {
        let host = at as *mut c_void;
        let mut hp = vk::MemoryHostPointerPropertiesEXT::default();
        unsafe {
            (self.dev.emh.fp().get_memory_host_pointer_properties_ext)(
                self.dev.raw.handle(),
                vk::ExternalMemoryHandleTypeFlags::HOST_ALLOCATION_EXT,
                host,
                &mut hp,
            )
            .result()
            .map_err(|e| err(format!("host pages at {at:#x}: {e} (not committed?)")))?;
            if hp.memory_type_bits & types == 0 {
                return Err(err(format!("host pages at {at:#x}: memory types {:#x} of {types:#x}", hp.memory_type_bits)));
            }
            let mt = (hp.memory_type_bits & types).trailing_zeros();
            let mut imp = vk::ImportMemoryHostPointerInfoEXT::default().handle_type(vk::ExternalMemoryHandleTypeFlags::HOST_ALLOCATION_EXT).host_pointer(host);
            let mut flags = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
            Ok(self.dev.raw.allocate_memory(
                &vk::MemoryAllocateInfo::default().allocation_size(len).memory_type_index(mt).push_next(&mut imp).push_next(&mut flags),
                None,
            )?)
        }
    }

    /// Commits `[at, at + len)` (64 KiB pages) inside a reservation: binds the card's view.
    pub fn commit(&self, at: u64, len: u64) -> Result<()> {
        self.commit_for(at, len, &|_| None)
    }

    /// The same. In card memory the addresses for which `page` names the same physical page of the title's show the same
    /// memory: only the first of them finds zeros there.
    pub fn commit_for(&self, at: u64, len: u64, page: &dyn Fn(u64) -> Option<Page>) -> Result<()> {
        if !at.is_multiple_of(PAGE) || !len.is_multiple_of(PAGE) {
            return Err(err(format!("commit {at:#x}+{len:#x}: not in 64 KiB pages")));
        }
        self.back_empty(at, len)?;
        let r = self.reservation(at, len)?;
        let _claim = r.claim(at, at + len)?;
        if lock(&r.state).commits.any(at, at + len) {
            return Err(err(format!("commit {at:#x}+{len:#x}: already committed in part")));
        }
        for (from, n) in r.by_piece(at, at + len) {
            let (records, new) = self.memory_for(&r.area, from, n, page)?;
            let binds: Vec<_> = records.iter().map(|(s, c)| r.show(*s, c)).collect();
            if let Err(e) = self.bind(&binds, Order::New) {
                self.free(records);
                return Err(e);
            }
            if r.area.placement == Some(Placement::Vram) {
                // (The memory may have been another range's; the title's pages start as zeros.)
                lock(&self.fresh).extend(new);
            }
            lock(&r.state).commits.put(records);
            lock(&self.counters).committed += n;
        }
        Ok(())
    }

    /// Memory for the pages `[at, at + len)`, inside one piece, as `area` is placed: records, nothing bound yet, and the
    /// card memory among it that was nobody's.
    fn memory_for(&self, area: &Area, at: u64, len: u64, page: &dyn Fn(u64) -> Option<Page>) -> Result<(Vec<(u64, Commit)>, Vec<VramRange>)> {
        if area.placement == Some(Placement::Host) {
            let one = |(at, len, local): (u64, u64, Option<(Arc<Import>, u64)>)| {
                let ram = match local {
                    Some(l) => l,
                    None => (self.import(at, len)?, 0),
                };
                Ok((at, Commit { len, ram: Some(ram), card: None }))
            };
            return Ok((self.parts(at, len).into_iter().map(one).collect::<Result<_>>()?, Vec::new()));
        }
        let mut o = 0;
        let record = |v: VramRange| {
            let c = (at + o, Commit { len: v.len, ram: None, card: Some(v) });
            o += v.len;
            c
        };
        let pages: Vec<_> = (at..at + len).step_by(PAGE as usize).map(page).collect();
        let (all, new) = if pages.iter().any(Option::is_some) {
            self.vram.take_for(&pages)?
        } else {
            let all = self.vram.take(len)?;
            (all.clone(), all)
        };
        Ok((all.into_iter().map(record).collect(), new))
    }

    /// Gives back what `records` hold: the card is done with it.
    fn free(&self, records: Vec<(u64, Commit)>) {
        give(&self.vram, &records);
    }

    /// The binds that leave the parts (start, length) of `r` empty.
    fn emptied(&self, r: &Reservation, parts: Vec<(u64, u64)>) -> Vec<(vk::Buffer, vk::SparseMemoryBind)> {
        // (Where the driver has zeros, unbinding brings them back.)
        let zeros = self.zeros().filter(|_| !r.owned && !self.driver_has_zeros(r.area.base, r.area.end() - r.area.base));
        let parts = parts.into_iter().flat_map(|(s, n)| r.by_piece(s, s + n));
        parts
            .flat_map(|(s, n)| {
                let (buffer, base) = r.piece(s);
                empty(buffer, s - base, n, zeros)
            })
            .collect()
    }

    /// Takes `[from, to)`, which the caller has claimed, off the card's view of `r`, waits for that, and frees what lay
    /// there. If it fails the pages are committed still.
    fn uncommit(&self, r: &Reservation, from: u64, to: u64) -> Result<()> {
        let records = lock(&r.state).commits.take(from, to);
        if let Err(e) = self.bind(&self.emptied(r, runs(&records)), Order::Waited) {
            lock(&r.state).commits.put(records);
            return Err(e);
        }
        r.area.set_moved(from, to, false);
        lock(&self.counters).committed -= bytes(&records);
        self.free(records);
        Ok(())
    }

    /// The title's pages in `[at, at + len)` (64 KiB pages) are others now: `mapped`, in order and inside it, hold
    /// memory, the rest none. The card sees them so from the next submission. The new memory is bound over the old
    /// one, with no unbind before it and no wait: pages outside the range are never without memory, and the old memory
    /// goes when the card is done with it ([`TitleMemory::take_old`]). The parts committed now; `refused` hears of the
    /// parts of `mapped` that could not be. If it fails all is as it was.
    pub fn replace(&self, at: u64, len: u64, mapped: &[(u64, u64)], mut refused: impl FnMut(u64, u64, Error)) -> Result<Vec<(u64, u64)>> {
        if !at.is_multiple_of(PAGE) || !len.is_multiple_of(PAGE) {
            return Err(err(format!("replace {at:#x}+{len:#x}: not in 64 KiB pages")));
        }
        if !mapped.is_empty() {
            self.back_empty(at, len)?;
        }
        let r = self.reservation(at, len)?;
        let _claim = r.claim(at, at + len)?;
        let (mut held, mut new) = (Vec::new(), Vec::new());
        for (s, n) in mapped.iter().flat_map(|&(s, n)| r.by_piece(s, s + n)) {
            match self.memory_for(&r.area, s, n, &|_| None) {
                Ok((c, _)) => {
                    held.push((s, n));
                    new.extend(c);
                }
                Err(e) => refused(s, n, e),
            }
        }
        let before = lock(&r.state).commits.take(at, at + len);
        let mut binds = self.emptied(&r, records::without(&runs(&before), &held));
        binds.extend(new.iter().map(|(s, c)| r.show(*s, c)));
        let value = match self.bind(&binds, Order::Over) {
            Ok(v) => v,
            Err(e) => {
                lock(&r.state).commits.put(before);
                // (Some of it may be bound: kept to the end.)
                lock(&self.old).push((u64::MAX, new));
                return Err(e);
            }
        };
        {
            let mut k = lock(&self.counters);
            k.committed = k.committed + bytes(&new) - bytes(&before);
        }
        if r.area.placement == Some(Placement::Vram) {
            lock(&self.fresh).extend(new.iter().filter_map(|(_, c)| c.card));
        }
        lock(&r.state).commits.put(new);
        // (Card memory shown there was a copy of the pages that are gone.)
        r.area.set_moved(at, at + len, false);
        if !before.is_empty() {
            lock(&self.old).push((value, before));
        }
        Ok(held)
    }

    /// Decommits what is committed of `[at, at + len)` (64 KiB pages): unbinds the card's view and frees what backed
    /// it. The caller guarantees the card no longer uses the range (the title's own fences).
    pub fn decommit(&self, at: u64, len: u64) -> Result<()> {
        if !at.is_multiple_of(PAGE) || !len.is_multiple_of(PAGE) {
            return Err(err(format!("decommit {at:#x}+{len:#x}: not in 64 KiB pages")));
        }
        let r = self.reservation(at, len)?;
        let _claim = r.claim(at, at + len)?;
        self.uncommit(&r, at, at + len)
    }

    /// Releases a reservation (decommitting what is left).
    pub fn release(&self, base: u64) -> Result<()> {
        let r = self.layout().res.get(&base).cloned().ok_or_else(|| err(format!("release {base:#x}: no reservation")))?;
        let _claim = r.claim(base, r.area.end())?;
        self.uncommit(&r, base, r.area.end())?;
        let mut l = self.layout();
        l.res.remove(&base);
        self.publish(&l);
        drop(l);
        lock(&r.state).gone = true;
        lock(&self.counters).reservations -= 1;
        if r.owned {
            self.destroy(&r.pieces);
        }
        Ok(())
    }

    /// Class W: VRAM mapped for the CPU (ReBAR) with GPU address = CPU address. Returns the title address, a multiple of
    /// `align` (a power of two). The driver picks where it maps, to 64 KiB: what is missing to `align` is allocated too.
    /// Now and then the card has something of the driver's at the address the CPU got: then another place is asked for,
    /// that one being kept from the CPU meanwhile.
    pub fn alloc_rebar(&self, len: u64, align: u64) -> Result<u64> {
        const TRIES: usize = 4;
        let mut barred = Vec::new();
        loop {
            let mut used = None;
            match self.rebar_somewhere(len, align, &mut used) {
                Err(_) if used.is_some() && barred.len() + 1 < TRIES => barred.extend(used.map(|(at, len)| Barred::new(at, len))),
                done => return done,
            }
        }
    }

    /// `used`: the range it was mapped at, if the card has something else there.
    fn rebar_somewhere(&self, len: u64, align: u64, used: &mut Option<(u64, u64)>) -> Result<u64> {
        let t = self.dev.caps.rebar_type.ok_or_else(|| err("no ReBAR memory type"))?;
        let piece_len = self.dev.caps.max_buffer_size.min(1 << 31) & !(PAGE - 1);
        let len = len.checked_next_multiple_of(PAGE).ok_or_else(|| err("ReBAR size overflow"))?;
        if len == 0 || piece_len == 0 || !align.is_power_of_two() {
            return Err(err("empty ReBAR allocation or buffer limit, or no alignment"));
        }
        let spare = align.max(PAGE) - PAGE;
        let whole = len.checked_add(spare).ok_or_else(|| err("ReBAR size overflow"))?;
        let d = &self.dev.raw;
        unsafe {
            let mut flags = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
            let mem = crate::ledger::allocate(d, &self.dev.mem_props, &vk::MemoryAllocateInfo::default().allocation_size(whole).memory_type_index(t).push_next(&mut flags), crate::ledger::Owner::Mapped)?;
            let mapped = match d.map_memory(mem, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()) {
                Ok(p) => p as u64,
                Err(e) => {
                    crate::ledger::free(d, mem);
                    return Err(e.into());
                }
            };
            if mapped == 0 || !mapped.is_multiple_of(PAGE) || mapped.checked_add(whole).is_none() {
                crate::ledger::free(d, mem);
                return Err(err("mapped pointer cannot be a sparse buffer address"));
            }
            let at = mapped.next_multiple_of(align);
            let skipped = at - mapped;
            let mut pieces = Vec::new();
            let mut binds = Vec::new();
            for offset in (0..len).step_by(piece_len as usize) {
                let size = piece_len.min(len - offset);
                match self.sparse_at(at + offset, size, false) {
                    Ok(buf) => {
                        pieces.push(buf);
                        let req = d.get_buffer_memory_requirements(buf);
                        if req.memory_type_bits & (1 << t) == 0 || !(skipped + offset).is_multiple_of(req.alignment) {
                            self.destroy(&pieces);
                            crate::ledger::free(d, mem);
                            return Err(err("mapped memory incompatible with the sparse buffer"));
                        }
                        binds.push((buf, vk::SparseMemoryBind::default().size(size).memory(mem).memory_offset(skipped + offset)));
                    }
                    Err(e) => {
                        for b in pieces {
                            d.destroy_buffer(b, None);
                        }
                        crate::ledger::free(d, mem);
                        lock(&self.counters).collisions += 1;
                        *used = Some((mapped, whole));
                        return Err(e);
                    }
                }
            }
            if let Err(e) = self.bind(&binds, Order::Waited) {
                // A fence failure can follow an accepted bind. Only reclaim after the queue drains.
                if d.queue_wait_idle(*lock(&self.dev.gfx.raw)).is_ok() {
                    for b in pieces {
                        d.destroy_buffer(b, None);
                    }
                    crate::ledger::free(d, mem);
                }
                return Err(e);
            }
            let mut l = self.layout();
            l.rebar.insert(at, Rebar { area: Area::new(at, len, None), mem, pieces, piece_len });
            self.publish(&l);
            drop(l);
            lock(&self.counters).rebar += len;
            Ok(at)
        }
    }

    pub fn free_rebar(&self, at: u64) -> Result<()> {
        let mut l = self.layout();
        let r = l.rebar.remove(&at).ok_or_else(|| err(format!("free_rebar {at:#x}: unknown")))?;
        self.publish(&l);
        drop(l);
        unsafe {
            for b in r.pieces {
                self.dev.raw.destroy_buffer(b, None);
            }
            crate::ledger::free(&self.dev.raw, r.mem);
        }
        lock(&self.counters).rebar -= r.area.len;
        Ok(())
    }

    /// How often reservations have come and gone: what [`TitleMemory::buffer_at`] gave holds while this number, read
    /// before it was asked, stays the same. No lock.
    pub fn changes(&self) -> u64 {
        self.map.changes()
    }

    /// The placement serving `at`, with the base of its reservation (ReBAR ranges report `None` placement). No lock.
    pub fn resolve(&self, at: u64) -> Option<(u64, Option<Placement>)> {
        self.map.read().at(at).map(|p| (p.area.base, p.area.placement))
    }

    /// A single mapped allocation may have several adjacent card buffers.
    pub fn rebar_holds(&self, at: u64, len: u64) -> bool {
        self.map.read().at(at).is_some_and(|p| p.area.placement.is_none() && len <= p.area.end() - at)
    }

    /// The card-view buffer and offset holding title address `at`, with the bytes left in that buffer (for copies,
    /// fills and vertex/index binds by address). No lock.
    pub fn buffer_at(&self, at: u64) -> Option<(vk::Buffer, u64, u64)> {
        self.map.read().at(at).map(|p| (p.buffer, at - p.base, p.to - at))
    }

    /// Every buffer over title memory, for barriers that name it: programs reach all of it by address. `None`: one of them
    /// is no piece of a claimed window ([`Self::claim`]) and may be destroyed while a list names it. No lock.
    pub fn buffers(&self) -> Option<Arc<[vk::Buffer]>> {
        self.map.read().buffers()
    }

    /// What was let go since the last call and is no longer the title's; `None` for nothing. Whoever sends prologues
    /// asks before recording one, and drops it once the card is past everything submitted by then: that is all that
    /// can still read it, by the title's addresses (which show other memory by now) or as a prologue's source.
    pub fn take_old(&self) -> Option<Old> {
        // (Held here alone: its pages were decommitted.)
        let imports: Vec<_> = lock(&self.used).extract_if(.., |m| Arc::strong_count(m) == 1).collect();
        let mut records = Vec::new();
        if !lock(&self.old).is_empty() {
            let bound = BINDS.get().map_or(0, |t| t.completed());
            records.extend(lock(&self.old).extract_if(.., |(v, _)| *v <= bound).flat_map(|(_, r)| r));
        }
        (!imports.is_empty() || !records.is_empty()).then(|| Old { vram: self.vram.clone(), records, _imports: imports })
    }

    /// Records what title memory needs ahead of the next submission into `cb`: a barrier against the work before it
    /// (which may still read what is written here), zeros for card memory new to its pages,
    /// what `copies` records (whether it recorded any), and a barrier for the work after it. The one way for all of
    /// it: whoever sends a prologue calls this. False: nothing was due and `cb` holds the first barrier alone, which
    /// changes nothing. `behind`: the submission begins with a full barrier, so that `cb` needs none.
    pub fn record_due(&self, cb: vk::CommandBuffer, behind: bool, copies: &mut dyn FnMut(vk::CommandBuffer) -> bool) -> bool {
        use vk::{AccessFlags2 as A, PipelineStageFlags2 as S};
        let d = &self.dev.raw;
        if !behind {
            crate::submit::barrier(d, cb, S::ALL_COMMANDS, A::MEMORY_WRITE, S::ALL_COMMANDS, A::MEMORY_READ | A::MEMORY_WRITE);
        }
        let fresh = std::mem::take(&mut *self.fresh.lock().unwrap());
        for v in &fresh {
            // SAFETY: a recording command buffer; the range lies in its block, and blocks are kept to the end.
            unsafe { d.cmd_fill_buffer(cb, v.buf, v.offset, v.len, 0) };
        }
        if !fresh.is_empty() {
            // (Memory given back before its zeros were written may be what a copy goes to now.)
            crate::submit::barrier(d, cb, S::ALL_TRANSFER, A::TRANSFER_WRITE, S::ALL_TRANSFER, A::TRANSFER_WRITE);
        }
        let others = copies(cb);
        let any = !fresh.is_empty() || others;
        if any {
            crate::submit::barrier(d, cb, S::ALL_COMMANDS, A::MEMORY_WRITE, S::ALL_COMMANDS, A::MEMORY_READ | A::MEMORY_WRITE);
        }
        any
    }
}

impl Prologue for TitleMemory {
    fn record(&self, _dev: &Device, cb: vk::CommandBuffer) -> bool {
        if let Err(e) = self.flush_binds() {
            tracing::error!("lgx mem: binds not made: {e}");
        }
        self.record_due(cb, false, &mut |_| false)
    }
}

impl Drop for TitleMemory {
    fn drop(&mut self) {
        self.dev.wait_idle();
        let bases: Vec<u64> = self.layout().res.keys().copied().collect();
        for b in bases {
            let _ = self.release(b);
        }
        let rb: Vec<u64> = self.layout().rebar.keys().copied().collect();
        for a in rb {
            let _ = self.free_rebar(a);
        }
        for w in self.windows.write().unwrap().drain(..) {
            for b in w.pieces {
                unsafe { self.dev.raw.destroy_buffer(b, None) };
            }
        }
        unsafe {
            if let Some(z) = self.zeros.take() {
                self.dev.raw.destroy_buffer(z.buf, None);
                crate::ledger::free(&self.dev.raw, z.mem);
            }
            self.dev.raw.destroy_fence(*self.fence.lock().unwrap(), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn the_page_changes_near_a_fault_are_named_newest_first() {
        let now = std::time::Instant::now();
        let kept = [(now, 1, vec![(0x10000, 0x10000, 7), (0x900000, 0x10000, 8)]), (now, 2, vec![(0x10000, 0x10000, 0)])];
        let lines = near_lines(&kept, 0x14000, 0x20000, 1, now);
        assert_eq!(lines, [
            "near it 0.0 ms ago, change 2: 0x10000+0x10000 shows 0x0 <- the address",
            "near it 0.0 ms ago, change 1: 0x10000+0x10000 shows 0x7 <- the address",
            "last 0.0 ms ago, change 2: 0x10000+0x10000 shows 0x0 <- the address",
        ]);
    }

    #[test]
    fn zeros_go_under_whole_steps_and_only_where_something_lies() {
        use ash::vk::Handle;
        let w = 0x40_0000_0000;
        assert_eq!(steps(w, w, PAGE).collect::<Vec<_>>(), [w]);
        assert_eq!(steps(w, w + FILL - PAGE, 2 * PAGE).collect::<Vec<_>>(), [w, w + FILL]);
        assert_eq!(steps(w, w + FILL, FILL).collect::<Vec<_>>(), [w + FILL]);
        // Pieces that no step ends with: every byte once, in the piece it lies in.
        let [a, b] = [1, 2].map(vk::Buffer::from_raw);
        let window = Window { base: w, len: 3 * FILL, piece_len: FILL + PAGE, pieces: vec![a, b, a] };
        assert_eq!(window.by_piece(w + FILL, w + 2 * FILL), [(a, FILL, PAGE), (b, 0, FILL - PAGE)]);
    }

    #[test]
    fn sparse_runs_keep_aliases_and_retries_in_order() {
        use ash::vk::Handle;
        let bind = |i: u64, m: u64, j: u64| (vk::Buffer::from_raw(1), vk::SparseMemoryBind::default()
            .resource_offset(i * PAGE).size(PAGE).memory(vk::DeviceMemory::from_raw(m)).memory_offset(j * PAGE));
        let mut q = Vec::new();
        for i in 0..256 {
            append_bind(&mut q, bind(i, 1, i + 4));
        }
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].1.size, 256 * PAGE);
        append_bind(&mut q, bind(256, 1, 259));
        append_bind(&mut q, bind(257, 2, 260));
        append_bind(&mut q, bind(257, 3, 0));
        assert_eq!(q.len(), 4);
        assert_eq!(one_call(&q), 3);
        let queue = Mutex::new(q);
        let result = flush_queue(&queue, |part| {
            if part.len() == 3 { return Ok(()) }
            lock(&queue).push(bind(257, 4, 0));
            Err(())
        });
        assert!(result.is_err());
        let mut sent = Vec::new();
        flush_queue(&queue, |part| {
            assert_eq!(part.len(), 1);
            sent.push(part[0].1.memory.as_raw());
            Ok::<_, ()>(())
        }).unwrap();
        assert_eq!(sent, [3, 4]);
        assert!(lock(&queue).is_empty());
    }

    #[test]
    fn queued_binds_stay_while_older_ones_are_on_their_way() {
        let queue = Mutex::new(vec![(vk::Buffer::null(), vk::SparseMemoryBind::default().size(PAGE))]);
        assert_eq!(flush_queue_if(&queue, || false, |_| Err(())), Ok(false));
        assert_eq!(lock(&queue).len(), 1);
        let mut sent = 0;
        assert_eq!(flush_queue_if(&queue, || true, |part| { sent += part.len(); Ok::<_, ()>(()) }), Ok(true));
        assert_eq!((sent, lock(&queue).len()), (1, 0));
    }

    fn reservation(base: u64, piece_base: u64, pieces: usize) -> Arc<Reservation> {
        Reservation::new(Area::new(base, 8 * PAGE, Some(Placement::Host)), 4 * PAGE, piece_base, vec![vk::Buffer::null(); pieces], false)
    }

    #[test]
    fn a_range_is_cut_at_the_pieces() {
        let r = reservation(0x100_0000 + PAGE, 0x100_0000, 3);
        let at = r.area.base;
        assert_eq!(r.by_piece(at, r.area.end()).collect::<Vec<_>>(), [(at, 3 * PAGE), (at + 3 * PAGE, 4 * PAGE), (at + 7 * PAGE, PAGE)]);
        assert_eq!(r.by_piece(at + PAGE, at + 2 * PAGE).collect::<Vec<_>>(), [(at + PAGE, PAGE)]);
        assert_eq!(r.by_piece(at, at).count(), 0);
    }

    #[test]
    fn a_call_binds_no_page_twice() {
        use ash::vk::Handle;
        let bind = |buffer: u64, page: u64, n: u64| (vk::Buffer::from_raw(buffer), vk::SparseMemoryBind::default().resource_offset(page * PAGE).size(n * PAGE));
        assert_eq!(one_call(&[bind(1, 0, 2), bind(1, 2, 1), bind(2, 0, 9), bind(1, 1, 1), bind(1, 7, 1)]), 3);
        assert_eq!(one_call(&[bind(1, 5, 1), bind(1, 4, 9)]), 1);
        let many: Vec<_> = (0..70).map(|p| bind(1, p, 1)).collect();
        assert_eq!((one_call(&many), one_call(&many[..5]), one_call(&many[69..])), (REGIONS, 5, 1));
    }

    /// A change of the same pages waits for the one under way; one of other pages does not; one that waited for a
    /// release is refused.
    #[test]
    fn changes_of_the_same_pages_go_one_after_the_other() {
        let r = reservation(0x100_0000, 0x100_0000, 2);
        let at = r.area.base;
        let first = r.claim(at, at + 2 * PAGE).unwrap();
        drop(r.claim(at + 2 * PAGE, at + 3 * PAGE).unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            let r = &r;
            s.spawn(move || {
                let _second = r.claim(at + PAGE, at + 3 * PAGE).unwrap();
                tx.send(()).unwrap();
            });
            assert!(rx.recv_timeout(Duration::from_millis(50)).is_err(), "the first is not done");
            drop(first);
            rx.recv_timeout(Duration::from_secs(5)).unwrap();
        });
        lock(&r.state).gone = true;
        assert!(r.claim(at, at + PAGE).is_err());
    }
}
