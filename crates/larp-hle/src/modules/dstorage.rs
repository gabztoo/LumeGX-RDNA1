//! The console's DirectStorage (`XCRDAPI.dll`): a factory that opens files
//! and creates request queues and status arrays the title polls. Its
//! interfaces have grown since 2020 (new interface ids, new slots); the
//! slots here are the ones the title calls, read from its call
//! sites. Slots nobody has needed yet log their offset.
//!
//! Submitted requests of every queue run on one pool of workers, as the
//! console's hardware runs them: in parallel, started in queue order,
//! queues served by weighted round robin over their priorities (about 10x
//! per level, counted in bytes), with at most the staging buffer's worth of
//! compressed source in flight. Each request reads its source (a file or
//! memory), inflates zlib data and/or unpacks BCPack data, and writes the
//! destination, an address (a request whose destination is physical pages
//! fails, [`execute`]). Completion is what stays
//! in order: a status entry is written once every request enqueued before
//! it on its queue has finished, with the first failure (in queue order)
//! since the previous status entry, or success.
//!
//! A file read the PC has no resources for at the moment ([`Reading`]) goes
//! back in the line with a time to be tried again, and its worker takes other
//! requests. It counts as running all the while, so nothing that waits for it
//! is told earlier.
//!
//! The title's streamer sends its reads in batches to sixteen queues in turn, and takes the batches
//! strictly in the order it sent them: it looks at the oldest alone, and one that is done behind it
//! is of no use yet. So those queues can share one turn, in which the oldest batch goes first
//! (`LARP_DSTORAGE_OLDEST_FIRST`, on; `0` goes back: [`Lanes::ring_clock`]).
//!
//! On small processors more workers may read than unpack (`LARP_DSTORAGE_READERS`, off: [`readers`]).
//!
//! A BCPack request from a file is served from the decoded-result store
//! when it holds the same request's bytes, and its decoded bytes are kept
//! there when not ([`store`]); every other request is decoded.
//! Diagnostics builds count the requests and their time ([`stats`]).
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::{CStr, c_char, c_void};
use std::os::windows::fs::FileExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use larp_formats::bcpack::{self, Tables};
/// Where a request's destination lies: the beta2 layer's answer, or (lgx with `LGX_STREAM`) the facade's. Both have
/// the same three cases: title memory, a transient read buffer, or a refusal.
pub enum Destination {
    Layer(larp_gpu::mips::Destination),
    Stream(lgx_gpu::stream::buffers::Destination),
}

/// What a destination asks of the writer.
enum Where {
    Title,
    Buffer,
    Refused,
}

impl Destination {
    /// Title memory (lgx without the stream: no mip handles).
    fn title() -> Self {
        Destination::Layer(larp_gpu::mips::Destination::Title)
    }

    fn place(&self) -> Where {
        use larp_gpu::mips::Destination as L;
        use lgx_gpu::stream::buffers::Destination as S;
        match self {
            Destination::Layer(L::Title) | Destination::Stream(S::Title) => Where::Title,
            Destination::Layer(L::Buffer(_)) | Destination::Stream(S::Buffer(_)) => Where::Buffer,
            Destination::Layer(L::Refused) | Destination::Stream(S::Refused) => Where::Refused,
        }
    }

    /// The request ended (before its status is written): the layer is told the bytes landed.
    fn landed(self, ok: bool) {
        match self {
            Destination::Layer(d) => larp_gpu::mips::landed(d, ok),
            Destination::Stream(d) => lgx_gpu::stream::facade::facade().landed(d, ok),
        }
    }
}

mod deflate;
mod destinations;
mod drive;
mod give_way;
mod past_cache;
mod readers;
mod readmem;
mod stats;
mod store;
mod trace;

use drive::seek_penalty;
use stats::{Phase, Served, Stamp};

use super::xasync::{E_INVALIDARG, E_NOTIMPL, E_PENDING};
use super::xgameruntime::{Guid, HRESULT, Methods, Object, S_OK, add_ref, missing, put};
use crate::{HleModule, hle_export};

/// The factory interface the title asks for.
const FACTORY: Guid = Guid::new(
    0x6295_9d11,
    0xd45f,
    0x4884,
    [0xa0, 0xa3, 0xf7, 0x86, 0x2e, 0xa2, 0x43, 0xae],
);
const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as i32;
const E_OUTOFMEMORY: HRESULT = 0x8007_000E_u32 as i32;
const E_FAIL: HRESULT = 0x8000_4005_u32 as i32;
/// What a request reports when running it (or landing its mip level)
/// panicked on a worker ([`guarded`]): the worker fails it and lives, instead
/// of dying with the job running, its status never written and its lane's
/// close waiting forever. A fault on our side, so not `E_INVALIDARG`.
const WORKER_PANICKED: HRESULT = E_FAIL;
/// `HRESULT_FROM_WIN32(ERROR_HANDLE_EOF)`: the source ends early.
const END_OF_FILE: HRESULT = 0x8007_0026_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_INVALID_DATA)`: a bad compressed stream.
const INVALID_DATA: HRESULT = 0x8007_000D_u32 as i32;

type Out = *mut *mut c_void;

static FACTORY_OBJECT: Object = Object::new("dstorage factory", &FACTORY_VTABLE);

pub extern "system" fn DStorageGetFactory(iid: *const Guid, out: Out) -> HRESULT {
    // SAFETY: the title passes a GUID (null tolerated).
    match unsafe { iid.as_ref() } {
        Some(&iid) if iid == FACTORY => {
            put(out, std::ptr::from_ref(&FACTORY_OBJECT).cast_mut().cast())
        }
        iid => {
            tracing::warn!(iid = ?iid.map(Guid::to_string), "DStorageGetFactory: unknown interface");
            E_NOINTERFACE
        }
    }
}

/// One of our objects with state: the runtime's object header (method
/// table first), a reference count, then `T`.
#[repr(C)]
struct Instance<T> {
    base: Object,
    refs: AtomicU32,
    state: T,
}

impl<T> Instance<T> {
    fn create(base: Object, state: T) -> *mut c_void {
        Box::into_raw(Box::new(Instance {
            base,
            refs: AtomicU32::new(1),
            state,
        }))
        .cast()
    }
}

extern "system" fn add_ref_instance<T>(this: *const Instance<T>) -> u32 {
    // SAFETY: an instance we created and the title still holds.
    unsafe { &*this }.refs.fetch_add(1, Ordering::Relaxed) + 1
}

extern "system" fn release<T>(this: *mut Instance<T>) -> u32 {
    // SAFETY: as above.
    let left = unsafe { &*this }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        // SAFETY: the last reference; created by `Instance::create`.
        drop(unsafe { Box::from_raw(this) });
    }
    left
}

fn iid_text(iid: *const Guid) -> String {
    // SAFETY: the title passes a GUID (null tolerated).
    unsafe { iid.as_ref() }.map_or_else(|| "null".into(), Guid::to_string)
}

/// `HRESULT_FROM_WIN32` of a host error.
fn from_win32(error: &std::io::Error) -> HRESULT {
    error
        .raw_os_error()
        .map_or(E_INVALIDARG, |e| (0x8007_0000 | (e as u32 & 0xffff)) as i32)
}

// The factory.

type Factory = *const Object;

/// Opens `path` for reading; the file object owns the handle.
extern "system" fn open_file(_: Factory, path: *const u16, iid: *const Guid, out: Out) -> HRESULT {
    const GENERIC_READ: u32 = 0x8000_0000;
    const FILE_SHARE_READ: u32 = 1;
    const OPEN_EXISTING: u32 = 3;
    if path.is_null() {
        return E_INVALIDARG;
    }
    // Goes through `files`, so paths on our virtual drives work too.
    let handle = super::files::CreateFileW(
        path,
        GENERIC_READ,
        FILE_SHARE_READ,
        std::ptr::null(),
        OPEN_EXISTING,
        0,
        std::ptr::null_mut(),
    );
    // SAFETY: the title passes a NUL-terminated path.
    let name = unsafe {
        let len = (0..).take_while(|&i| *path.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(path, len))
    };
    if handle as isize == -1 {
        let error = std::io::Error::last_os_error();
        tracing::warn!(path = name, %error, "dstorage: opening a file failed");
        return from_win32(&error);
    }
    // SAFETY: a handle we just opened and nobody else owns.
    let file = unsafe { std::fs::File::from_raw_handle(handle) };
    let seeks = seek_penalty(&file);
    stats::opened(seeks);
    readers::opened(seeks);
    tracing::debug!(path = name, iid = iid_text(iid), seek_penalty = ?seeks, "dstorage: file opened");
    let id = store::FileId::of(&name, &file);
    larp_loader::name_files_by(path_of);
    let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), File::new(file, seeks, id));
    put(out, file)
}

/// `(capacity, name, iid, out)`.
extern "system" fn create_status_array(
    _: Factory,
    capacity: u32,
    name: *const c_char,
    iid: *const Guid,
    out: Out,
) -> HRESULT {
    tracing::debug!(
        capacity,
        name = text(name),
        iid = iid_text(iid),
        "dstorage: status array"
    );
    let entries = (0..capacity).map(|_| AtomicI32::new(S_OK)).collect();
    let array = Instance::create(
        Object::new("dstorage status array", &STATUS_VTABLE),
        StatusArray { entries },
    );
    put(out, array)
}

/// The queue's description: as in 2020 (source type, capacity, priority,
/// name), plus a field the title sets to 1.
#[repr(C)]
struct QueueDesc {
    source_type: u64,
    capacity: u16,
    priority: i8,
    name: *const c_char,
    unknown: u64,
}

extern "system" fn create_queue(
    _: Factory,
    desc: *const QueueDesc,
    iid: *const Guid,
    out: Out,
) -> HRESULT {
    // SAFETY: the title passes its description (null tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    let name = text(desc.name);
    tracing::debug!(
        source = desc.source_type,
        capacity = desc.capacity,
        priority = desc.priority,
        name,
        unknown = desc.unknown,
        iid = iid_text(iid),
        "dstorage: queue"
    );
    let Some(scheduler) = scheduler() else {
        return E_OUTOFMEMORY;
    };
    let mut lanes = scheduler.lock();
    let id = lanes.next_id;
    lanes.next_id += 1;
    let mut lane = Lane::new(desc.priority, desc.capacity);
    lane.ring = id < RING_QUEUES;
    lanes.lanes.insert(id, lane);
    drop(lanes);
    put(
        out,
        Instance::create(Object::new("dstorage queue", &QUEUE_VTABLE), Queue { id }),
    )
}

fn staging_override() -> Option<u64> {
    static BYTES: OnceLock<Option<u64>> = OnceLock::new();
    *BYTES.get_or_init(|| {
        std::env::var("LARP_DSTORAGE_STAGING_MB")
            .or_else(|_| std::env::var("DARNER_DSTORAGE_STAGING_MB"))
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .map(|mb| mb.clamp(16, 512) << 20)
    })
}

/// Whether reads of other queues go past one that waits for staging space: unless `0` or `off`.
fn passes_blocked(value: Option<&str>) -> bool {
    !value.is_some_and(|v| matches!(v.trim(), "0" | "off"))
}

/// `LARP_DSTORAGE_OLDEST_FIRST` where it is not set.
const OLDEST_FIRST_DEFAULT: bool = true;

/// The title asks for 32 MiB and stops if this fails.
extern "system" fn set_staging_buffer_size(_: Factory, size: u32) -> HRESULT {
    let effective = staging_override().unwrap_or_else(|| u64::from(size));
    tracing::debug!(requested = size, effective, "dstorage: staging buffer size");
    if let Some(scheduler) = scheduler() {
        let mut lanes = scheduler.lock();
        let before = std::mem::replace(&mut lanes.staging, effective);
        if effective > before && lanes.starved {
            // A read that waited for room may fit now, with no submit or finish to say so.
            scheduler.work.notify_all();
        }
    }
    S_OK
}

fn text(name: *const c_char) -> String {
    if name.is_null() {
        return String::new();
    }
    // SAFETY: a NUL-terminated name from the title.
    unsafe { CStr::from_ptr(name) }
        .to_string_lossy()
        .into_owned()
}

static FACTORY_VTABLE: Methods<16> = Methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    missing::<3> as *const (),            // 0x18 (2020: queue creation)
    open_file as *const (),               // 0x20
    create_status_array as *const (),     // 0x28
    missing::<6> as *const (),            // 0x30 (2020: CPU affinity)
    missing::<7> as *const (),            // 0x38 (2020: debug flags)
    set_staging_buffer_size as *const (), // 0x40
    missing::<9> as *const (),
    create_queue as *const (), // 0x50
    missing::<11> as *const (),
    missing::<12> as *const (),
    missing::<13> as *const (),
    missing::<14> as *const (),
    missing::<15> as *const (),
]);

// Files.

struct File {
    file: std::fs::File,
    /// Handles the workers read through, reopened from `file` and given
    /// back after each read. A synchronous handle runs one read at a time,
    /// so workers sharing `file` would wait for each other's reads.
    readers: Mutex<Vec<std::fs::File>>,
    /// No more handles are opened: `file` is on a drive that seeks (or one
    /// the host can't tell), or the host refused to reopen it. Reads that
    /// find `readers` empty go through `file`, one at a time as before.
    no_readers: AtomicBool,
    /// Handles that read past Windows' file cache instead (`LARP_DSTORAGE_DIRECT`).
    direct: past_cache::Direct,
    /// What the decoded-result store knows it by (`None`: its size and
    /// time could not be read; nothing of it is stored).
    id: Option<store::FileId>,
}

/// The path of the file object at `object`, where there is one of ours.
fn path_of(object: usize) -> Option<String> {
    let file = object as *const Instance<File>;
    // SAFETY: the caller found the object's bytes readable; the first word is
    // our file objects' table only in one of them.
    unsafe {
        if (object as *const usize).read() != FILE_VTABLE.0.as_ptr() as usize {
            return None;
        }
        (*file).state.id.as_ref().map(|id| id.path().to_owned())
    }
}

impl File {
    /// `seeks`: whether the drive under `file` pays for seeks (`None`: the
    /// host can't tell). Reads go side by side only where it's known not to.
    fn new(file: std::fs::File, seeks: Option<bool>, id: Option<store::FileId>) -> Self {
        let direct = past_cache::Direct::new(seeks == Some(false) && past_cache::on());
        File { file, readers: Mutex::new(Vec::new()), no_readers: AtomicBool::new(seeks != Some(false)), direct, id }
    }

    /// A handle of its own for one read: a returned one, else `file`
    /// reopened (`None` if the host refuses; read through `file` then).
    fn reader(&self) -> Option<std::fs::File> {
        if let Some(reader) = self.readers.lock().unwrap_or_else(|e| e.into_inner()).pop() {
            return Some(reader);
        }
        if self.no_readers.load(Ordering::Relaxed) {
            return None;
        }
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, ReOpenFile};
        const GENERIC_READ: u32 = 0x8000_0000;
        // SAFETY: `file` is an open handle; the new one is ours alone.
        let handle = unsafe { ReOpenFile(self.file.as_raw_handle(), GENERIC_READ, FILE_SHARE_READ, 0) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            if !self.no_readers.swap(true, Ordering::Relaxed) {
                tracing::debug!(error = %std::io::Error::last_os_error(), "dstorage: reopening a file failed");
            }
            return None;
        }
        // SAFETY: a handle we just opened and nobody else owns.
        Some(unsafe { std::fs::File::from_raw_handle(handle) })
    }

    /// `size` bytes at `offset` as the drive has them, past what Windows
    /// keeps of the file in memory. `None` where they cannot be had so.
    fn from_drive(&self, offset: u64, size: usize) -> Option<Vec<u8>> {
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_NO_BUFFERING, FILE_SHARE_READ, ReOpenFile};
        const GENERIC_READ: u32 = 0x8000_0000;
        /// The place, the size and the memory of such a read are whole
        /// sectors; no drive's are larger.
        const SECTOR: usize = 4096;
        // SAFETY: `file` is an open handle; the new one is ours alone.
        let handle = unsafe { ReOpenFile(self.file.as_raw_handle(), GENERIC_READ, FILE_SHARE_READ, FILE_FLAG_NO_BUFFERING) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return None;
        }
        // SAFETY: a handle we just opened and nobody else owns.
        let file = unsafe { std::fs::File::from_raw_handle(handle) };
        let skip = (offset % SECTOR as u64) as usize;
        let whole = (skip + size).next_multiple_of(SECTOR);
        let mut memory = vec![0u8; whole + SECTOR];
        let from = memory.as_ptr().align_offset(SECTOR);
        let out = &mut memory[from..from + whole];
        let mut done = 0;
        // (The file's last sector may be a part: the read that ends there gives less.)
        while done < skip + size {
            let n = file.seek_read(&mut out[done..], offset - skip as u64 + done as u64).ok()?;
            if n == 0 || (n % SECTOR != 0 && done + n < skip + size) {
                return None;
            }
            done += n;
        }
        Some(out[skip..skip + size].to_vec())
    }
}

static FILE_VTABLE: Methods<8> = Methods([
    missing::<0> as *const (),
    add_ref_instance::<File> as *const (),
    release::<File> as *const (),
    missing::<3> as *const (),
    missing::<4> as *const (),
    missing::<5> as *const (),
    missing::<6> as *const (),
    missing::<7> as *const (),
]);

// Status arrays.

struct StatusArray {
    entries: Box<[AtomicI32]>,
}

type Array = *mut Instance<StatusArray>;

/// The result of the requests before entry `index`: pending, the first
/// failure, or success.
extern "system" fn status_result(this: Array, index: u32) -> HRESULT {
    // SAFETY: an array we created and the title still holds.
    let entries = &unsafe { &*this }.state.entries;
    entries
        .get(index as usize)
        .map_or(E_INVALIDARG, |e| e.load(Ordering::Acquire))
}

/// The title polls this (entry 0, a `Sleep(1)` loop) and never
/// reads the result itself.
extern "system" fn is_complete(this: Array, index: u32) -> bool {
    let done = status_result(this, index) != E_PENDING;
    larp_gpu::threadpol::streaming::polled(!done);
    done
}

static STATUS_VTABLE: Methods<5> = Methods([
    missing::<0> as *const (),
    add_ref_instance::<StatusArray> as *const (),
    release::<StatusArray> as *const (),
    is_complete as *const (),   // 0x18
    status_result as *const (), // 0x20
]);

// Queues.

/// A queue object: its lane in the scheduler.
struct Queue {
    id: u64,
}

impl Drop for Queue {
    fn drop(&mut self) {
        close_lane(self.id);
    }
}

type QueueRef = *const Instance<Queue>;

/// Every queue's requests, run by a pool of workers.
struct Scheduler {
    lanes: Mutex<Lanes>,
    /// Requests to start, or staging space freed.
    work: Condvar,
    /// A request finished (for full queues and `close`).
    finished: Condvar,
    /// Where the streamer's reads wait to be unpacked, with [`readers`].
    places: Option<readers::Places>,
}

/// Priority weights per class (low, normal, high and real-time), as the
/// console's: about 10x per level, counted against request sizes.
const COST: [u64; 3] = [100, 10, 1];
/// The most reads that wait to be tried again before no further file read is
/// begun ([`Lanes::start`]): enough that a few refused ones hold nothing up,
/// and at five tries a second each no load on the PC.
const LATER_MOST: usize = 64;
/// The first queues the title makes are its streamer's (sub_1428CB7D0, sixteen in one loop); the next
/// one, made right after them with the same description, is the sound's.
const RING_QUEUES: u64 = 16;
/// The console's default staging buffer.
const STAGING: u64 = 32 << 20;

struct Lanes {
    lanes: HashMap<u64, Lane>,
    destinations: destinations::Destinations,
    next_id: u64,
    /// Submission order over all queues.
    next_seq: u64,
    /// Bytes of staging held by running requests, and the limit.
    staged: u64,
    staging: u64,
    /// The file reads running, and whether one more may ([`readers`]).
    more: readers::More,
    /// A start waited for staging space since the last finish.
    starved: bool,
    /// The read that waits for staging space at its turn, by its number, and the staging given to
    /// others since ([`Lanes::passes`]).
    blocked: Option<(u64, u64)>,
    /// Whether others go past it (`LARP_DSTORAGE_PASS`).
    pass: bool,
    /// Reads refused for want of system resources, each until its time. They
    /// hold no staging: what they have read of their source is all they keep.
    later: Vec<(Instant, Job)>,
    /// Weighted round robin: each class's virtual time (bytes × cost), and
    /// the time of the last start; within a class, the lane clock of the
    /// last start.
    clock: [u64; 3],
    now: u64,
    lane_now: [u64; 3],
    /// Whether the streamer's queues ([`Lane::ring`]) have one clock together, this one: among
    /// themselves the oldest read goes first, and the sound's queue has its turns beside all of them
    /// as beside one. A later batch gets what workers the oldest leaves idle. None starves: all
    /// before a batch are done some time, and nothing that comes later goes before it.
    oldest_first: bool,
    ring_clock: u64,
    /// The streamer's batches the title cannot take yet: queue, number of the status, and when it was
    /// submitted. It takes them from the front ([`Lanes::retire`]).
    ring: VecDeque<(u64, u64, Stamp)>,
}

/// A queue's requests in the scheduler.
struct Lane {
    class: usize,
    /// One of the streamer's queues, whose batches the title takes in the order it sent them: it asks
    /// for the oldest one's status alone (sub_1400065C0) and goes on to the next when that is done.
    ring: bool,
    capacity: usize,
    /// Bytes started, for round robin among the lanes of a class.
    clock: u64,
    /// Enqueued, not yet submitted.
    unsubmitted: Vec<Command>,
    /// Submitted, by sequence number: reads not started (with when they
    /// were submitted, and their destination: [`Command::Read`]), status
    /// entries not written, reads running, and failures not yet reported.
    reads: VecDeque<(u64, Queued, Stamp, Option<Destination>)>,
    statuses: VecDeque<(u64, Status)>,
    /// Reads running, each with its destination range if it names an
    /// address ([`Request::address_destination`]).
    running: BTreeMap<u64, Option<(usize, usize)>>,
    failures: BTreeMap<u64, HRESULT>,
    closed: bool,
}

// SAFETY: requests point into title memory, which stays valid until the
// title has seen them complete, and at our own files, which they hold a
// reference on; files and status arrays count their references atomically.
unsafe impl Send for Lane {}

/// A read a worker runs.
struct Job {
    lane: u64,
    seq: u64,
    /// Of one of the streamer's queues.
    ring: bool,
    request: Queued,
    /// Its destination ([`Command::Read`]), taken when it has run.
    into: Option<Destination>,
    staging: u64,
    queued: Stamp,
    /// Its file's bytes so far, its wait for a worker, and the time workers
    /// spent on it before this one.
    reading: Reading,
    waited: Option<Duration>,
    ran: Duration,
}

// SAFETY: as for `Lane`.
unsafe impl Send for Job {}

/// The scheduler, with its workers started on first use; `None` if not
/// even one worker could start.
fn scheduler() -> Option<&'static Scheduler> {
    static SCHEDULER: OnceLock<Option<Scheduler>> = OnceLock::new();
    static STARTED: std::sync::Once = std::sync::Once::new();
    let scheduler = SCHEDULER
        .get_or_init(|| Some(Scheduler::of(readers::split())))
        .as_ref()?;
    STARTED.call_once(|| {
        let asked = std::env::var("LARP_DSTORAGE_WORKERS")
            .or_else(|_| std::env::var("DARNER_DSTORAGE_WORKERS"))
            .ok()
            .and_then(|s| s.trim().parse::<usize>().ok())
            .map(|n| n.clamp(1, 64));
        let priority = std::env::var("LARP_DSTORAGE_PRIORITY").ok();
        let (workers, below_normal) =
            storage_workers_for(larp_gpu::threadpol::usable_processors(), asked.or(readers::split().map(|s| s.workers)), priority.as_deref());
        let young_below = give_way::asked(larp_gpu::threadpol::usable_processors()) && !below_normal && give_way::begin(workers);
        let started = (0..workers)
            .filter(|&i| {
                std::thread::Builder::new()
                    .name(format!("dstorage {i}"))
                    .spawn(move || work(scheduler, i, below_normal))
                    .is_ok()
            })
            .count();
        tracing::info!(workers = started, below_normal, young_below, unpacking_at_most = ?readers::split().map(|s| s.places), "dstorage: workers");
        larp_gpu::pager::needed::managed::install(stats::processor, crate::mousehook::loading);
        #[cfg(feature = "diagnostics")]
        larp_gpu::on_report(stats::report);
    });
    Some(scheduler)
}

impl Scheduler {
    #[cfg(test)]
    fn new() -> Scheduler {
        Scheduler::of(None)
    }

    fn of(split: Option<readers::Split>) -> Scheduler {
        Scheduler {
            places: split.map(|s| readers::Places::new(s.places, crate::mousehook::loading)),
            lanes: Mutex::new(Lanes {
                lanes: HashMap::new(),
                destinations: Default::default(),
                next_id: 0,
                next_seq: 0,
                staged: 0,
                staging: staging_override().unwrap_or(STAGING),
                more: readers::More::new(split.is_some()),
                starved: false,
                blocked: None,
                pass: passes_blocked(std::env::var("LARP_DSTORAGE_PASS").ok().as_deref()),
                later: Vec::new(),
                clock: [0; 3],
                now: 0,
                lane_now: [0; 3],
                oldest_first: larp_core::switch::on_or("LARP_DSTORAGE_OLDEST_FIRST", OLDEST_FIRST_DEFAULT),
                ring_clock: 0,
                ring: VecDeque::new(),
            }),
            work: Condvar::new(),
            finished: Condvar::new(),
        }
    }

    /// Wakes workers for `new` reads submitted: one for one. (A status needs none; in the
    /// workers' experiment the one woken may be one that takes none, so all are.)
    fn wake(&self, new: usize) {
        match new {
            _ if larp_gpu::storageworkers::counting() => self.work.notify_all(),
            0 => {}
            1 => self.work.notify_one(),
            _ => self.work.notify_all(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Lanes> {
        self.lanes.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Keeps BCPack requests' decoded bytes in `dir` (a folder of the cache)
/// across runs ([`store`]).
pub fn use_cache(dir: std::path::PathBuf) {
    store::open(dir);
}

/// Requests waiting for a worker and running, over every queue.
#[cfg(feature = "diagnostics")]
fn depth_now() -> (usize, usize) {
    let Some(scheduler) = scheduler() else {
        return (0, 0);
    };
    let lanes = scheduler.lock();
    lanes
        .lanes
        .values()
        .fold((0, 0), |(w, r), l| (w + l.reads.len(), r + l.running.len()))
}

/// How many storage workers a PC with `logical` processors gets, and whether they run below
/// normal priority. `asked` is `LARP_DSTORAGE_WORKERS`, that many; `priority` is
/// `LARP_DSTORAGE_PRIORITY`: `below` puts them below normal, else they run at normal.
///
/// On 12 processors or fewer: one each, at most 4. On an i3-10105 (8 threads) 4 workers served
/// the same bytes as 8 in half the workers' time, with fewer slow frames; on 6- and 8-core
/// processors a worker per thread took turns with the title's own threads for little more read
/// speed (ka1qux/clancy-larp 8d36fe3; victory-bogdy's 2 + 2 workers, 43.7 to 15.9 hitches a
/// minute on a Ryzen 5 3600X). On more than 12: 12 workers. One per processor took them all.
///
/// At normal on every PC: with every processor busy, reads below normal wait for one. In
/// 1.0.11 and 1.0.12 they were below normal on more than 12 processors, to leave those to the
/// threads the frame waits for. larp had given that up (97678cb3c, #233): on 6 threads reads
/// stood in line for up to 0.2 s and scripted lines and messages came too late.
fn storage_workers_for(logical: usize, asked: Option<usize>, priority: Option<&str>) -> (usize, bool) {
    let workers = asked.unwrap_or(match logical.max(1) {
        logical @ ..=12 => logical.min(4),
        _ => 12,
    });
    (workers, priority.is_some_and(|p| p.trim().eq_ignore_ascii_case("below")))
}

#[cfg(test)]
#[test]
fn small_processors_get_four_storage_workers_and_large_ones_twelve() {
    for (logical, workers) in [(0, 1), (3, 3), (8, 4), (12, 4), (13, 12), (16, 12), (32, 12)] {
        assert_eq!(storage_workers_for(logical, None, None), (workers, false), "{logical}");
    }
}

#[cfg(test)]
#[test]
fn storage_workers_run_at_normal_priority_unless_below_is_asked_for() {
    for asked in [None, Some(12)] {
        assert_eq!(storage_workers_for(32, asked, Some("normal")), (12, false));
        assert_eq!(storage_workers_for(32, asked, Some("")), (12, false));
        assert_eq!(storage_workers_for(32, asked, Some(" Below ")), (12, true));
    }
    assert_eq!(storage_workers_for(8, None, Some("below")), (4, true));
    assert_eq!(storage_workers_for(32, Some(32), None), (32, false));
    assert_eq!(storage_workers_for(8, Some(8), None), (8, false));
}

/// A worker, numbered `index` from 0: runs the next read of the most deserving queue.
fn work(scheduler: &'static Scheduler, index: usize, below_normal: bool) {
    larp_core::stack::commit();
    if below_normal {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
        // SAFETY: this thread's own priority.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    }
    // (After its own priority: that is the base `LARP_FRAME_THREADS` goes back to.)
    larp_gpu::threadpol::tag(larp_gpu::threadpol::Role::Background);
    let counting = larp_gpu::storageworkers::counting();
    stats::worker();
    give_way::worker();
    let mut lanes = scheduler.lock();
    loop {
        // The storage workers' experiment (`LARP_DSTORAGE_WORKERS_ALTERNATE`) may have this
        // worker take no reads for now: it looks again at the next wake or soon after.
        if !larp_gpu::storageworkers::may_take(index) {
            lanes = scheduler
                .work
                .wait_timeout(lanes, std::time::Duration::from_millis(50))
                .map_or_else(|e| e.into_inner().0, |(lanes, _)| lanes);
            continue;
        }
        let now = Instant::now();
        let Some(mut job) = lanes.start(now) else {
            lanes = match lanes.next_due(now) {
                Some(due) => scheduler.work.wait_timeout(lanes, due - now).unwrap_or_else(|e| e.into_inner()).0,
                None => scheduler.work.wait(lanes).unwrap_or_else(|e| e.into_inner()),
            };
            continue;
        };
        if !lanes.later.is_empty() {
            // (This worker may be the one that kept the time for them.)
            scheduler.work.notify_one();
        }
        drop(lanes);
        let waited = *job.waited.get_or_insert_with(|| {
            stats::started(job.queued);
            job.queued.elapsed()
        });
        give_way::runs(job.queued, waited);
        let began = Instant::now();
        let mut result = guarded(&job.request, "running the request", || {
            let place = || scheduler.places.as_ref().filter(|_| job.ring).map(|p| p.take(job.seq));
            execute(&job.request, job.into.as_ref(), &mut job.reading, &place)
        });
        job.ran += began.elapsed();
        if let Some(delay) = job.reading.later.take() {
            lanes = scheduler.lock();
            match lanes.put_back(job, Instant::now() + delay) {
                Ok(()) => {
                    if std::mem::take(&mut lanes.starved) {
                        scheduler.work.notify_all();
                    } else {
                        // One that waits without a time takes this one's.
                        scheduler.work.notify_one();
                    }
                    continue;
                }
                // Its queue was closed meanwhile: it ends as it stands.
                Err(closed) => job = *closed,
            }
            drop(lanes);
        }
        if counting {
            larp_gpu::storageworkers::served(u64::from(job.request.destination_size), waited, job.ran);
        }
        // A read into a mip handle's transient buffer: its bytes are in
        // (or failed), and the buffer it completes is detiled and its copy
        // queued here, before the status entry after it is written
        // (`Lanes::finish`): a view the title writes after the status never
        // names a level whose copy is not queued. Its hold on the buffer's
        // memory goes with it.
        let texture = matches!(job.into.as_ref().map(Destination::place), Some(Where::Buffer));
        if let Some(into) = job.into.take() {
            let ok = result.is_ok();
            let landed = guarded(&job.request, "landing the mip level", || {
                into.landed(ok);
                Ok(Served::Failed)
            });
            if landed.is_err() && ok {
                result = Err(WORKER_PANICKED);
            }
        }
        let how = *result.as_ref().unwrap_or(&Served::Failed);
        stats::finished(&job.request, how);
        let spent = stats::served(&job.request, how, waited, job.ran);
        trace::read(|| trace::Read {
            queue: job.lane,
            number: job.seq,
            file: file_id(&job.request).map_or(0, store::FileId::path_hash),
            offset: job.request.offset,
            packed: job.request.source_size,
            size: job.request.destination_size,
            options: job.request.options,
            texture,
            waited,
            ran: job.ran,
            spent,
        });
        if crate::lgx::on() {
            lgx_gpu::counters::bump(lgx_gpu::counters::Counter::StreamLanded);
        }
        // Before the title can see the read complete, and outside the
        // scheduler's lock: a file it has let go of closes here.
        job.request.let_go();
        lanes = scheduler.lock();
        lanes.finish(&job, result.map(drop));
        if std::mem::take(&mut lanes.starved) {
            scheduler.work.notify_all();
        }
        scheduler.finished.notify_all();
    }
}

/// `run` with a panic caught: the request fails ([`WORKER_PANICKED`], said
/// once per kind of step) and the worker goes on to its `finish`. `run` holds
/// no scheduler lock and only reads the job, so unwinding out of it leaves
/// nothing of the scheduler held. From larpcity/larp 4c51d5324 (#4371).
fn guarded(request: &Request, doing: &'static str, run: impl FnOnce() -> Result<Served, HRESULT>) -> Result<Served, HRESULT> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)) {
        Ok(result) => result,
        Err(panic) => {
            let message = panic
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("(not a string)");
            tracing::error!(
                doing,
                offset = request.offset,
                destination_size = request.destination_size,
                source_size = request.source_size,
                panic = message,
                "dstorage: a worker panicked; that request fails and the worker goes on"
            );
            Err(WORKER_PANICKED)
        }
    }
}

impl Lanes {
    /// Starts the next read of the class with the least virtual time, from
    /// its lane that has started the fewest bytes, if the staging buffer
    /// has room for it (or nothing else holds any); where it has not, the
    /// first of another queue's that may go past it ([`Lanes::passes`]). A
    /// read that was put back goes first once its time has come
    /// ([`Lanes::put_back`]).
    fn start(&mut self, now: Instant) -> Option<Job> {
        if let Some(job) = self.again(now) {
            return Some(job);
        }
        // With many put back the PC has no resources for files: no further
        // ones are begun, whose own time to be refused in would run.
        let full = self.later.len() >= LATER_MOST;
        let may = |l: &Lane| l.reads.front().is_some_and(|r| !full || r.1.options & MEMORY_SOURCE != 0);
        let busy = || self.lanes.iter().filter(|(_, l)| may(l));
        let (oldest_first, ring_clock) = (self.oldest_first, self.ring_clock);
        let clock_of = |l: &Lane| if oldest_first && l.ring { ring_clock } else { l.clock };
        let (_, class) = busy().map(|(_, l)| (self.clock[l.class], l.class)).min()?;
        let (_, turn, mut id) = busy()
            .filter(|(_, l)| l.class == class)
            .filter_map(|(&id, l)| Some((clock_of(l), l.reads.front()?.0, id)))
            .min()?;
        if self.has_staging(staging_bytes(&self.lanes.get(&id)?.reads.front()?.1)) {
            self.blocked = None;
        } else {
            // (Whoever finds nothing now looks again at the next finish.)
            self.starved = true;
            if self.blocked.is_none_or(|b| b.0 != turn) {
                self.blocked = Some((turn, 0));
            }
            let past = busy()
                .filter_map(|(&id, l)| {
                    let (seq, request, ..) = l.reads.front()?;
                    self.passes(staging_bytes(request)).then_some((self.clock[l.class], l.class, clock_of(l), *seq, id))
                })
                .min();
            let Some((.., other)) = past else {
                stats::refused();
                return None;
            };
            id = other;
        }
        if !self.more.may(buffer_bytes(&self.lanes.get(&id)?.reads.front()?.1)) {
            self.starved = true;
            return None;
        }
        let lane = self.lanes.get_mut(&id)?;
        let class = lane.class;
        let staging = staging_bytes(&lane.reads.front()?.1);
        if let Some(blocked) = &mut self.blocked {
            blocked.1 += staging;
        }
        let (seq, request, queued, into) = lane.reads.pop_front()?;
        lane.running.insert(seq, request.address_destination());
        self.staged += staging;
        self.more.begun(buffer_bytes(&request));
        let size = u64::from(request.destination_size.max(request.source_size)).max(1);
        self.now = self.clock[class];
        self.clock[class] += size * COST[class];
        let clock = if self.oldest_first && lane.ring { &mut self.ring_clock } else { &mut lane.clock };
        self.lane_now[class] = *clock;
        *clock += size;
        Some(Job {
            lane: id,
            seq,
            ring: lane.ring,
            request,
            into,
            staging,
            queued,
            reading: Reading::default(),
            waited: None,
            ran: Duration::ZERO,
        })
    }

    /// Whether the staging buffer has room for `bytes` more, or nothing else holds any.
    fn has_staging(&self, bytes: u64) -> bool {
        bytes == 0 || self.staged == 0 || self.staged + bytes <= self.staging
    }

    /// Whether a read that takes `bytes` of the staging buffer may go past the one that waits for
    /// room in it: one that takes none always (it holds nothing the other waits for), any other
    /// where there is room, until such had half the buffer in all: the one that waits would else
    /// never find it empty enough. Only the first read of a queue is ever asked about, so those of
    /// one queue start in their order, and a status is written once all before it in its own queue
    /// have finished ([`Lane::flush`]), whatever went past in others.
    fn passes(&self, bytes: u64) -> bool {
        let given = self.blocked.map_or(0, |b| b.1);
        self.pass && (bytes == 0 || self.has_staging(bytes) && given + bytes <= self.staging / 2)
    }

    /// The read put back whose time came first, if one's has by `now` and
    /// the staging buffer has room for it.
    fn again(&mut self, now: Instant) -> Option<Job> {
        let (at, _) = self.later.iter().enumerate().filter(|(_, l)| l.0 <= now).min_by_key(|(_, l)| l.0)?;
        let staging = self.later[at].1.staging;
        if self.staged > 0 && self.staged + staging > self.staging {
            self.starved = true;
            return None;
        }
        let buffer = buffer_bytes(&self.later[at].1.request);
        if !self.more.may(buffer) {
            self.starved = true;
            return None;
        }
        self.staged += staging;
        self.more.begun(buffer);
        // (Reads that were not begun for so many may be: the next finish says so.)
        self.starved |= self.later.len() >= LATER_MOST;
        Some(self.later.swap_remove(at).1)
    }

    /// When the next read put back is to be tried, past `now`. (One whose
    /// time has come waits for staging space, which a finish gives.)
    fn next_due(&self, now: Instant) -> Option<Instant> {
        self.later.iter().map(|l| l.0).filter(|&due| due > now).min()
    }

    /// `job` is to be tried again at `due`. Its queue has it as running
    /// still. `Err`: that was closed.
    fn put_back(&mut self, job: Job, due: Instant) -> Result<(), Box<Job>> {
        if self.lanes.get(&job.lane).is_none_or(|l| l.closed) {
            return Err(Box::new(job));
        }
        self.staged -= job.staging;
        self.more.over(buffer_bytes(&job.request));
        self.later.push((due, job));
        static SAID: Mutex<Option<Instant>> = Mutex::new(None);
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        if said.is_none_or(|at| at.elapsed() >= Duration::from_secs(60)) {
            *said = Some(Instant::now());
            tracing::warn!(
                reads = self.later.len(),
                "dstorage: Windows has no resources for a read of the game's files (error 1450, near the limits of the PC's \
                 memory): it is tried again for up to {} s, and the other reads go on (said at most once a minute)",
                RESOURCE_RETRY_DEADLINE.as_secs()
            );
        }
        Ok(())
    }

    /// Takes out the reads of queue `id` that were put back, no longer
    /// running.
    fn drop_later(&mut self, id: u64) -> Vec<Job> {
        let (gone, kept) = std::mem::take(&mut self.later).into_iter().partition(|(_, job)| job.lane == id);
        self.later = kept;
        let gone: Vec<(Instant, Job)> = gone;
        for (_, job) in &gone {
            if let Some(dest) = self.lanes.get_mut(&id).and_then(|l| l.running.remove(&job.seq)) {
                self.destinations.remove(dest);
            }
        }
        gone.into_iter().map(|(_, job)| job).collect()
    }

    fn finish(&mut self, job: &Job, result: Result<(), HRESULT>) {
        self.staged -= job.staging;
        self.more.over(buffer_bytes(&job.request));
        if let Some(lane) = self.lanes.get_mut(&job.lane) {
            if let Some(dest) = lane.running.remove(&job.seq) { self.destinations.remove(dest); }
            if let Err(hr) = result {
                lane.failures.insert(job.seq, hr);
            }
            lane.flush();
        }
        self.retire();
    }

    /// Takes out the streamer's batches the title may take now: the oldest, and those behind it, as
    /// far as their status is written.
    fn retire(&mut self) {
        while let Some(&(id, seq, submitted)) = self.ring.front() {
            if self.lanes.get(&id).is_some_and(|l| l.statuses.front().is_some_and(|s| s.0 <= seq)) {
                return;
            }
            self.ring.pop_front();
            larp_gpu::threadpol::streaming::batch_done();
            stats::batch(submitted.elapsed());
            trace::batch(id, seq, submitted.elapsed());
        }
    }

    /// Moves a queue's enqueued commands to the workers (on the title's
    /// Submit, or because the queue fills).
    /// How many reads that adds.
    fn submit(&mut self, id: u64) -> usize {
        let Some((class, ring)) = self.lanes.get(&id).map(|l| (l.class, l.ring)) else {
            return 0;
        };
        // A class that had nothing waiting starts from now, not from the
        // credit it left behind.
        if !self
            .lanes
            .values()
            .any(|l| l.class == class && !l.reads.is_empty())
        {
            self.clock[class] = self.clock[class].max(self.now);
        }
        // (Asked for the streamer's queues alone, and only where their oldest batch goes first.)
        let in_ring = self.oldest_first && ring;
        let ring_idle = in_ring && self.lanes.values().all(|l| !l.ring || l.reads.is_empty());
        let Some(lane) = self.lanes.get_mut(&id) else {
            return 0;
        };
        let before = lane.reads.len();
        if in_ring {
            if ring_idle {
                self.ring_clock = self.ring_clock.max(self.lane_now[class]);
            }
        } else if before == 0 {
            lane.clock = lane.clock.max(self.lane_now[class]);
        }
        let now = Stamp::now();
        for command in std::mem::take(&mut lane.unsubmitted) {
            let seq = self.next_seq;
            self.next_seq += 1;
            match command {
                Command::Read(request, into) => lane.reads.push_back((seq, request, now, into)),
                Command::Status(mut status) => {
                    status.submitted = now;
                    if lane.ring {
                        self.ring.push_back((id, seq, now));
                    }
                    lane.statuses.push_back((seq, status));
                }
            }
        }
        lane.flush();
        let new = lane.reads.len() - before;
        self.retire();
        stats::depth(self.lanes.values().map(|l| l.reads.len()).sum());
        new
    }
}

impl Lane {
    fn new(priority: i8, capacity: u16) -> Lane {
        Lane {
            class: priority.clamp(-1, 1).wrapping_add(1) as usize,
            ring: false,
            capacity: usize::from(capacity),
            clock: 0,
            unsubmitted: Vec::new(),
            reads: VecDeque::new(),
            statuses: VecDeque::new(),
            running: BTreeMap::new(),
            failures: BTreeMap::new(),
            closed: false,
        }
    }

    /// Requests and status entries held, submitted or not.
    fn entries(&self) -> usize {
        self.unsubmitted.len() + self.reads.len() + self.statuses.len() + self.running.len()
    }

    /// Writes the status entries whose earlier reads have all finished.
    fn flush(&mut self) {
        while let Some(&(seq, _)) = self.statuses.front() {
            let waiting = self.reads.front().map(|r| r.0);
            if waiting.into_iter().chain(self.running.first_key_value().map(|r| *r.0)).any(|s| s < seq) {
                return;
            }
            let Some((_, status)) = self.statuses.pop_front() else {
                return;
            };
            let later = self.failures.split_off(&seq);
            let first = std::mem::replace(&mut self.failures, later)
                .into_values()
                .next();
            status
                .entry()
                .store(first.unwrap_or(S_OK), Ordering::Release);
            stats::status_written(status.submitted);
            if crate::lgx::on() {
                lgx_gpu::counters::bump(lgx_gpu::counters::Counter::StreamCompleted);
            }
        }
    }
}

/// Whether a request's data is BCPack.
fn is_packed(request: &Request) -> bool {
    request.options & BCPACK != 0
}

/// Staging bytes a request holds while it runs: what it buffers between
/// the file and the destination. Raw reads go straight to their
/// destination, memory sources need none (as on the console).
fn staging_bytes(request: &Request) -> u64 {
    let buffered = request.options & (ZLIB | BCPACK) != 0;
    if buffered && request.options & MEMORY_SOURCE == 0 {
        u64::from(request.source_size)
    } else {
        0
    }
}

/// The buffer a request's file is read into: every one has it, also what is not packed. 0: from memory.
fn buffer_bytes(request: &Request) -> u64 {
    if request.options & MEMORY_SOURCE == 0 { u64::from(request.source_size) } else { 0 }
}

/// Ends a queue: what was not started is dropped, and this waits for the
/// reads already running (they write title memory). One that was put back to
/// be tried again is dropped as well: nothing of it is written yet.
fn close_lane(id: u64) {
    if let Some(scheduler) = scheduler() {
        close_lane_of(scheduler, id);
    }
}

fn close_lane_of(scheduler: &Scheduler, id: u64) {
    let mut lanes = scheduler.lock();
    let Lanes { lanes: queues, destinations, .. } = &mut *lanes;
    let Some(lane) = queues.get_mut(&id) else {
        return;
    };
    lane.closed = true;
    // (Dropped at the end, without the lock: their files may close.)
    let mut dropped = Vec::new();
    for command in lane.unsubmitted.drain(..) {
        if let Command::Read(r, into) = command {
            destinations.remove(r.address_destination());
            dropped.push((r, into));
        }
    }
    for (_, r, _, into) in lane.reads.drain(..) {
        destinations.remove(r.address_destination());
        dropped.push((r, into));
    }
    lane.statuses.clear(); // releases their arrays
    dropped.extend(lanes.drop_later(id).into_iter().map(|job| (job.request, job.into)));
    while lanes.lanes.get(&id).is_some_and(|l| !l.running.is_empty()) {
        lanes = scheduler
            .finished
            .wait(lanes)
            .unwrap_or_else(|e| e.into_inner());
    }
    lanes.lanes.remove(&id);
    scheduler.finished.notify_all();
    drop(lanes);
    for (r, into) in dropped {
        not_run(into);
        drop(r);
    }
}

/// A read that will never run, of a queue that was closed: a mip level that waits for its bytes
/// is told that they do not come, or it would wait for good.
fn not_run(into: Option<Destination>) {
    if let Some(into) = into {
        into.landed(false);
    }
}

/// A read request as the title builds it, 0x48 bytes.
#[repr(C)]
#[derive(Clone, Copy)]
struct Request {
    options: u64,
    /// An address, or with `PAGE_DESTINATION` an array of 64 KiB page
    /// numbers (such a request fails, [`execute`]).
    destination: *mut c_void,
    /// With `PAGE_DESTINATION`, the low 16 bits are where in the first page
    /// the destination starts.
    _page_offset: u64,
    destination_size: u32,
    /// Our file object, or with `MEMORY_SOURCE` an address.
    source: *const c_void,
    offset: u64,
    source_size: u32,
    /// Compressed size between two decompression stages; unused here.
    intermediate_size: u32,
    /// Matched by cancellation; the title leaves it 0.
    tag: u64,
    name: *const c_char,
}

impl Request {
    /// The range of title memory the read writes, if it names it by address
    /// (not with `PAGE_DESTINATION`).
    fn address_destination(&self) -> Option<(usize, usize)> {
        (self.options & PAGE_DESTINATION == 0).then_some((self.destination as usize, self.destination_size as usize))
    }

    /// Our file object the read is from: none for a memory source, and for
    /// requests that fail for their options (their source may be anything).
    fn file(&self) -> Option<*mut Instance<File>> {
        (self.options & !(ZLIB | BCPACK) == 0 && !self.source.is_null()).then(|| self.source.cast_mut().cast())
    }
}

/// A request from its enqueue until it has run or is dropped. It holds a
/// reference on its file: the title may release the file with reads still
/// queued. (Found by larp, 45a1509f8.)
struct Queued {
    request: Request,
    file: Option<*mut Instance<File>>,
}

impl Queued {
    fn new(request: Request) -> Queued {
        let file = request.file();
        if let Some(file) = file {
            add_ref_instance(file);
        }
        Queued { request, file }
    }

    /// Gives the reference back; the file is not read after.
    fn let_go(&mut self) {
        if let Some(file) = self.file.take() {
            release(file);
        }
    }
}

impl Drop for Queued {
    fn drop(&mut self) {
        self.let_go();
    }
}

impl std::ops::Deref for Queued {
    type Target = Request;

    fn deref(&self) -> &Request {
        &self.request
    }
}

/// Whether a read the layer serves, enqueued and not finished or dropped,
/// writes title memory in `[at, at + len)` by address: the streaming
/// allocator's question before it hands a released block out again
/// (`larp_gpu::pager` `install`).
pub fn destination_in_flight(at: usize, len: usize) -> bool {
    let Some(scheduler) = scheduler() else {
        return false;
    };
    scheduler.lock().destinations.meets(at, len)
}

// Request options.
/// Inflate zlib (RFC 1950) data.
const ZLIB: u64 = 1;
/// Bits 1-4: decode BCPack data of this BC format number (0: none).
const BCPACK: u64 = 0xf << 1;
/// The destination is physical pages: the title's streaming pager's pool
/// named its pages so, and it does not run (`larp_gpu::pager`), so every
/// read names its destination by address. A request with it fails, said
/// once ([`execute`]).
const PAGE_DESTINATION: u64 = 1 << 21;
const MEMORY_SOURCE: u64 = 1 << 22;
// Bits 5-20 select a further transform, bit 23 a source in physical pages;
// The title's packages need neither, so requests with them fail.

enum Command {
    /// A read, with where its address destination lies, asked at its
    /// enqueue (`larp_gpu::mips::destination`; none for page
    /// destinations): from then on the request names that memory, and one
    /// in a mip handle's transient buffer holds the buffer's memory until
    /// the request has run (`larp_gpu::mips::landed`) or is dropped
    /// unrun (a queue closed: [`not_run`]).
    Read(Queued, Option<Destination>),
    Status(Status),
}


/// A status entry to write, holding a reference on its array.
struct Status {
    array: Array,
    index: u32,
    /// When the title submitted it.
    submitted: Stamp,
}

impl Drop for Status {
    fn drop(&mut self) {
        release(self.array);
    }
}

impl Status {
    fn entry(&self) -> &AtomicI32 {
        // SAFETY: we hold a reference; the index was checked when enqueued.
        &unsafe { &*self.array }.state.entries[self.index as usize]
    }
}

extern "system" fn enqueue_request(this: QueueRef, request: *const Request) {
    // SAFETY: the title passes its request (null tolerated).
    let Some(&request) = (unsafe { request.as_ref() }) else {
        return;
    };
    // lgx: no mip handles; every address destination is title memory, unless the stream's handles are on.
    let lgx = crate::lgx::on();
    let stream = crate::lgx::stream_on();
    if lgx {
        lgx_gpu::counters::bump(lgx_gpu::counters::Counter::StreamIssued);
    }
    let into = request.address_destination().map(|(at, len)| {
        if stream {
            Destination::Stream(lgx_gpu::stream::facade::facade().destination(at, len))
        } else if lgx {
            Destination::title()
        } else {
            Destination::Layer(larp_gpu::mips::destination(at, len))
        }
    });
    queue(this, Command::Read(Queued::new(request), into));
}

extern "system" fn enqueue_status(this: QueueRef, array: Array, index: u32) {
    // SAFETY: the title passes an array we created (null tolerated).
    let Some(entries) = (unsafe { array.as_ref() }).map(|a| &a.state.entries) else {
        return;
    };
    let Some(entry) = entries.get(index as usize) else {
        tracing::warn!(index, "dstorage: status entry out of range");
        return;
    };
    entry.store(E_PENDING, Ordering::Release);
    add_ref_instance(array);
    queue(
        this,
        Command::Status(Status {
            array,
            index,
            submitted: Stamp::now(),
        }),
    );
}

/// Adds a command to the queue; blocks while the queue is full. A queue's
/// requests start at the title's Submit and not before.
///
/// The title fills a batch of up to 4,095 requests into a queue of 4,159
/// (`g_xmem_stream_batch_request_limit` 4095, set by sub_1428CB7D0; the
/// queue line in the log says its capacity) and only at its own Submit
/// (`xmem_pager_submit_vfn` 0x1400E88F0) makes their destinations: first
/// `xmem_pager_flush` 0x140F2C470 maps the batch's pages in its CPU window
/// (`XMemMapPhysicalPagesScatter`) and its GPU window (the page-mapping
/// copies) and writes each mapped page's physical frame into
/// `g_xmem_pager_page_frames` (`xmem_pager_set_page_frame` 0x1455AA6A0,
/// called only there), the array a page-destination request names; then
/// it enqueues the status entry and submits. A request started before
/// that reads the page array of the last mapping of those pages (no code
/// clears an entry when a page is unmapped: `xmem_pager_take_page_frame`
/// 0x14221BA60 leaves it) or zeros (`filled`), and an address destination
/// in the CPU window is written before its pages are mapped there: the
/// bytes go to the pages of the range's previous owner, and the pages the
/// title's resource gets keep what they held. The title sees the request
/// complete all the same and places the resource.
///
/// A queue submits on its own only when it is full and the title could
/// otherwise wait for room forever (never with the title's batches, which
/// fit).
fn queue(this: QueueRef, command: Command) {
    // SAFETY: a queue we created and the title still holds.
    let id = unsafe { &*this }.state.id;
    let Some(scheduler) = scheduler() else {
        return;
    };
    let mut lanes = scheduler.lock();
    loop {
        let Some(lane) = lanes.lanes.get(&id).filter(|l| !l.closed) else {
            drop(lanes);
            if let Command::Read(_, into) = command {
                not_run(into);
            }
            return; // closed: dropped (a status releases its array)
        };
        // One slot stays free, as the console's count of empty slots says.
        if lane.entries() + 1 < lane.capacity.max(2) {
            break;
        }
        // Full with commands the title has not submitted: nothing would
        // ever make room. They go now.
        if !lane.unsubmitted.is_empty() {
            let new = lanes.submit(id);
            scheduler.wake(new);
            continue;
        }
        lanes = scheduler
            .finished
            .wait(lanes)
            .unwrap_or_else(|e| e.into_inner());
    }
    let Lanes { lanes: queues, destinations, .. } = &mut *lanes;
    let Some(lane) = queues.get_mut(&id) else {
        return;
    };
    if let Command::Read(r, _) = &command { destinations.add(r.address_destination()); }
    lane.unsubmitted.push(command);
}

extern "system" fn submit(this: QueueRef) {
    let _zone = larp_tracy::zone!("dstorage: the title submits");
    // SAFETY: as above.
    let id = unsafe { &*this }.state.id;
    let Some(scheduler) = scheduler() else {
        return;
    };
    let mut lanes = scheduler.lock();
    let pending = lanes.lanes.get(&id).map_or(0, |l| l.unsubmitted.len());
    tracing::trace!(commands = pending, "dstorage: submit");
    let new = lanes.submit(id);
    scheduler.wake(new);
}

/// Ends the queue whatever its reference count: what was not started never
/// completes, and this returns once the reads already running have
/// finished. The title calls this, not `Release`.
extern "system" fn close(this: QueueRef) {
    // SAFETY: as above.
    close_lane(unsafe { &*this }.state.id);
}

/// Says why a request failed, and the file it read (by the path the title
/// opened it with); its result.
fn fail(request: &Request, hr: HRESULT, why: &str) -> HRESULT {
    let from_file = request.options & MEMORY_SOURCE == 0 && !request.source.is_null();
    let file = if from_file {
        file_id(request).map_or("(a file the host could not read the size of)", store::FileId::path)
    } else {
        "(memory)"
    };
    let note = damage_note(hr, from_file, why);
    if !note.is_empty() {
        larp_loader::note_damaged_file(file, request.offset);
    }
    tracing::warn!(
        options = format_args!("{:#x}", request.options),
        file,
        offset = request.offset,
        source_size = request.source_size,
        destination_size = request.destination_size,
        intermediate_size = request.intermediate_size,
        tag = request.tag,
        name = text(request.name),
        hr = format_args!("{:#010x}", hr as u32),
        "dstorage: request failed: {why}{note}"
    );
    hr
}

/// What failed at the zlib stage ([`fail`]'s `why`).
const ZLIB_STAGE: &str = "zlib";

/// What a failure says of the game file it read: zlib data that does not
/// inflate, or a file that ends before the read, is a damaged or cut-short
/// copy (a download that did not finish, a bad disk). The title stops at
/// what it builds from the bytes: a player's levels.rpf had a block at
/// 18222034960 that does not inflate, and the title broke 70 ms later at
/// its check of a loaded resource's pointers (+0x4da6315,
/// gabztoo/LumeGX-RDNA1 #14); the same block of a good copy inflates to the
/// size asked. BCPack's own errors may be the decoder's: nothing said.
fn damage_note(hr: HRESULT, from_file: bool, why: &str) -> &'static str {
    match hr {
        INVALID_DATA if from_file && why == ZLIB_STAGE => {
            "; the game file's bytes there do not inflate: the file is most likely damaged (check the game's files, \
             or copy this one again)"
        }
        END_OF_FILE if from_file => {
            "; the game file ends before the read: it may be cut short (check the game's files, or copy this one \
             again)"
        }
        _ => "",
    }
}

#[cfg(test)]
#[test]
fn only_a_game_file_that_does_not_inflate_or_ends_early_is_called_damaged() {
    assert!(damage_note(INVALID_DATA, true, ZLIB_STAGE).contains("damaged"));
    assert!(damage_note(END_OF_FILE, true, "reading the source").contains("cut short"));
    // From memory, or a BCPack error (maybe the decoder's), or another result: nothing.
    assert_eq!(damage_note(INVALID_DATA, false, ZLIB_STAGE), "");
    assert_eq!(damage_note(END_OF_FILE, false, "copying"), "");
    assert_eq!(damage_note(INVALID_DATA, true, "bad BCPack block"), "");
    assert_eq!(damage_note(E_INVALIDARG, true, ZLIB_STAGE), "");
}

/// Reads, inflates and/or unpacks, and writes one request; how it was
/// served. With `reading` to be gone on with later ([`Reading::later`])
/// nothing is written and the failure is none: it is called again. What is to be unpacked waits for a
/// `place` first, with its source read and nothing held.
fn execute<'p>(
    request: &Request,
    into: Option<&Destination>,
    reading: &mut Reading,
    place: &dyn Fn() -> Option<readers::Place<'p>>,
) -> Result<Served, HRESULT> {
    let _zone = larp_tracy::zone!("dstorage: request", "{} B", request.destination_size);
    let options = request.options;
    let fail = |hr: HRESULT, why: &str| fail(request, hr, why);
    if options & PAGE_DESTINATION != 0 {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::error!(
                options = format_args!("{options:#x}"),
                destination_size = request.destination_size,
                name = text(request.name),
                "dstorage: requests that name their destination by physical pages are not supported: they fail \
                 with their destinations unwritten"
            );
        });
        return Err(E_NOTIMPL);
    }
    if options & !(ZLIB | BCPACK | MEMORY_SOURCE) != 0 {
        return Err(fail(E_NOTIMPL, "unsupported options"));
    }
    if request.source.is_null() || request.destination.is_null() {
        return Err(fail(E_INVALIDARG, "no source or destination"));
    }
    let bc = ((options & BCPACK) >> 1) as u8;
    let size = request.destination_size as usize;
    if options & (ZLIB | BCPACK) == 0 {
        if request.source_size > request.destination_size {
            return Err(fail(E_INVALIDARG, "source larger than destination"));
        }
        let size = request.source_size as usize;
        // A file read into a title address is the kernel's write, and the
        // kernel does not fault into the GPU side's guard: a block guarded
        // again between `kernel_write_begins` and the read (the guard over all
        // the views of a page protects other views from other threads) made
        // the read fail with ERROR_INVALID_USER_BUFFER, and the title stops
        // at the failed request (runs amd-C and amd-C2, seconds after the
        // world's first frame). It is read beside and copied in: our copy
        // faults into the guard like the title's own writes.
        let written = matches!(into.map(Destination::place), Some(Where::Title | Where::Buffer));
        let data = if written {
            match read_source(request, reading) {
                Err(hr) if reading.later.is_some() => return Err(hr),
                read => read.map_err(|hr| fail(hr, "copying"))?,
            }
        } else {
            Source::Title(&[])
        };
        return stats::timed(Phase::Write, || {
            into_destination(request, into, size, |out| {
                out.copy_from_slice(&data);
                Ok(size)
            })
        })
        .map(|()| Served::Plain)
        .map_err(|hr| fail(hr, "copying"));
    }
    let tables = if bc != 0 { Some(bcpack_tables()?) } else { None };
    // The store: a BCPack request from a file it holds is written from
    // there, through the same destination path as a decode.
    let wanted = store::wanted(request, file_id(request));
    let stored = wanted.as_ref().and_then(|w| stats::timed(Phase::Store, || stats::drive(stats::Drive::Store, || w.get())));
    if let (Some(wanted), Some(stored)) = (&wanted, stored) {
        let bytes = stored.bytes();
        if store::check() {
            let mut decoded = vec![0; size];
            let n = unpacked_source(request, bc, reading, place)
                .and_then(|(source, _place)| unpack(request, bc, tables, &source, &mut decoded))
                .ok();
            if reading.later.is_some() {
                return Err(E_PENDING);
            }
            wanted.checked(request, bytes, n.map(|n| &decoded[..n]));
        }
        let n = bytes.len().min(size);
        stats::timed(Phase::Write, || {
            into_destination(request, into, size, |out| {
                out[..n].copy_from_slice(&bytes[..n]);
                Ok(n)
            })
        })?;
        return Ok(Served::Stored);
    }
    let (source, place) = unpacked_source(request, bc, reading, place)?;
    let mut kept = None;
    stats::timed(Phase::Write, || {
        into_destination(request, into, size, |out| {
            let slow = lgx_gpu::mem::slow_to_read(out.as_ptr() as u64, out.len() as u64);
            in_fast_memory(slow, out, |out| {
                let n = unpack(request, bc, tables, &source, out)?;
                if let Some(wanted) = &wanted {
                    kept = stats::timed(Phase::Store, || wanted.keep(&out[..n]));
                }
                Ok(n)
            })
        })
    })?;
    drop(place);
    if let (Some(wanted), Some(kept)) = (wanted, kept) {
        wanted.put(kept);
    }
    tracing::trace!(
        options = format_args!("{options:#x}"),
        offset = request.offset,
        size,
        "dstorage: request done"
    );
    Ok(Served::Decoded)
}

/// Runs `make` on `out`, or, where the processor reads `out` slowly, on memory of this thread's, and what it made is
/// written to `out` once. An unpacker copies most of its output from what it has just written: into card memory a
/// thread unpacked 64 KiB in a second.
fn in_fast_memory(slow: bool, out: &mut [u8], make: impl FnOnce(&mut [u8]) -> Result<usize, HRESULT>) -> Result<usize, HRESULT> {
    /// The most a thread keeps for its next request; nearly all are of 64 KiB.
    const KEPT: usize = 1 << 20;
    thread_local! {
        static OWN: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    if !slow {
        return make(out);
    }
    OWN.with_borrow_mut(|own| {
        if own.len() < out.len() {
            own.resize(out.len(), 0);
        }
        let made = make(&mut own[..out.len()]);
        if let Ok(n) = made {
            out[..n].copy_from_slice(&own[..n]);
        }
        if own.len() > KEPT {
            *own = Vec::new();
        }
        made
    })
}

#[cfg(test)]
#[test]
fn what_is_unpacked_beside_reaches_the_destination_once_whole() {
    for len in [0usize, 5, 65_536, (1 << 20) + 7, 300] {
        let mut out = vec![0xa5; len + 3];
        let given = in_fast_memory(true, &mut out, |own| {
            assert_eq!(own.len(), len + 3);
            own[..len].fill(0x3c);
            Ok(len)
        });
        assert_eq!(given, Ok(len));
        assert!(out[..len].iter().all(|&b| b == 0x3c) && out[len..] == [0xa5; 3], "only what was made, {len}");
    }
    // A failure leaves the destination as it was.
    let mut out = [7u8; 16];
    assert_eq!(in_fast_memory(true, &mut out, |own| { own.fill(1); Err(INVALID_DATA) }), Err(INVALID_DATA));
    assert_eq!(out, [7; 16]);
    // Where reads are fast it is the destination itself.
    let at = out.as_ptr();
    assert_eq!(in_fast_memory(false, &mut out, |own| { assert_eq!(own.as_ptr(), at); Ok(16) }), Ok(16));
}

/// The store's name for a request's file (none for a memory source).
fn file_id(request: &Request) -> Option<&store::FileId> {
    // SAFETY: a file object we created; the request holds a reference on it
    // while it runs ([`Queued`]).
    unsafe { &*request.file()? }.state.id.as_ref()
}

/// A compressed request's source as the last stage takes it: read, and
/// with zlib before BCPack (the console's order) inflated; and the `place` its last stage is run at.
fn unpacked_source<P>(
    request: &Request,
    bc: u8,
    reading: &mut Reading,
    place: &dyn Fn() -> Option<P>,
) -> Result<(Source, Option<P>), HRESULT> {
    let source = match read_source(request, reading) {
        Err(hr) if reading.later.is_some() => return Err(hr),
        read => read.map_err(|hr| fail(request, hr, "reading the source"))?,
    };
    let place = place();
    if bc != 0 && request.options & ZLIB != 0 {
        let mut packed = vec![0; request.intermediate_size as usize];
        let n = inflate_again(request, &source, &mut packed)?;
        packed.truncate(n);
        return Ok((Source::Unpacked(packed), place));
    }
    Ok((source, place))
}

/// The last stage into `out` (the destination's size): BCPack with
/// `tables`, else zlib. Returns the bytes it produced.
fn unpack(request: &Request, bc: u8, tables: Option<&Tables>, source: &[u8], out: &mut [u8]) -> Result<usize, HRESULT> {
    give_way::unpacking(request.destination_size, || match tables {
        // (In pieces: the records of a whole texture would be twice its size.)
        Some(tables) => stats::timed(Phase::Unpack, || {
            stats::unpacking(|| bcpack::decode_chunked(bc, source, out, tables, UNPACK_BLOCKS))
        })
            .map(|()| out.len())
            .map_err(|e| fail(request, INVALID_DATA, &e.to_string())),
        None => inflate_again(request, source, out),
    })
}

/// Blocks unpacked in one go ([`unpack`]): 64 KiB of BC7.
const UNPACK_BLOCKS: usize = 4096;

/// [`inflate`] of a request's source. Where a file's bytes do not inflate they
/// are read once more, from the drive itself: Windows may hold them wrong in
/// memory (the PC's memory or a transfer that failed) with the file whole, and
/// the title stops at a failed request.
fn inflate_again(request: &Request, source: &[u8], out: &mut [u8]) -> Result<usize, HRESULT> {
    let failed = match inflate(source, out) {
        Ok(n) => return Ok(n),
        Err(hr) => hr,
    };
    let file = (request.options & MEMORY_SOURCE == 0).then(|| request.file()).flatten();
    if let Some(file) = file {
        // SAFETY: a file object we created; the request holds a reference on
        // it while it runs ([`Queued`]).
        let again = unsafe { &*file }.state.from_drive(request.offset, source.len());
        if let Some(again) = again.filter(|again| again != source)
            && let Ok(n) = inflate(&again, out)
        {
            tracing::warn!(
                file = file_id(request).map_or("", store::FileId::path),
                offset = request.offset,
                size = source.len(),
                "dstorage: a game file's bytes were wrong in memory and right on the drive: read again. The file is \
                 whole; the PC's memory or the drive's connection may be failing"
            );
            return Ok(n);
        }
    }
    Err(fail(request, failed, ZLIB_STAGE))
}

/// Inflates a zlib stream into `out`, returning the bytes written. A stream
/// that ends short of `out` passes: the title's chunks fill it exactly, and
/// nothing says that is required.
fn inflate(source: &[u8], out: &mut [u8]) -> Result<usize, HRESULT> {
    let _zone = larp_tracy::zone!("dstorage: inflate");
    stats::timed(Phase::Inflate, || {
        stats::inflating(|| {
            // What it refuses goes the usual way from the start: that says what is an error.
            match deflate::on().then(|| deflate::whole(source, out)).flatten() {
                Some(n) => Ok(n),
                None => inflate_into(source, out),
            }
        })
    })
}

fn inflate_into(source: &[u8], out: &mut [u8]) -> Result<usize, HRESULT> {
    thread_local! {
        static INFLATE: std::cell::RefCell<zlib_rs::Inflate> =
            std::cell::RefCell::new(zlib_rs::Inflate::new(true, 15));
    }
    INFLATE.with_borrow_mut(|state| {
        state.reset(true);
        // `Inflate::decompress` cannot distinguish a valid empty stream from
        // an insufficient buffer when `avail_out == 0`, so use a 1-byte scratch
        // destination and verify `written <= out_len` afterward.
        let out_len = out.len();
        let mut scratch = [0u8; 1];
        let dest = if out_len == 0 { &mut scratch[..] } else { out };
        let (mut in_pos, mut out_pos) = (0usize, 0usize);
        let status = loop {
            match state.decompress(
                &source[in_pos..],
                &mut dest[out_pos..],
                zlib_rs::InflateFlush::NoFlush,
            ) {
                Ok(zlib_rs::Status::StreamEnd) => break Ok(zlib_rs::Status::StreamEnd),
                Ok(zlib_rs::Status::Ok) => {
                    let next_in = state.total_in() as usize;
                    let next_out = state.total_out() as usize;
                    if next_in == in_pos && next_out == out_pos {
                        break Ok(zlib_rs::Status::BufError);
                    }
                    in_pos = next_in;
                    out_pos = next_out;
                }
                other => break other,
            }
        };
        let written = state.total_out() as usize;
        match status {
            Ok(zlib_rs::Status::StreamEnd) if written <= out_len => Ok(written),
            other => {
                tracing::debug!(?other, "dstorage: zlib stream");
                Err(INVALID_DATA)
            }
        }
    })
}

/// The BCPack format's constant tables, parsed once for the process. If
/// they do not parse every BCPack request fails: one warning, then debug.
fn bcpack_tables() -> Result<&'static Tables, HRESULT> {
    static TABLES: OnceLock<Result<Tables, String>> = OnceLock::new();
    static WARNED: AtomicBool = AtomicBool::new(false);
    match TABLES.get_or_init(load_bcpack_tables) {
        Ok(tables) => Ok(tables),
        Err(why) if !WARNED.swap(true, Ordering::Relaxed) => {
            tracing::warn!("dstorage: BCPack requests fail: {why}");
            Err(E_NOTIMPL)
        }
        Err(_) => {
            tracing::trace!("dstorage: BCPack request failed: no tables");
            Err(E_NOTIMPL)
        }
    }
}

/// The tables larp ships with.
fn load_bcpack_tables() -> Result<Tables, String> {
    Tables::builtin().map_err(|e| format!("the built-in BCPack tables: {e}"))
}

/// A request's source.
enum Source {
    /// The title's memory.
    Title(&'static [u8]),
    /// Read from the file.
    Read(readmem::Bytes),
    /// Inflated for the stage after ([`unpacked_source`]).
    Unpacked(Vec<u8>),
}

impl std::ops::Deref for Source {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            Source::Title(bytes) => bytes,
            Source::Read(bytes) => bytes,
            Source::Unpacked(bytes) => bytes,
        }
    }
}

/// A request's source: borrowed from memory, or read from the file.
fn read_source(request: &Request, reading: &mut Reading) -> Result<Source, HRESULT> {
    let _zone = larp_tracy::zone!("dstorage: read the source");
    let size = request.source_size as usize;
    if request.options & MEMORY_SOURCE != 0 {
        // SAFETY: the title's source holds `size` bytes until completion.
        let bytes = unsafe { std::slice::from_raw_parts(request.source.cast(), size) };
        return Ok(Source::Title(bytes));
    }
    stats::timed(Phase::Read, || read_file(request, size, reading)).map(Source::Read)
}

/// Win32 `ERROR_NO_SYSTEM_RESOURCES` (1450): transient kernel pool or MDL
/// exhaustion during a large or concurrent file read, near the PC's memory limits.
const ERROR_NO_SYSTEM_RESOURCES: i32 = 1450;

/// The smallest piece [`Reading`] splits a read into after
/// [`ERROR_NO_SYSTEM_RESOURCES`].
const MIN_READ_CHUNK: usize = 64 << 10;

/// The waits between [`ERROR_NO_SYSTEM_RESOURCES`] retries once a piece is
/// at or below [`MIN_READ_CHUNK`]; the last again and again.
const RESOURCE_RETRY_BACKOFFS: [Duration; 3] =
    [Duration::from_millis(10), Duration::from_millis(50), Duration::from_millis(200)];

/// The most one request spends retrying after [`ERROR_NO_SYSTEM_RESOURCES`].
/// A failed read ends the title (in a player's log 6 were refused past the
/// half second given before, and it stopped at the check of a loaded
/// resource's pointers, +0x4da6315); a late one is a texture that comes late.
const RESOURCE_RETRY_DEADLINE: Duration = Duration::from_secs(20);

/// A request's file bytes as far as they are read. A failed request stops the
/// title, so a transient [`ERROR_NO_SYSTEM_RESOURCES`] goes on from the first
/// unread byte: a piece over [`MIN_READ_CHUNK`] is halved, one at or below
/// it is retried after [`RESOURCE_RETRY_BACKOFFS`], within
/// [`RESOURCE_RETRY_DEADLINE`]. Any other error, a premature end of file or
/// a spent budget fails at once.
///
/// The waits are not made here: with `later` set the read is to be gone on
/// with after that time, and the worker does something else meanwhile.
///
/// After larpcity/larp 40614d5ee (#255); GPL-3.0-or-later.
#[derive(Default)]
struct Reading {
    /// Where the bytes go, and how many of them are in: what lies behind those is not the file's.
    memory: readmem::Memory,
    done: usize,
    /// The largest piece asked for, once one was refused.
    piece: Option<usize>,
    /// The last refusal, with no byte read since, and the time spent so.
    since: Option<Instant>,
    spent: Duration,
    splits: u32,
    retries: u32,
    /// Refused now: how long until the next try.
    later: Option<Duration>,
    /// Refused by a test until then ([`made_up`]); `None`: not asked yet.
    made_up: Option<Option<Instant>>,
}

impl Reading {
    /// The bytes that are in, once [`Reading::go_on`] had them all.
    fn taken(&mut self) -> readmem::Bytes {
        std::mem::take(&mut self.memory).bytes(std::mem::take(&mut self.done))
    }

    /// Reads on until `size` bytes from `offset` are in, or `later` is set
    /// (the error then is the refusal).
    fn go_on(
        &mut self,
        size: usize,
        offset: u64,
        mut read: impl FnMut(&mut [u8], u64) -> std::io::Result<usize>,
        now: impl Fn() -> Instant,
    ) -> Result<(), HRESULT> {
        let mut done = self.done;
        self.memory.holds(size, done);
        while done < size {
            let Some(at) = u64::try_from(done).ok().and_then(|n| offset.checked_add(n)) else {
                return Err(END_OF_FILE);
            };
            let want = (size - done).min(self.piece.unwrap_or(size));
            let got = read(self.memory.part(done, want), at);
            if let Some(since) = self.since.take() {
                self.spent += now().saturating_duration_since(since);
            }
            let error = match got {
                Ok(0) => return Err(END_OF_FILE),
                Ok(n) if n > want => return Err(E_FAIL),
                Ok(n) => {
                    done += n;
                    self.done = done;
                    continue;
                }
                Err(error) => error,
            };
            if error.raw_os_error() != Some(ERROR_NO_SYSTEM_RESOURCES) || self.spent >= RESOURCE_RETRY_DEADLINE {
                return Err(from_win32(&error));
            }
            self.since = Some(now());
            if want > MIN_READ_CHUNK {
                self.piece = Some((want / 2).max(MIN_READ_CHUNK));
                self.splits += 1;
                continue;
            }
            let delay = RESOURCE_RETRY_BACKOFFS[(self.retries as usize).min(RESOURCE_RETRY_BACKOFFS.len() - 1)];
            self.retries += 1;
            self.later = Some(delay.min(RESOURCE_RETRY_DEADLINE - self.spent));
            // (No more is kept than was read: the PC is short of memory.)
            self.memory.only(done);
            return Err(from_win32(&error));
        }
        if self.splits > 0 || self.retries > 0 {
            tracing::debug!(
                offset,
                size_bytes = size,
                chunk_bytes = self.piece,
                splits = self.splits,
                retries = self.retries,
                ms = self.spent.as_millis() as u64,
                "dstorage: a file read recovered after ERROR_NO_SYSTEM_RESOURCES"
            );
        }
        Ok(())
    }
}

/// For tests on a PC with memory enough (`LARP_TEST_READ_REFUSED=N`): every
/// Nth read of a file is refused for want of system resources for 5 s, until
/// what this returns.
fn made_up() -> Option<Instant> {
    static EVERY: OnceLock<Option<u32>> = OnceLock::new();
    static ASKED: AtomicU32 = AtomicU32::new(0);
    let every = (*EVERY.get_or_init(|| {
        std::env::var("LARP_TEST_READ_REFUSED").ok().and_then(|v| v.trim().parse().ok()).filter(|&n| n != 0)
    }))?;
    (ASKED.fetch_add(1, Ordering::Relaxed) % every == every - 1).then(|| Instant::now() + Duration::from_secs(5))
}

/// For tests on a PC with a fast drive (`LARP_TEST_READ_DELAY_US=N`): every read of a file takes so
/// much longer, as many as run side by side.
fn made_slow() {
    static DELAY: OnceLock<Option<Duration>> = OnceLock::new();
    let delay = *DELAY.get_or_init(|| {
        let us = std::env::var("LARP_TEST_READ_DELAY_US").ok().and_then(|v| v.trim().parse().ok()).filter(|&n| n != 0);
        us.map(|us: u64| Duration::from_micros(us.min(100_000)))
    });
    if let Some(delay) = delay {
        std::thread::sleep(delay);
    }
}

/// `size` bytes of the request's file from its offset, or on from where
/// `reading` stands.
fn read_file(request: &Request, size: usize, reading: &mut Reading) -> Result<readmem::Bytes, HRESULT> {
    // SAFETY: a file object we created; the request holds a reference on it
    // while it runs ([`Queued`]).
    let state = &unsafe { &*request.source.cast::<Instance<File>>() }.state;
    let until = *reading.made_up.get_or_insert_with(made_up);
    #[cfg(test)]
    let until = until.or_else(|| read_retry_tests::refused_for_good(request));
    let direct = state.direct.take(&state.file);
    let reader = if direct.is_none() { state.reader() } else { None };
    let file = reader.as_ref().unwrap_or(&state.file);
    let read = stats::drive(stats::Drive::Game, || {
        made_slow();
        reading.go_on(
            size,
            request.offset,
            |buf, at| match until {
                Some(until) if Instant::now() < until => Err(std::io::Error::from_raw_os_error(ERROR_NO_SYSTEM_RESOURCES)),
                _ => match &direct {
                    Some(direct) => state.direct.read(direct, file, buf, at),
                    None => file.seek_read(buf, at),
                },
            },
            Instant::now,
        )
    });
    if let Some(direct) = direct {
        state.direct.give_back(direct);
    }
    if let Some(reader) = reader {
        state.readers.lock().unwrap_or_else(|e| e.into_inner()).push(reader);
    }
    read.map(|()| reading.taken())
}

/// Runs `fill` on the destination's first `len` bytes; `fill` returns how
/// many it produced. GPU-visible destinations are host memory like the
/// rest (GPU address = CPU address), so the address is written in place.
/// `into` is where the destination lies, asked at the request's enqueue
/// ([`Command::Read`]). One inside a mip handle's transient buffer
/// (`larp_gpu::mips::read_into`) is the layer's own memory: written
/// there, with nothing announced. One that is a handle, or that runs past
/// such a buffer, is no memory to write: the request fails.
fn into_destination(
    request: &Request,
    into: Option<&Destination>,
    len: usize,
    fill: impl FnOnce(&mut [u8]) -> Result<usize, HRESULT>,
) -> Result<(), HRESULT> {
    let _zone = larp_tracy::zone!("dstorage: into the destination");
    match into.map(Destination::place) {
        Some(Where::Title) => {}
        Some(Where::Buffer) => {
            // SAFETY: the buffer holds the request's `destination_size`
            // bytes, at least `len`, and the request's hold keeps them until
            // it has run.
            let out = unsafe { std::slice::from_raw_parts_mut(request.destination.cast::<u8>(), len) };
            return fill(out).map(drop);
        }
        // (None: a page destination, which `execute` fails before.)
        Some(Where::Refused) | None => return Err(E_INVALIDARG),
    }
    // Opens the guarded blocks. `fill` writes from user mode (a file read is
    // read beside first, see `execute`), so a block guarded again meanwhile
    // faults into the guard instead of failing the write.
    super::d3d12x::kernel_write_begins(request.destination as usize, len);
    // SAFETY: the title's destination holds `destination_size` bytes, at
    // least `len`, and nothing else writes it until completion.
    let out = unsafe { std::slice::from_raw_parts_mut(request.destination.cast::<u8>(), len) };
    let done = fill(out);
    // The GPU side is told the bytes changed once they are in: `fill` reads
    // the file and decodes, and told before it a submission or a texture
    // drain that began meanwhile took the destination half written, with
    // nothing to tell it again. (After a failure too: part may be written.)
    super::d3d12x::kernel_wrote(request.destination as usize, len);
    // lgx: textures in the bytes just landed go up (`mips_landed`, the title's own mip streaming).
    if crate::lgx::on() {
        crate::lgx::memory::storage_landed(request.destination as usize, len);
    }
    done.map(drop)
}

/// Slots by the 2020 order, which the argument shapes at
/// the title's call sites match (0x18, 0x20, 0x30 and 0x40 are called).
/// Spare slots follow, as on the factory: a method a newer interface adds
/// logs its offset instead of jumping into whatever lies past the table.
static QUEUE_VTABLE: Methods<16> = Methods([
    missing::<0> as *const (),
    add_ref_instance::<Queue> as *const (),
    release::<Queue> as *const (),
    enqueue_request as *const (), // 0x18
    enqueue_status as *const (),  // 0x20
    missing::<5> as *const (),    // 0x28 (2020: fence signal)
    submit as *const (),          // 0x30
    missing::<7> as *const (),    // 0x38 (2020: cancel by tag)
    close as *const (),           // 0x40
    missing::<9> as *const (),    // 0x48 (2020: error event)
    missing::<10> as *const (),   // 0x50 (2020: error record)
    missing::<11> as *const (),   // 0x58 (2020: queue info)
    missing::<12> as *const (),
    missing::<13> as *const (),
    missing::<14> as *const (),
    missing::<15> as *const (),
]);

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "dstorage",
        dlls: &["xcrdapi.dll"],
        exports: vec![hle_export!(DStorageGetFactory)],
    }
}

#[cfg(test)]
mod read_retry_tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::time::{Duration, Instant};

    /// Reads into these addresses are refused until they are taken out, and how often they were.
    pub(super) static REFUSED: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    pub(super) static TRIES: AtomicU32 = AtomicU32::new(0);

    pub(super) fn refused_for_good(request: &Request) -> Option<Instant> {
        let refused = REFUSED.lock().unwrap_or_else(|e| e.into_inner()).contains(&(request.destination as usize));
        refused.then(|| {
            TRIES.fetch_add(1, Ordering::Relaxed);
            Instant::now() + Duration::from_secs(60)
        })
    }

    fn refused() -> std::io::Error {
        std::io::Error::from_raw_os_error(ERROR_NO_SYSTEM_RESOURCES)
    }

    /// A read of `out` with calls numbered from 0: those in `refuse` fail with 1450, the
    /// others give at most `piece` bytes, each its offset's low byte. Returns the result,
    /// the offsets and lengths asked, and the waits.
    fn run(
        out: &mut [u8],
        refuse: &[usize],
        piece: usize,
    ) -> (Result<(), HRESULT>, Vec<(u64, usize)>, Vec<Duration>) {
        let clock = Cell::new(Instant::now());
        let asked = RefCell::new(Vec::new());
        let mut waits = Vec::new();
        let mut reading = Reading::default();
        let mut go_on = || {
            let result = reading.go_on(
                out.len(),
                100,
                |buf, at| {
                    let call = asked.borrow().len();
                    asked.borrow_mut().push((at, buf.len()));
                    if refuse.contains(&call) {
                        return Err(refused());
                    }
                    let n = buf.len().min(piece);
                    for (i, b) in buf[..n].iter_mut().enumerate() {
                        *b = (at + i as u64) as u8;
                    }
                    Ok(n)
                },
                || clock.get(),
            );
            (result, reading.later.take())
        };
        let result = loop {
            let (result, later) = go_on();
            let Some(delay) = later else { break result };
            waits.push(delay);
            clock.set(clock.get() + delay);
        };
        if result.is_ok() {
            out.copy_from_slice(&reading.taken());
        }
        (result, asked.into_inner(), waits)
    }

    #[test]
    fn a_clean_read_is_one_call() {
        let mut out = vec![0u8; 300];
        let (result, asked, waits) = run(&mut out, &[], usize::MAX);
        assert_eq!(result, Ok(()));
        assert_eq!(asked, [(100, 300)]);
        assert!(waits.is_empty());
        assert!(out.iter().enumerate().all(|(i, b)| *b == (100 + i) as u8));
    }

    #[test]
    fn a_big_refused_read_is_halved_and_goes_on_from_the_first_unread_byte() {
        let c = MIN_READ_CHUNK;
        let mut out = vec![0u8; 4 * c];
        // The whole read refused, its halves met; then a half refused past the first piece.
        let (result, asked, waits) = run(&mut out, &[0], usize::MAX);
        assert_eq!(result, Ok(()));
        assert_eq!(asked, [(100, 4 * c), (100, 2 * c), (100 + 2 * c as u64, 2 * c)]);
        assert!(waits.is_empty(), "a split needs no wait");
        assert!(out.iter().enumerate().all(|(i, b)| *b == (100 + i) as u8));
        let mut out = vec![0u8; 4 * c];
        let (result, asked, waits) = run(&mut out, &[1], 3 * c);
        assert_eq!(result, Ok(()));
        // The rest is one piece of the smallest size: retried after a wait, from where it stopped.
        assert_eq!(asked[1], (100 + 3 * c as u64, c));
        assert_eq!(asked[2], (100 + 3 * c as u64, c));
        assert_eq!(waits, [RESOURCE_RETRY_BACKOFFS[0]]);
        assert!(out.iter().enumerate().all(|(i, b)| *b == (100 + i) as u8));
    }

    #[test]
    fn a_file_that_ends_early_gives_nothing_of_an_older_read() {
        // The thread's buffer is full of another read's bytes.
        let mut out = vec![0u8; 5000];
        assert_eq!(run(&mut out, &[], usize::MAX).0, Ok(()));
        let mut reading = Reading::default();
        let mut calls = 0;
        let result = reading.go_on(
            5000,
            0,
            |buf, _| {
                calls += 1;
                let n = if calls == 1 { 10 } else { 0 };
                buf[..n].fill(0xAB);
                Ok(n)
            },
            Instant::now,
        );
        assert_eq!((result, calls), (Err(END_OF_FILE), 2));
        assert_eq!(reading.taken()[..], [0xAB; 10], "what was read and no more");
    }

    #[test]
    fn a_small_refused_read_is_retried_after_a_wait() {
        let mut out = vec![0u8; 512];
        let (result, asked, waits) = run(&mut out, &[0, 1], usize::MAX);
        assert_eq!(result, Ok(()));
        assert_eq!(asked.len(), 3);
        assert_eq!(waits, RESOURCE_RETRY_BACKOFFS[..2]);
    }

    #[test]
    fn a_read_refused_every_time_fails_with_its_error_within_the_budget() {
        let mut out = vec![0u8; 512];
        let (result, _, waits) = run(&mut out, &(0..200).collect::<Vec<_>>(), usize::MAX);
        assert_eq!(result, Err(from_win32(&refused())));
        assert!(waits.iter().sum::<Duration>() <= RESOURCE_RETRY_DEADLINE);
    }

    #[test]
    fn a_panic_on_a_worker_fails_its_request_and_returns() {
        let request = Request {
            options: 0, destination: std::ptr::null_mut(), _page_offset: 0, destination_size: 16,
            source: std::ptr::null(), offset: 40, source_size: 16, intermediate_size: 0, tag: 0,
            name: std::ptr::null(),
        };
        assert_eq!(guarded(&request, "test", || panic!("a decoder index past its end")).map(drop), Err(WORKER_PANICKED));
        assert_eq!(guarded(&request, "test", || panic!("{}", String::from("owned"))).map(drop), Err(WORKER_PANICKED));
        assert!(matches!(guarded(&request, "test", || Ok(Served::Plain)), Ok(Served::Plain)));
        assert_eq!(guarded(&request, "test", || Err(END_OF_FILE)).map(drop), Err(END_OF_FILE));
    }

    #[test]
    fn a_read_refused_for_seconds_is_met_when_the_pc_recovers() {
        let mut out = vec![0u8; 512];
        // Some eight seconds of refusals.
        let (result, _, waits) = run(&mut out, &(0..40).collect::<Vec<_>>(), usize::MAX);
        assert_eq!(result, Ok(()));
        assert!(waits.iter().sum::<Duration>() > Duration::from_secs(7));
    }

    #[test]
    fn a_files_bytes_are_read_from_the_drive_at_any_place() {
        let path = std::env::temp_dir().join(format!("larp-from-drive-{}", std::process::id()));
        let bytes: Vec<u8> = (0..20_001u32).map(|i| (i * 7 % 251) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let file = File::new(std::fs::File::open(&path).unwrap(), None, None);
        for (at, n) in [(0, 20_001), (5, 100), (4095, 2), (4096, 4096), (19_990, 11)] {
            assert_eq!(file.from_drive(at as u64, n).as_deref(), Some(&bytes[at..at + n]), "{at}+{n}");
        }
        assert_eq!(file.from_drive(19_990, 12), None, "past the end");
        drop(file);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn another_error_fails_at_once() {
        let mut calls = 0;
        let mut reading = Reading::default();
        let result = reading.go_on(
            512,
            0,
            |_, _| {
                calls += 1;
                Err(std::io::Error::from_raw_os_error(5))
            },
            Instant::now,
        );
        assert_eq!(reading.later, None, "no wait");
        assert_eq!(result, Err(from_win32(&std::io::Error::from_raw_os_error(5))));
        assert_eq!(calls, 1);
    }
}

#[cfg(test)]
mod queue_tests {
    use super::read_retry_tests::{REFUSED, TRIES};
    use super::*;

    /// All of `out` from the request's file, in one go.
    fn read_from(request: &Request, out: &mut [u8]) -> Result<(), HRESULT> {
        read_file(request, out.len(), &mut Reading::default()).map(|data| out.copy_from_slice(&data))
    }

    /// What a pool of workers does with what is queued, by the clock of a model: `cost` gives the time
    /// in ms of a request as it is begun. Each request's queue, number and the time it was done at.
    fn played(lanes: &mut Lanes, workers: usize, mut cost: impl FnMut(&Job) -> f64) -> Vec<(u64, u64, f64)> {
        played_at(lanes, workers, |_, job| cost(job))
    }

    /// [`played`] with the time a request is begun at.
    fn played_at(lanes: &mut Lanes, workers: usize, mut cost: impl FnMut(f64, &Job) -> f64) -> Vec<(u64, u64, f64)> {
        let start = Instant::now();
        let (mut now, mut running, mut done) = (0.0f64, Vec::<(f64, Job)>::new(), Vec::new());
        loop {
            while running.len() < workers
                && let Some(job) = lanes.start(start)
            {
                running.push((now + cost(now, &job), job));
            }
            let Some(i) = (0..running.len()).min_by(|&a, &b| running[a].0.total_cmp(&running[b].0)) else { return done };
            let (at, job) = running.swap_remove(i);
            now = at;
            lanes.finish(&job, Ok(()));
            done.push((job.lane, job.seq, now));
        }
    }

    /// The queues of `sent`, each with its reads submitted in that order: the first [`RING_QUEUES`] are
    /// the streamer's, as in the title.
    fn queues(oldest_first: bool, sent: Vec<(u64, Vec<Command>)>) -> Scheduler {
        let scheduler = Scheduler::new();
        let mut lanes = scheduler.lock();
        lanes.oldest_first = oldest_first;
        for (id, commands) in sent {
            let mut lane = Lane::new(2, 4159);
            lane.ring = id < RING_QUEUES;
            lane.unsubmitted = commands;
            lanes.lanes.insert(id, lane);
            lanes.submit(id);
        }
        drop(lanes);
        scheduler
    }

    fn a_file() -> *mut Instance<File> {
        let state = File::new(std::fs::File::open(std::env::current_exe().unwrap()).unwrap(), None, None);
        Instance::create(Object::new("dstorage file", &FILE_VTABLE), state).cast()
    }

    fn read_of(file: *mut Instance<File>, options: u64, offset: u64, size: u32) -> Command {
        let request = Request {
            options, destination: 0x1000 as *mut c_void, _page_offset: 0, destination_size: size,
            source: file.cast_const().cast(), offset, source_size: size, intermediate_size: 0, tag: 0, name: std::ptr::null(),
        };
        Command::Read(Queued::new(request), Some(Destination::title()))
    }

    /// When the title could take each of the streamer's `n` batches: all of its reads are in, and
    /// those of every batch before it.
    fn usable(done: &[(u64, u64, f64)], n: u64) -> Vec<f64> {
        let last = |id| done.iter().filter(|d| d.0 == id).map(|d| d.2).fold(0.0, f64::max);
        (0..n).scan(0.0f64, |most, id| { *most = most.max(last(id)); Some(*most) }).collect()
    }

    const PIECE: u32 = 64 << 10;

    /// Twelve batches of a fast drive on a hard disk (9 ms a seek, 120 MB a second, one read at a
    /// time), the pieces of a model or texture one behind the other. In turns every read is a seek and
    /// all batches end together at the end; oldest first each is there for the title in its turn, none
    /// later than before.
    #[test]
    fn a_hard_disk_that_is_behind_gives_the_title_its_batches_one_by_one() {
        let play = |oldest_first: bool| {
            let file = a_file();
            let batch = |id: u64| (0..64).map(move |n| read_of(file, ZLIB, (id << 30) + (n / 8 << 24) + n % 8 * u64::from(PIECE), PIECE));
            let scheduler = queues(oldest_first, (0..12).map(|id| (id, batch(id).collect())).collect());
            let mut lanes = scheduler.lock();
            let mut head = u64::MAX;
            let done = played(&mut lanes, 1, |job| {
                let seek = if job.request.offset == head { 0.0 } else { 9.0 };
                head = job.request.offset + u64::from(PIECE);
                seek + f64::from(PIECE) / 120e3
            });
            assert_eq!((done.len(), lanes.staged), (768, 0));
            drop(lanes);
            assert_eq!(release(file), 0);
            usable(&done, 12)
        };
        let (turns, oldest) = (play(false), play(true));
        assert!(oldest.iter().zip(&turns).all(|(o, t)| o <= t), "{oldest:?} {turns:?}");
        let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
        assert!(mean(&oldest) * 4.0 < mean(&turns), "{oldest:?} {turns:?}");
        assert!(oldest[0] * 20.0 < turns[0] && oldest[11] * 2.0 < turns[11], "{oldest:?} {turns:?}");
    }

    /// Four workers, a drive that is fast, batches of all sizes with textures to unpack among them: the
    /// batches are of use sooner, the last one not later than by the longest of its requests, and a
    /// short batch behind a long one is never later than it was in turns by more than that.
    #[test]
    fn batches_with_textures_to_unpack_are_of_use_sooner_and_none_much_later() {
        let mut random = 7u64;
        let mut next = |most: u64| {
            random = random.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (random >> 33) % most
        };
        let (mut before, mut after) = (0.0, 0.0);
        for _ in 0..20 {
            let sizes: Vec<Vec<bool>> = (0..16).map(|_| (0..1 + next(90)).map(|_| next(10) < 3).collect()).collect();
            let play = |oldest_first: bool| {
                let file = a_file();
                let batch = |b: &Vec<bool>| b.iter().map(|&packed| read_of(file, if packed { 1 << 1 } else { 0 }, 0, PIECE)).collect();
                let scheduler = queues(oldest_first, sizes.iter().enumerate().map(|(id, b)| (id as u64, batch(b))).collect());
                let done = played(&mut scheduler.lock(), 4, |job| if is_packed(&job.request) { 15.0 } else { 0.3 });
                assert_eq!(release(file), 0);
                usable(&done, 16)
            };
            let (turns, oldest) = (play(false), play(true));
            assert!(oldest.iter().zip(&turns).all(|(o, t)| *o <= t + 15.0), "{oldest:?} {turns:?}");
            before += turns.iter().sum::<f64>();
            after += oldest.iter().sum::<f64>();
        }
        assert!(after * 1.5 < before, "{after} {before}");
    }

    /// The sound's queue has the same description as the streamer's sixteen. It has every second turn
    /// beside a full streamer, where it had one of seventeen, and does not wait for the batches before it.
    #[test]
    fn the_sounds_reads_do_not_wait_behind_the_streamers_batches() {
        let play = |oldest_first: bool| {
            let file = a_file();
            let reads = |n: u64| (0..n).map(|_| read_of(file, 0, 0, PIECE)).collect::<Vec<_>>();
            let mut sent: Vec<_> = (0..16).map(|id| (id, reads(100))).collect();
            sent.push((16, reads(10)));
            let scheduler = queues(oldest_first, sent);
            let done = played(&mut scheduler.lock(), 4, |_| 1.0);
            assert_eq!(release(file), 0);
            done.iter().filter(|d| d.0 == 16).map(|d| d.2).fold(0.0, f64::max)
        };
        let (turns, oldest) = (play(false), play(true));
        assert!(oldest <= 6.0 && turns >= 38.0, "{oldest} {turns}");
        // A queue of any other kind has its turns as well, whatever its class.
        let file = a_file();
        let scheduler = queues(true, vec![(0, (0..2000).map(|_| read_of(file, 0, 0, PIECE)).collect())]);
        let mut lanes = scheduler.lock();
        for (id, priority) in [(20, 1), (21, 0)] {
            let mut lane = Lane::new(priority, 100);
            lane.unsubmitted = vec![read_of(file, 0, 0, PIECE)];
            lanes.lanes.insert(id, lane);
            lanes.submit(id);
        }
        let done = played(&mut lanes, 4, |_| 1.0);
        let at = |id| done.iter().position(|d| d.0 == id).unwrap();
        assert!(at(20) < 8 && at(21) < 30, "{} {}", at(20), at(21));
        drop(lanes);
        assert_eq!(release(file), 0);
    }

    /// A batch sent later, however short, never goes before one the title waits on; and that is taken
    /// out as its status is written, with those that were done behind it.
    #[test]
    fn a_later_batch_goes_after_and_is_taken_after() {
        let file = a_file();
        let array = array_for_test(4);
        let status = |index: u32| {
            add_ref_instance(array);
            Command::Status(Status { array, index, submitted: Stamp::now() })
        };
        let batch = |n: usize, index: u32| (0..n).map(|_| read_of(file, 0, 0, PIECE)).chain([status(index)]).collect::<Vec<_>>();
        let scheduler = queues(true, vec![(5, batch(3, 0)), (6, batch(1, 1))]);
        let mut lanes = scheduler.lock();
        let now = Instant::now();
        let first = lanes.start(now).unwrap();
        // Queue 4 is sent last though its number is the lowest.
        let mut lane = Lane::new(2, 4159);
        (lane.ring, lane.unsubmitted) = (true, batch(1, 2));
        lanes.lanes.insert(4, lane);
        lanes.submit(4);
        let jobs: Vec<Job> = std::iter::from_fn(|| lanes.start(now)).collect();
        assert_eq!(jobs.iter().map(|j| j.lane).collect::<Vec<_>>(), [5, 5, 6, 4]);
        let open = |lanes: &Lanes| lanes.ring.iter().map(|r| r.0).collect::<Vec<_>>();
        lanes.finish(&jobs[2], Ok(()));
        lanes.finish(&jobs[3], Ok(()));
        assert!(is_complete(array, 1) && is_complete(array, 2));
        assert_eq!(open(&lanes), [5, 6, 4], "done, but the title looks at the oldest alone");
        lanes.finish(&jobs[0], Ok(()));
        lanes.finish(&jobs[1], Ok(()));
        assert_eq!(open(&lanes), [5, 6, 4]);
        lanes.finish(&first, Ok(()));
        assert!(open(&lanes).is_empty());
        drop(lanes);
        drop((jobs, first));
        release(array);
        assert_eq!(release(file), 0);
    }

    /// Whatever is submitted in whatever state, the clocks come out as when every submission looked
    /// through all queues for the streamer's reads: its answer is used for the streamer's alone.
    #[test]
    fn a_submission_leaves_the_clocks_as_it_did() {
        let file = a_file();
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = |most: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 20) % most
        };
        for oldest_first in [false, true] {
            let scheduler = Scheduler::new();
            let mut lanes = scheduler.lock();
            lanes.oldest_first = oldest_first;
            for id in 0..9u64 {
                let mut lane = Lane::new(id as i8 % 3 - 1, 4159);
                lane.ring = id < 5;
                lanes.lanes.insert(id, lane);
            }
            let mut moved = [0; 2];
            for step in 0..4_000 {
                // What starts and finishes meanwhile: times go on, queues run empty.
                let class = next(3) as usize;
                lanes.now += next(50);
                lanes.lane_now[class] += next(200);
                let id = next(9);
                let empties = next(3) == 0;
                for (_, lane) in lanes.lanes.iter_mut().filter(|(i, l)| **i == id || empties && l.ring) {
                    lane.reads.clear();
                }
                let id = next(9);
                let reads = (0..next(3)).map(|_| read_of(file, 0, 0, 4096)).collect();
                let lane = lanes.lanes.get_mut(&id).unwrap();
                lane.unsubmitted = reads;
                let (class, ring, before, clock) = (lane.class, lane.ring, lane.reads.len(), lane.clock);
                // As it was written.
                let class_idle = !lanes.lanes.values().any(|l| l.class == class && !l.reads.is_empty());
                let ring_idle = lanes.lanes.values().all(|l| !l.ring || l.reads.is_empty());
                let mut clocks = lanes.clock;
                if class_idle {
                    clocks[class] = clocks[class].max(lanes.now);
                }
                let (mut ring_clock, mut own) = (lanes.ring_clock, clock);
                if oldest_first && ring {
                    if ring_idle {
                        ring_clock = ring_clock.max(lanes.lane_now[class]);
                    }
                } else if before == 0 {
                    own = own.max(lanes.lane_now[class]);
                }
                moved[0] += u32::from(ring_clock != lanes.ring_clock);
                moved[1] += u32::from(own != clock);
                lanes.submit(id);
                assert_eq!((lanes.clock, lanes.ring_clock, lanes.lanes[&id].clock), (clocks, ring_clock, own), "step {step}");
            }
            assert!(moved[1] > 100 && (moved[0] > 100) == oldest_first, "{moved:?}");
            lanes.lanes.clear();
        }
        assert_eq!(release(file), 0);
    }

    #[test]
    fn the_oldest_goes_first_unless_told_otherwise() {
        if !larp_core::switch::is_set("LARP_DSTORAGE_OLDEST_FIRST") {
            assert!(Scheduler::new().lock().oldest_first);
        }
    }

    fn array_for_test(entries: u32) -> Array {
        let mut array = std::ptr::null_mut();
        assert_eq!(create_status_array(std::ptr::null(), entries, std::ptr::null(), std::ptr::null(), &mut array), S_OK);
        array.cast()
    }

    /// Four reads the PC refuses for as long as it likes, for four workers: the reads of another queue
    /// and of their own go on, no status after them is written before they are in, and nobody spins.
    #[test]
    fn refused_reads_hold_up_no_worker() {
        let _one = SCHEDULED.lock().unwrap_or_else(|e| e.into_inner());
        let path = std::env::temp_dir().join(format!("larp-dstorage-refused-{}", std::process::id()));
        let bytes: Vec<u8> = (0..64u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let state = File::new(std::fs::File::open(&path).unwrap(), None, None);
        let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), state).cast::<Instance<File>>();
        let mut out = [[0u8; 16]; 6];
        let to = out.each_mut().map(|o| o.as_mut_ptr());
        let read = |i: usize| {
            let request = Request {
                options: 0, destination: to[i].cast(), _page_offset: 0, destination_size: 16,
                source: file.cast_const().cast(), offset: 8 * i as u64, source_size: 16, intermediate_size: 0, tag: 0,
                name: std::ptr::null(),
            };
            Command::Read(Queued::new(request), Some(Destination::title()))
        };
        let array = array_for_test(3);
        let status = |index: u32| {
            add_ref_instance(array);
            let status = Status { array, index, submitted: Stamp::now() };
            status.entry().store(E_PENDING, Ordering::Release);
            Command::Status(status)
        };
        let scheduler: &'static Scheduler = Box::leak(Box::new(Scheduler::new()));
        for i in 0..4 {
            std::thread::spawn(move || work(scheduler, i, false));
        }
        let send = |id: u64, commands: Vec<Command>| {
            let mut lanes = scheduler.lock();
            for command in commands {
                if let Command::Read(r, _) = &command {
                    lanes.destinations.add(r.address_destination());
                }
                lanes.lanes.entry(id).or_insert_with(|| Lane::new(0, 64)).unsubmitted.push(command);
            }
            let new = lanes.submit(id);
            scheduler.wake(new);
        };
        let done = |index: u32, within: Duration| {
            let start = Instant::now();
            while !is_complete(array, index) && start.elapsed() < within {
                std::thread::sleep(Duration::from_millis(1));
            }
            is_complete(array, index)
        };

        // (The limits are for a busy PC: a worker that sleeps in a refused read does so for 20 s.)
        let long = Duration::from_secs(10);
        TRIES.store(0, Ordering::Relaxed);
        let began = Instant::now();
        *REFUSED.lock().unwrap() = to[..4].iter().map(|&at| at as usize).collect();
        send(1, vec![read(0), read(1), read(2), read(3), status(0), read(4), status(1)]);
        std::thread::sleep(Duration::from_millis(100));
        send(2, vec![read(5), status(2)]);
        assert!(done(2, long), "another queue's read");
        assert_eq!(status_result(array, 2), S_OK);
        // The read behind them is in, and its status waits for them.
        assert!(!done(1, Duration::from_millis(900)) && !is_complete(array, 0));
        // SAFETY: the test's own bytes; the workers write them by the same addresses.
        let is = |i: usize| unsafe { std::slice::from_raw_parts(to[i].cast_const(), 16) == &bytes[8 * i..8 * i + 16] };
        assert!(is(4) && is(5) && !is(1));
        // All four are put back at some moment: each is out of the line while it is tried.
        loop {
            let lanes = scheduler.lock();
            assert!(to[..4].iter().all(|&at| lanes.destinations.meets(at as usize, 16)));
            if lanes.later.len() == 4 {
                assert_eq!(lanes.staged, 0);
                break;
            }
            drop(lanes);
            assert!(began.elapsed() < long, "never all put back");
            std::thread::sleep(Duration::from_millis(1));
        }
        // Each at once, after 10, 50 and 200 ms, and then every 200 ms.
        let tries = TRIES.load(Ordering::Relaxed);
        let most = 4 * (4 + began.elapsed().as_millis() as u32 / 200);
        assert!((8..=most).contains(&tries), "{tries} tries in {:?}", began.elapsed());

        REFUSED.lock().unwrap().clear();
        assert!(done(0, long) && done(1, long));
        assert_eq!([status_result(array, 0), status_result(array, 1)], [S_OK; 2]);
        assert!((0..6).all(is));
        assert!(!to.iter().any(|&at| scheduler.lock().destinations.meets(at as usize, 16)));
        release(array);
        assert_eq!(release(file), 0);
        std::fs::remove_file(&path).unwrap();
    }

    /// With as many put back as are to be, no other file read is begun, reads from memory are, and what
    /// was put back goes on at its time.
    #[test]
    fn with_many_refused_reads_no_further_file_read_is_begun() {
        let state = File::new(std::fs::File::open(std::env::current_exe().unwrap()).unwrap(), None, None);
        let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), state).cast::<Instance<File>>();
        let mut out = [0u8; 16];
        let request = |options: u64| Request {
            options, destination: out.as_mut_ptr().cast(), _page_offset: 0, destination_size: 16,
            source: file.cast_const().cast(), offset: 0, source_size: 16, intermediate_size: 0, tag: 0, name: std::ptr::null(),
        };
        let mut request = request;
        let scheduler = Scheduler::new();
        let mut lanes = scheduler.lock();
        for id in [1, 2] {
            lanes.lanes.insert(id, Lane::new(0, 1000));
        }
        let mut send = |lanes: &mut Lanes, id: u64, options: u64| {
            let read = Command::Read(Queued::new(request(options)), Some(Destination::title()));
            lanes.lanes.get_mut(&id).unwrap().unsubmitted.push(read);
            lanes.submit(id);
        };
        let now = Instant::now();
        for _ in 0..LATER_MOST + 1 {
            send(&mut lanes, 1, 0);
        }
        for n in 0..LATER_MOST as u64 {
            let job = lanes.start(now).unwrap();
            assert!(lanes.put_back(job, now + Duration::from_millis(10 + n)).is_ok());
        }
        assert!(lanes.start(now).is_none());
        assert_eq!(lanes.next_due(now), Some(now + Duration::from_millis(10)));
        send(&mut lanes, 2, MEMORY_SOURCE);
        let memory = lanes.start(now).expect("one from memory");
        assert_eq!(memory.lane, 2);
        lanes.finish(&memory, Ok(()));
        let first = lanes.start(now + Duration::from_millis(10)).unwrap();
        assert_eq!((first.seq, std::mem::take(&mut lanes.starved)), (0, true), "the others are to look again");
        assert_eq!(lanes.start(now).unwrap().seq, LATER_MOST as u64);
        // A queue that was closed gets nothing back.
        lanes.lanes.get_mut(&1).unwrap().closed = true;
        assert!(lanes.put_back(first, now).is_err());
        let dropped = lanes.drop_later(1);
        assert_eq!((dropped.len(), lanes.lanes[&1].running.len()), (LATER_MOST - 1, 2));
        drop(lanes);
        drop((dropped, memory));
    }

    /// Behind one that waits for staging space the first reads of other queues go on: those that
    /// need none always, the others up to half the buffer. Then it is its turn, and its own queue
    /// keeps its order and its status.
    #[test]
    fn a_read_that_waits_for_staging_space_holds_up_its_own_queue_alone() {
        const MIB: u32 = 1 << 20;
        let state = File::new(std::fs::File::open(std::env::current_exe().unwrap()).unwrap(), None, None);
        let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), state).cast::<Instance<File>>();
        let mut out = [0u8; 16];
        let to: *mut c_void = out.as_mut_ptr().cast();
        let request = |options: u64, size: u32| Request {
            options, destination: to, _page_offset: 0, destination_size: size,
            source: file.cast_const().cast(), offset: 0, source_size: size, intermediate_size: 0, tag: 0, name: std::ptr::null(),
        };
        let scheduler = Scheduler::new();
        let mut lanes = scheduler.lock();
        (lanes.staging, lanes.pass) = (u64::from(32 * MIB), true);
        for id in 1..=4 {
            lanes.lanes.insert(id, Lane::new(0, 1000));
        }
        let send = |lanes: &mut Lanes, id: u64, options: u64, size: u32| {
            let read = Command::Read(Queued::new(request(options, size)), Some(Destination::title()));
            lanes.lanes.get_mut(&id).unwrap().unsubmitted.push(read);
            lanes.submit(id);
            lanes.next_seq - 1
        };
        let now = Instant::now();
        let running = send(&mut lanes, 1, ZLIB, 20 * MIB);
        let first = lanes.start(now).unwrap();
        assert_eq!(first.seq, running);
        // It does not fit beside the first; a small one behind it in its queue, more in others.
        let big = send(&mut lanes, 2, ZLIB, 24 * MIB);
        let behind = send(&mut lanes, 2, 0, 64);
        let small: Vec<u64> = (0..3).map(|_| send(&mut lanes, 3, ZLIB, 6 * MIB)).collect();
        let raw: Vec<u64> = (0..3).map(|_| send(&mut lanes, 4, 0, 40 * MIB)).collect();
        // The big one's turn is before all of them.
        for id in [3, 4] {
            lanes.lanes.get_mut(&id).unwrap().clock = 1 << 40;
        }
        let mut went = Vec::new();
        while let Some(job) = lanes.start(now) {
            went.push(job);
            assert!(went.len() < 10);
        }
        let seqs: Vec<u64> = went.iter().map(|j| j.seq).collect();
        assert!(!seqs.contains(&big) && !seqs.contains(&behind));
        assert_eq!(seqs.iter().filter(|s| raw.contains(s)).count(), 3, "{seqs:?}");
        assert_eq!(seqs.iter().filter(|s| small.contains(s)).count(), 2, "12 of 16 MB given, 18 are too many: {seqs:?}");
        assert!(lanes.starved, "the next finish wakes those that found nothing");
        assert!(lanes.staged <= lanes.staging);
        // Room comes back a bit at a time: the third small one does not take it from the big one.
        for job in went.iter().filter(|j| small.contains(&j.seq)) {
            lanes.finish(job, Ok(()));
            assert!(lanes.start(now).is_none());
        }
        lanes.finish(&first, Ok(()));
        let job = lanes.start(now).unwrap();
        assert_eq!(job.seq, big);
        assert_eq!(lanes.blocked, None);
        let next: Vec<u64> = std::iter::from_fn(|| lanes.start(now)).map(|j| j.seq).collect();
        assert!(next.contains(&behind) && next.contains(&small[2]), "{next:?}");
        // Without it all stand behind the one that waits, as before.
        lanes.pass = false;
        send(&mut lanes, 1, ZLIB, 30 * MIB);
        send(&mut lanes, 4, 0, 64);
        lanes.lanes.get_mut(&1).unwrap().clock = 0;
        assert!(lanes.start(now).is_none());
        assert!(passes_blocked(None) && passes_blocked(Some("1")) && !passes_blocked(Some(" 0 ")) && !passes_blocked(Some("off")));
        drop(lanes);
        drop((first, went, job));
    }

    /// Closing a queue does not wait for a read that is refused.
    #[test]
    fn a_closed_queue_drops_its_refused_reads() {
        let _one = SCHEDULED.lock().unwrap_or_else(|e| e.into_inner());
        let state = File::new(std::fs::File::open(std::env::current_exe().unwrap()).unwrap(), None, None);
        let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), state).cast::<Instance<File>>();
        let queue = queue_for_test();
        let at = larp_gpu::mips::read_into(0, 0, 64);
        *REFUSED.lock().unwrap() = vec![at as usize];
        let request = Request {
            options: 0, destination: at.cast(), _page_offset: 0, destination_size: 64,
            source: file.cast_const().cast(), offset: 0, source_size: 64, intermediate_size: 0, tag: 0, name: std::ptr::null(),
        };
        enqueue_request(queue, &request);
        submit(queue);
        std::thread::sleep(Duration::from_millis(100));
        assert!(destination_in_flight(at as usize, 64));
        let start = Instant::now();
        close(queue);
        assert!(start.elapsed() < Duration::from_secs(10), "{:?}", start.elapsed());
        assert!(!destination_in_flight(at as usize, 64));
        assert!(!matches!(larp_gpu::mips::destination(at as usize, 64), larp_gpu::mips::Destination::Buffer(_)), "the level is told");
        REFUSED.lock().unwrap().clear();
        release(queue);
        assert_eq!(release(file), 0);
    }

    /// The queue's table has spare slots past the 2020 ones, each its own
    /// logging stub, so a newer method never jumps past the table.
    #[test]
    fn the_queue_table_has_room_after_its_last_method() {
        let table = &QUEUE_VTABLE.0;
        assert!(table.len() >= 16, "{} slots", table.len());
        let spares = &table[12..];
        assert!(spares.iter().all(|f| !f.is_null()));
        for (i, f) in spares.iter().enumerate() {
            assert!(!spares[..i].contains(f), "spare slot {} repeats", 12 + i);
        }
    }

    /// Workers reading one file at once each read through a handle of
    /// their own, which is kept for the next read.
    #[test]
    fn concurrent_reads_of_a_file_take_handles_of_their_own() {
        let path = std::env::temp_dir().join(format!("larp-dstorage-readers-{}", std::process::id()));
        let bytes: Vec<u8> = (0..64u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let state = File {
            file: std::fs::File::open(&path).unwrap(),
            readers: Mutex::new(Vec::new()),
            no_readers: AtomicBool::new(false),
            direct: past_cache::Direct::default(),
            id: None,
        };
        let (mut a, mut b) = (state.reader().unwrap(), state.reader().unwrap());
        let handles = [state.file.as_raw_handle(), a.as_raw_handle(), b.as_raw_handle()];
        assert!(handles[0] != handles[1] && handles[0] != handles[2] && handles[1] != handles[2]);
        // Each its own file object (a duplicated handle would share one, and
        // its reads would still wait for each other): positions are apart.
        use std::io::Seek;
        a.seek(std::io::SeekFrom::Start(9)).unwrap();
        assert_eq!(b.stream_position().unwrap(), 0);
        state.readers.lock().unwrap().extend([a, b]);

        let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), state);
        let request = Request {
            options: 0, destination: std::ptr::null_mut(), _page_offset: 0, destination_size: 16,
            source: file.cast_const(), offset: 40, source_size: 16, intermediate_size: 0, tag: 0,
            name: std::ptr::null(),
        };
        let mut out = [0u8; 16];
        assert_eq!(read_from(&request, &mut out), Ok(()));
        assert_eq!(out[..], bytes[40..56]);
        let mut past = [0u8; 32];
        assert_eq!(read_from(&request, &mut past), Err(END_OF_FILE));
        // SAFETY: created above and not shared.
        assert_eq!(unsafe { &*file.cast::<Instance<File>>() }.state.readers.lock().unwrap().len(), 2);
        release::<File>(file.cast());
        std::fs::remove_file(&path).unwrap();
    }

    /// Only a drive known not to seek reads side by side: one that seeks,
    /// or one the host can't tell, keeps reading through its one handle.
    #[test]
    fn only_a_drive_known_not_to_seek_reads_side_by_side() {
        let path = std::env::temp_dir().join(format!("larp-dstorage-seeks-{}", std::process::id()));
        let bytes: Vec<u8> = (0..64u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        for (seeks, side_by_side) in [(Some(false), true), (Some(true), false), (None, false)] {
            let state = File::new(std::fs::File::open(&path).unwrap(), seeks, None);
            assert_eq!(state.reader().is_some(), side_by_side, "{seeks:?}");
            let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), state);
            let request = Request {
                options: 0, destination: std::ptr::null_mut(), _page_offset: 0, destination_size: 16,
                source: file.cast_const(), offset: 8, source_size: 16, intermediate_size: 0, tag: 0,
                name: std::ptr::null(),
            };
            let mut out = [0u8; 16];
            assert_eq!(read_from(&request, &mut out), Ok(()));
            assert_eq!(out[..], bytes[8..24]);
            // A reopened handle is kept for the next read; none is opened otherwise.
            // SAFETY: created above and not shared.
            let kept = unsafe { &*file.cast::<Instance<File>>() }.state.readers.lock().unwrap().len();
            assert_eq!(kept, usize::from(side_by_side), "{seeks:?}");
            release::<File>(file.cast());
        }

        // The real query, through `open_file`: the file starts the way
        // `File::new` says for whatever this drive answers.
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut raw = std::ptr::null_mut();
        assert_eq!(open_file(std::ptr::null(), wide.as_ptr(), std::ptr::null(), &mut raw), 0);
        assert_eq!(path_of(raw as usize), Some(path.to_str().unwrap().to_lowercase()));
        assert_eq!(path_of([0usize; 8].as_ptr() as usize), None);
        // SAFETY: just created and not shared.
        let state = &unsafe { &*raw.cast::<Instance<File>>() }.state;
        assert_eq!(state.no_readers.load(Ordering::Relaxed), seek_penalty(&state.file) != Some(false));
        release::<File>(raw.cast());
        std::fs::remove_file(&path).unwrap();
    }

    /// Past Windows' file cache a request gets the same bytes and the same
    /// error past the end as through it.
    #[test]
    fn a_request_past_the_file_cache_reads_any_range_and_ends_with_the_file() {
        let path = std::env::temp_dir().join(format!("larp-dstorage-direct-{}", std::process::id()));
        let bytes: Vec<u8> = (0..9_001u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let mut state = File::new(std::fs::File::open(&path).unwrap(), Some(false), None);
        state.direct = past_cache::Direct::new(true);
        let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), state);
        for (at, len, there) in [(0, 9_001, true), (4_095, 2, true), (8_990, 11, true), (8_990, 12, false), (9_001, 1, false)] {
            let request = Request {
                options: 0, destination: std::ptr::null_mut(), _page_offset: 0, destination_size: len as u32,
                source: file.cast_const(), offset: at as u64, source_size: len as u32, intermediate_size: 0, tag: 0,
                name: std::ptr::null(),
            };
            let mut out = vec![0u8; len];
            assert_eq!(read_from(&request, &mut out), if there { Ok(()) } else { Err(END_OF_FILE) }, "{len} at {at}");
            assert!(!there || out == bytes[at..at + len], "{len} at {at}");
        }
        // SAFETY: created above and not shared.
        assert!(unsafe { &*file.cast::<Instance<File>>() }.state.readers.lock().unwrap().is_empty(), "none through the cache");
        release::<File>(file.cast());
        std::fs::remove_file(&path).unwrap();
    }

    /// A file the host refuses to reopen (here: held without sharing)
    /// stops trying and reads through its own handle, to the end and past.
    #[test]
    fn a_file_that_cannot_be_reopened_reads_through_its_own_handle() {
        use std::os::windows::fs::OpenOptionsExt;
        let path = std::env::temp_dir().join(format!("larp-dstorage-unshared-{}", std::process::id()));
        let bytes: Vec<u8> = (0..64u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let state = File {
            file: std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap(),
            readers: Mutex::new(Vec::new()),
            no_readers: AtomicBool::new(false),
            direct: past_cache::Direct::default(),
            id: None,
        };
        assert!(state.reader().is_none());
        assert!(state.no_readers.load(Ordering::Relaxed));

        let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), state);
        let request = |offset| Request {
            options: 0, destination: std::ptr::null_mut(), _page_offset: 0, destination_size: 16,
            source: file.cast_const(), offset, source_size: 16, intermediate_size: 0, tag: 0,
            name: std::ptr::null(),
        };
        for _ in 0..2 {
            let mut out = [0u8; 16];
            assert_eq!(read_from(&request(48), &mut out), Ok(()));
            assert_eq!(out[..], bytes[48..64]);
            assert_eq!(read_from(&request(56), &mut out), Err(END_OF_FILE));
        }
        // SAFETY: created above and not shared.
        assert!(unsafe { &*file.cast::<Instance<File>>() }.state.readers.lock().unwrap().is_empty());
        release::<File>(file.cast());
        std::fs::remove_file(&path).unwrap();
    }


    /// The scheduler is one for all tests: those that look at what it holds,
    /// or start reads themselves, run one at a time.
    static SCHEDULED: Mutex<()> = Mutex::new(());

    /// The title may release a file whose reads are still queued.
    #[test]
    fn a_queued_read_keeps_its_file() {
        let _one = SCHEDULED.lock().unwrap_or_else(|e| e.into_inner());
        let path = std::env::temp_dir().join(format!("larp-dstorage-kept-{}", std::process::id()));
        let bytes: Vec<u8> = (0..64u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let file = || {
            let state = File::new(std::fs::File::open(&path).unwrap(), None, None);
            Instance::create(Object::new("dstorage file", &FILE_VTABLE), state).cast::<Instance<File>>()
        };
        let mut out = [0u8; 16];
        let from = |file: *mut Instance<File>, out: *mut u8| Request {
            options: 0, destination: out.cast(), _page_offset: 0, destination_size: 16,
            source: file.cast_const().cast(), offset: 8, source_size: 16, intermediate_size: 0, tag: 0,
            name: std::ptr::null(),
        };
        let mut array = std::ptr::null_mut();
        assert_eq!(create_status_array(std::ptr::null(), 1, std::ptr::null(), std::ptr::null(), &mut array), S_OK);
        let array: Array = array.cast();

        let (queue, read) = (queue_for_test(), file());
        enqueue_request(queue, &from(read, out.as_mut_ptr()));
        assert_eq!(release(read), 1, "the queued read's own reference");
        enqueue_status(queue, array, 0);
        submit(queue);
        let start = std::time::Instant::now();
        while !is_complete(array, 0) {
            assert!(start.elapsed() < std::time::Duration::from_secs(20));
            std::thread::yield_now();
        }
        assert_eq!(status_result(array, 0), S_OK);
        assert_eq!(out[..], bytes[8..24]);
        // It was closed before the title could see the read complete.
        use std::os::windows::fs::OpenOptionsExt;
        let alone = || std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).map(drop);
        alone().unwrap();

        // Reads dropped with their queue let go of theirs.
        let dropped = file();
        enqueue_request(queue, &from(dropped, out.as_mut_ptr()));
        assert_eq!(release(dropped), 1);
        close(queue);
        alone().unwrap();

        release(queue);
        release(array);
        std::fs::remove_file(&path).unwrap();
    }

    /// The buffer of a mip level whose reads are dropped with their queue does not wait for
    /// them for good: neither one submitted, nor one not submitted, nor one after the close.
    #[test]
    fn reads_dropped_with_their_queue_end_the_buffer_they_were_for() {
        let _one = SCHEDULED.lock().unwrap_or_else(|e| e.into_inner());
        let queue = queue_for_test();
        let source = [1u8; 64];
        let waits = |at: *mut u8| matches!(larp_gpu::mips::destination(at as usize, 64), larp_gpu::mips::Destination::Buffer(_));
        let read = |at: *mut u8| Request {
            options: MEMORY_SOURCE, destination: at.cast(), _page_offset: 0, destination_size: 64,
            source: source.as_ptr().cast(), offset: 0, source_size: 64, intermediate_size: 0, tag: 0, name: std::ptr::null(),
        };
        // (Of no handle: the buffer is one all the same.)
        let buffers = [(); 3].map(|()| larp_gpu::mips::read_into(0, 0, 64));
        assert!(buffers.iter().all(|&at| waits(at)));
        // The submitted one is put where the workers leave it: they are not woken.
        enqueue_request(queue, &read(buffers[0]));
        // SAFETY: the test holds its newly created queue until `release`.
        let id = unsafe { (*queue).state.id };
        {
            let mut lanes = scheduler().unwrap().lock();
            let lane = lanes.lanes.get_mut(&id).unwrap();
            let Some(Command::Read(r, into)) = lane.unsubmitted.pop() else { panic!("the read") };
            lane.reads.push_back((u64::MAX, r, Stamp::now(), into));
        }
        enqueue_request(queue, &read(buffers[1]));
        close(queue);
        enqueue_request(queue, &read(buffers[2]));
        assert!(!buffers.iter().any(|&at| waits(at)));
        release(queue);
    }

    /// Sixteen batches of the streamer's on a drive that takes 2 or 3 ms for a read, several at once, with
    /// 0.6 ms to unpack each: the last is of use to the title in little more than half the time with
    /// eight that read and two that unpack, and none later. On a drive that seeks nothing changes.
    #[test]
    fn a_slow_drive_gives_eight_readers_their_batches_sooner() {
        let play = |ms: f64, split: Option<readers::Split>, seeks: fn() -> bool| {
            let file = a_file();
            let batch = |id: u64| (0..32).map(move |n| read_of(file, ZLIB, (id << 30) + (n << 20), PIECE));
            let scheduler = queues(true, (0..16).map(|id| (id, batch(id).collect())).collect());
            let mut lanes = scheduler.lock();
            if split.is_some() {
                lanes.more = readers::More::seeking(seeks);
            }
            let (workers, places) = split.map_or((4, 4), |s| (s.workers, s.places));
            let mut free = vec![0.0f64; places];
            let done = played_at(&mut lanes, workers, |now, _| {
                let place = free.iter_mut().min_by(|a, b| a.total_cmp(b)).unwrap();
                *place = place.max(now + ms) + 0.6;
                *place - now
            });
            assert_eq!(done.len(), 16 * 32);
            assert_eq!((lanes.staged, lanes.more.may(u64::MAX >> 1)), (0, true), "all given back");
            drop(lanes);
            usable(&done, 16)
        };
        for ms in [2.0, 3.0] {
            let before = play(ms, None, || false);
            let after = play(ms, readers::split_for(true, 8), || false);
            assert!(after[15] < 0.62 * before[15], "{ms}: {} and {} ms", before[15], after[15]);
            assert!(before.iter().zip(&after).all(|(b, a)| a <= b), "{ms}: {before:?} {after:?}");
            let seeks = play(ms, readers::split_for(true, 12), || true);
            assert!(seeks.iter().zip(&before).all(|(a, b)| (a - b).abs() < 1e-6), "{ms}: {before:?} {seeks:?}");
        }
    }

    /// The split with its own workers: with all places taken the sound's read is done and none of the
    /// streamer's; a queue closed then ends once its reads had theirs; and all bytes are right, each
    /// status after its reads.
    #[test]
    fn readers_that_wait_to_unpack_hold_up_no_sound_and_no_close() {
        const READS: usize = 6;
        let _one = SCHEDULED.lock().unwrap_or_else(|e| e.into_inner());
        let plain: Vec<u8> = (0..40_000u32).map(|i| (i / 7 % 251) as u8).collect();
        let packed = {
            // Stored blocks: the header, blocks of 65,535 at most, the sum.
            let (mut a, mut b) = (1u32, 0u32);
            for &x in &plain {
                a = (a + u32::from(x)) % 65521;
                b = (b + a) % 65521;
            }
            let len = plain.len() as u16;
            let mut out = vec![0x78, 0x01, 1];
            out.extend(len.to_le_bytes());
            out.extend((!len).to_le_bytes());
            out.extend(&plain);
            out.extend((b << 16 | a).to_be_bytes());
            out
        };
        let path = std::env::temp_dir().join(format!("larp-dstorage-readers-{}", std::process::id()));
        std::fs::write(&path, &packed).unwrap();
        let state = File::new(std::fs::File::open(&path).unwrap(), Some(false), None);
        let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), state).cast::<Instance<File>>();
        let mut out = vec![vec![0u8; plain.len()]; 3 * READS + 1];
        let to: Vec<*mut u8> = out.iter_mut().map(|o| o.as_mut_ptr()).collect();
        let read = |i: usize| {
            let request = Request {
                options: ZLIB, destination: to[i].cast(), _page_offset: 0, destination_size: plain.len() as u32,
                source: file.cast_const().cast(), offset: 0, source_size: packed.len() as u32, intermediate_size: 0, tag: 0,
                name: std::ptr::null(),
            };
            Command::Read(Queued::new(request), Some(Destination::title()))
        };
        let array = array_for_test(3);
        let status = |index: u32| {
            add_ref_instance(array);
            let status = Status { array, index, submitted: Stamp::now() };
            status.entry().store(E_PENDING, Ordering::Release);
            Command::Status(status)
        };
        let split = readers::split_for(true, 8).unwrap();
        let scheduler: &'static Scheduler = Box::leak(Box::new(Scheduler::of(Some(split))));
        scheduler.lock().more = readers::More::seeking(|| false);
        for i in 0..split.workers {
            std::thread::spawn(move || work(scheduler, i, false));
        }
        let send = |id: u64, commands: Vec<Command>| {
            let mut lanes = scheduler.lock();
            let mut lane = Lane::new(2, 4159);
            lane.ring = id < RING_QUEUES;
            for command in &commands {
                if let Command::Read(r, _) = command {
                    lanes.destinations.add(r.address_destination());
                }
            }
            lane.unsubmitted = commands;
            lanes.lanes.insert(id, lane);
            let new = lanes.submit(id);
            scheduler.wake(new);
        };
        let until = |what: &str, is: &dyn Fn() -> bool| {
            let began = Instant::now();
            while !is() {
                assert!(began.elapsed() < Duration::from_secs(20), "{what}");
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let places = scheduler.places.as_ref().unwrap();
        let held: Vec<_> = (0..split.places as u64).map(|n| places.take(n)).collect();
        let batch = |k: usize| (k * READS..(k + 1) * READS).map(read).collect::<Vec<_>>();
        send(0, batch(0).into_iter().chain([status(0)]).collect());
        until("the first batch waits", &|| places.waiting() == READS);
        send(RING_QUEUES, vec![read(3 * READS), status(2)]);
        until("the sound's read", &|| is_complete(array, 2));
        assert!(!is_complete(array, 0) && places.waiting() == READS);
        send(1, batch(1).into_iter().chain([status(1)]).collect());
        until("every worker waits", &|| places.waiting() == split.workers);
        // Two of the second batch run; the other four go with the queue, and so does its status.
        let closing = std::thread::spawn(move || close_lane_of(scheduler, 1));
        until("the queue is closed", &|| scheduler.lock().lanes.get(&1).is_some_and(|l| l.closed && l.reads.is_empty()));
        assert!(!closing.is_finished());
        drop(held);
        closing.join().unwrap();
        until("the first batch", &|| is_complete(array, 0));
        send(2, batch(2));
        until("all of it", &|| scheduler.lock().lanes.values().all(|l| l.reads.is_empty() && l.running.is_empty()));
        assert_eq!([status_result(array, 0), status_result(array, 1), status_result(array, 2)], [S_OK, E_PENDING, S_OK]);
        // SAFETY: the test's own bytes; the workers wrote them by the same addresses.
        let is = |i: usize| unsafe { std::slice::from_raw_parts(to[i].cast_const(), plain.len()) } == plain;
        assert!((0..READS).chain(2 * READS..3 * READS + 1).all(is));
        assert_eq!((READS..2 * READS).filter(|&i| is(i)).count(), split.workers - READS);
        assert_eq!((scheduler.lock().staged, places.waiting()), (0, 0));
        assert!(!to.iter().any(|&at| scheduler.lock().destinations.meets(at as usize, plain.len())));
        release(array);
        assert_eq!(release(file), 0);
        std::fs::remove_file(&path).unwrap();
    }

    fn queue_for_test() -> *mut Instance<Queue> {
        let desc = QueueDesc { source_type: 0, capacity: 8, priority: 0, name: std::ptr::null(), unknown: 1 };
        let mut raw = std::ptr::null_mut();
        assert_eq!(create_queue(std::ptr::null(), &desc, std::ptr::null(), &mut raw), S_OK);
        raw.cast()
    }

    #[test]
    fn cancelling_a_queue_leaves_an_overlapping_running_read_protected() {
        let _one = SCHEDULED.lock().unwrap_or_else(|e| e.into_inner());
        let (a, b) = (queue_for_test(), queue_for_test());
        let mut bytes = [0u8; 96];
        let source = [1u8; 32];
        let at = bytes.as_ptr() as usize;
        let r = Request {
            options: MEMORY_SOURCE, destination: bytes.as_mut_ptr().cast(), _page_offset: 0, destination_size: 32,
            source: source.as_ptr().cast(), offset: 0, source_size: 32, intermediate_size: 0, tag: 0, name: std::ptr::null(),
        };
        enqueue_request(a, &r);
        enqueue_request(b, &r);
        enqueue_request(b, &Request { destination: bytes[64..].as_mut_ptr().cast(), ..r });
        assert!(destination_in_flight(at + 64, 32));

        let scheduler = scheduler().unwrap();
        let job = {
            let mut lanes = scheduler.lock();
            // SAFETY: the test holds its newly created queue until `release`.
            let id = unsafe { (*a).state.id };
            // (One read to wake a worker for, and none the second time.)
            assert_eq!([lanes.submit(id), lanes.submit(id), lanes.submit(u64::MAX)], [1, 0, 0]);
            assert!(lanes.destinations.meets(at, 32));
            let job = lanes.start(Instant::now()).expect("the submitted read");
            assert_eq!(job.lane, id);
            job
        };
        close(b);
        assert!(!destination_in_flight(at + 64, 32));
        assert!(destination_in_flight(at + 31, 1));
        scheduler.lock().finish(&job, Err(E_INVALIDARG));
        assert!(!destination_in_flight(at, 32));
        release(a);
        release(b);
    }
}
