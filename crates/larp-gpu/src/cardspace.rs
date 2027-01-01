//! What makes the memory of the title's address space on the card ([`larp_native::space`]): its windows are reserved
//! buffers, its heaps are written by the processor in place where the device has GPU upload heaps, and are the card's
//! alone where not.
//!
//! **One order.** What windows show goes over a queue of its own, and what the processor wrote for heaps it cannot reach goes
//! behind it: on the same queue, or on the graphics queue, which waits for it. Whoever submits lists asks for all that was
//! decided until then and lets his queue wait on the card for one value ([`CardSpace::before`]); no thread waits.
//!
//! **Without upload heaps** the copy is one of each byte that changed since the last submission, whatever number of times
//! the title told of it ([`larp_native::changed`]): one stretch of upload memory a submission, taken again when the card
//! has read it.
//!
//! **What programs write** has memory the processor does not see, and the title fills some of it anew each frame. Those bytes
//! are read by the thread that is done with them, into upload memory ([`Staged`]); a submission only records their copies.
//!
//! **What lies here.** With `LARP_NATIVE=1` the title's buffer objects that the processor writes and the card reads
//! (`crate::bufobj`): their copies ([`crate::shadow`]) are the bytes at their own address, so whatever uses a copy, a draw, a
//! dispatch or a copy of the title's, uses this memory. So do the buffers that programs write (`crate::wcheap`) where one
//! host queue runs all lists (`crate::queues`), but for those the processor reads back and those of the title's alias pool.
//! Everything else lies where it did.
//!
//! **Programs write here.** Then a window has parts that lists write beside parts that they read. D3D12 allows that of a
//! buffer with no resource state and with one queue that writes ("One buffer, not one each" in `crate::ownedslab`). So the
//! windows have none, and what the processor wrote goes, where it is copied, on the graphics queue ahead of the lists.
//!
//! **Given back.** A place is another's once a submission started after the end of its frame has finished, and
//! [`FRAMES`] more frames have begun: a list recorded and not sent yet may name it ("Used again" in `crate::uppack`).
//!
//! **Places with no memory.** Where a read of a tile that is mapped to nothing can lose the card (`crate::sparse`, "Tiles of
//! zeros"), a window shows a heap of zeros there, from its making on. No program may write to such a place.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

use larp_native::space::{Card, EARLIER, GRANULE, HEAP, Home, Mapping, STEP, Space};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::Interface;

/// The heap of zeros windows show where they have no memory. (By single tiles the driver takes seconds for a window.)
const ZEROS: u64 = 16 << 20;
/// Upload memory is made in multiples of this.
const UPLOAD_STEP: u64 = 1 << 20;
/// The most upload lists kept for the next submissions (some ten a frame, a few frames in flight), and of those with more
/// memory than [`UPLOAD_STEP`].
const UPLOADS_KEPT: usize = 48;
const LONG_UPLOADS_KEPT: usize = 4;
/// Upload memory for bytes read ahead of a submission is made in pieces of this, and so many are kept free.
const ARENA: u64 = 8 << 20;
const ARENAS_KEPT: usize = 16;
/// A window's bytes.
const WINDOW: u64 = 2 * STEP;
/// Frames a place rests.
const FRAMES: u64 = 4;
/// The longest thing that lies here. (Microsoft's runtime takes no view that ends past a buffer's first 4 GiB.)
const LONGEST: u64 = 1 << 30;

pub(crate) struct CardSpace {
    space: Space<Memory>,
    ends: Mutex<Ends>,
}

/// The frames whose places rest.
#[derive(Default)]
struct Ends {
    /// The layer's frame when it was last looked at.
    seen: u64,
    /// The space's frame, the submission that has to finish, and the layer's frame that has to begin.
    resting: VecDeque<(u64, u64, u64)>,
}

/// See the module.
pub(crate) struct Memory {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    /// The queue that writes the windows, where programs do; and its fence for the copies on it.
    writer: Option<(ID3D12CommandQueue, ID3D12Fence)>,
    /// A page of zeros to copy from.
    zero: ID3D12Resource,
    in_place: bool,
    /// [`WINDOW`]. (Less in tests: the software device makes no buffer as long.)
    window: u64,
    zeros: Option<ID3D12Heap>,
    state: Mutex<State>,
    /// (Asked for after the state's lock, never before it.)
    staged: Mutex<Staged>,
}

struct Heap {
    heap: ID3D12Heap,
    /// Where the processor writes in place: its mapping is that address.
    _whole: Option<ID3D12Resource>,
}

struct Upload {
    /// None: no list of it had bytes to read at the submission.
    memory: Option<(ID3D12Resource, usize)>,
    bytes: u64,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    /// What the list copies that was read before: kept until the card is through.
    staged: Vec<Bytes>,
}

/// Upload memory for [`Staged`]. Whoever names a part of it holds it; free when only [`Staged`] does.
struct Arena {
    buffer: ID3D12Resource,
    at: usize,
    bytes: u64,
}

/// Title memory `from..from + len` as it was when the title was done with it, `at` bytes into upload memory.
struct Bytes {
    from: u64,
    len: u64,
    arena: std::sync::Arc<Arena>,
    at: u64,
}

impl Bytes {
    fn meets(&self, from: u64, to: u64) -> bool {
        self.from < to && from < self.from + self.len
    }
}

/// Bytes read by the threads that wrote them, for the next submission, in the order they were read.
#[derive(Default)]
struct Staged {
    bytes: Vec<Bytes>,
    /// The memory with how much of it is given out, the one in use last.
    arenas: Vec<(std::sync::Arc<Arena>, u64)>,
}

impl Staged {
    /// Room for `len` bytes. None: there is no memory.
    fn cut(&mut self, device: &ID3D12Device, len: u64) -> Option<(std::sync::Arc<Arena>, u64)> {
        let len = len.next_multiple_of(256);
        if self.arenas.last().is_none_or(|(a, used)| a.bytes - used < len) {
            // (Parts are given out under this lock alone, so what nobody else holds now stays free.)
            let free = self.arenas.iter().position(|(a, _)| a.bytes >= len && std::sync::Arc::strong_count(a) == 1);
            let arena = match free {
                Some(i) => self.arenas.remove(i).0,
                None => {
                    let bytes = len.max(ARENA);
                    let (buffer, at) = upload_memory(device, bytes).ok()?;
                    std::sync::Arc::new(Arena { buffer, at, bytes })
                }
            };
            self.arenas.push((arena, 0));
        }
        let (arena, used) = self.arenas.last_mut()?;
        let at = *used;
        *used += len;
        Some((arena.clone(), at))
    }

    /// Memory nobody holds goes, but for [`ARENAS_KEPT`] pieces.
    fn trim(&mut self) {
        let mut free = 0;
        self.arenas.retain(|(a, _)| {
            free += usize::from(std::sync::Arc::strong_count(a) == 1);
            std::sync::Arc::strong_count(a) > 1 || free <= ARENAS_KEPT && a.bytes <= 4 * ARENA
        });
    }
}

#[derive(Default)]
struct State {
    windows: HashMap<u32, ID3D12Resource>,
    heaps: HashMap<u32, Heap>,
    /// Decided, and not on the queue yet.
    asked: Vec<Mapping>,
    /// The last value put on the queue, and on the writer's fence.
    sent: u64,
    copied: u64,
    /// The value each queue waits for already, by its address.
    waited: HashMap<usize, u64>,
    /// Heaps no window shows once the queue has come so far.
    gone: VecDeque<(u64, Heap)>,
    /// Uploads, with the value behind which they are free.
    uploads: VecDeque<(u64, Upload)>,
}

// SAFETY: D3D12 objects are free-threaded, and the mapped addresses are used under the state's lock.
unsafe impl Send for Memory {}
// SAFETY: as above.
unsafe impl Sync for Memory {}

fn said(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |e| format!("{what}: {e}")
}

fn buffer(bytes: u64, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    }
}

fn heap(device: &ID3D12Device, kind: D3D12_HEAP_TYPE, bytes: u64) -> Result<ID3D12Heap, String> {
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: bytes,
        Properties: D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    };
    let mut made: Option<ID3D12Heap> = None;
    // SAFETY: a plain creation.
    unsafe { device.CreateHeap(&desc, &mut made) }.map_err(said("a heap"))?;
    made.ok_or_else(|| "no heap".into())
}

/// Upload memory of so many bytes, and where the processor writes it.
fn upload_memory(device: &ID3D12Device, bytes: u64) -> Result<(ID3D12Resource, usize), String> {
    let mut made: Option<ID3D12Resource> = None;
    let properties = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() };
    let mut at = std::ptr::null_mut();
    // SAFETY: a plain creation; the mapping stays as long as the buffer.
    unsafe {
        device
            .CreateCommittedResource(&properties, D3D12_HEAP_FLAG_NONE, &buffer(bytes, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_GENERIC_READ, None, &mut made)
            .map_err(said("upload memory"))?;
        let made = made.ok_or("no upload memory")?;
        made.Map(0, None, Some(&mut at)).map_err(said("upload memory's address"))?;
        Ok((made, at as usize))
    }
}

/// A reserved buffer of `bytes` with no resource state.
fn stateless(device: &ID3D12Device, bytes: u64) -> Result<ID3D12Resource, String> {
    let device: ID3D12Device10 = device.cast().map_err(said("a device that makes buffers without a state"))?;
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a plain creation.
    unsafe {
        device
            .CreateReservedResource2(&buffer(bytes, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS), D3D12_BARRIER_LAYOUT_UNDEFINED, None, None, None, &mut made)
            .map_err(said("a window"))?;
    }
    made.ok_or_else(|| "no window".into())
}

/// What a tile is to show.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Shows {
    Nothing,
    Tile(u32, u32),
}

/// `asked` with only the last word for each place, by window and heap, and places in a row with tiles in a row as one:
/// window, first place, what the first shows, how many.
fn runs(asked: &[Mapping]) -> Vec<(u32, u32, Shows, u32)> {
    let mut last: HashMap<(u32, u32), Shows> = HashMap::new();
    for m in asked {
        match *m {
            Mapping::Shows { window, tile, heap, at } => last.insert((window, tile), Shows::Tile(heap, at)),
            Mapping::Nothing { window, tile } => last.insert((window, tile), Shows::Nothing),
        };
    }
    let mut all: Vec<_> = last.into_iter().map(|((window, tile), shows)| (window, tile, shows, 1)).collect();
    let heap = |s: Shows| match s {
        Shows::Nothing => None,
        Shows::Tile(heap, _) => Some(heap),
    };
    all.sort_unstable_by_key(|r| (r.0, heap(r.2), r.1));
    all.dedup_by(|next, run| {
        let joins = next.0 == run.0
            && next.1 == run.1 + run.3
            && match (run.2, next.2) {
                (Shows::Nothing, Shows::Nothing) => true,
                (Shows::Tile(a, from), Shows::Tile(b, to)) => a == b && to == from + run.3,
                _ => false,
            };
        if joins {
            run.3 += next.3;
        }
        joins
    });
    all
}

impl Memory {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn done(&self) -> u64 {
        // SAFETY: a plain query.
        unsafe { self.fence.GetCompletedValue() }
    }

    /// `ranges`, each a place, how many, and the heap's tile (none: nothing), of one window and one heap.
    fn update(&self, window: &ID3D12Resource, heap: Option<&ID3D12Heap>, ranges: &[(u32, u32, Option<u32>)]) {
        let coords: Vec<_> = ranges.iter().map(|r| D3D12_TILED_RESOURCE_COORDINATE { X: r.0, ..Default::default() }).collect();
        let sizes: Vec<_> = ranges.iter().map(|r| D3D12_TILE_REGION_SIZE { NumTiles: r.1, ..Default::default() }).collect();
        let flags: Vec<_> = ranges.iter().map(|r| if r.2.is_some() { D3D12_TILE_RANGE_FLAG_NONE } else { D3D12_TILE_RANGE_FLAG_NULL }).collect();
        let from: Vec<u32> = ranges.iter().map(|r| r.2.unwrap_or(0)).collect();
        let counts: Vec<u32> = ranges.iter().map(|r| r.1).collect();
        let n = ranges.len() as u32;
        // SAFETY: a live window and heap of ours, arrays of `n` each, tiles that lie in both.
        unsafe {
            self.queue.UpdateTileMappings(
                window,
                n,
                Some(coords.as_ptr()),
                Some(sizes.as_ptr()),
                heap,
                n,
                Some(flags.as_ptr()),
                Some(from.as_ptr()),
                Some(counts.as_ptr()),
                D3D12_TILE_MAPPING_FLAG_NONE,
            );
        }
    }

    /// `n` places of a window from `at` on show nothing, or zeros.
    fn clear(&self, window: &ID3D12Resource, places: &[(u32, u32)]) {
        let Some(zeros) = &self.zeros else {
            let ranges: Vec<_> = places.iter().map(|&(at, n)| (at, n, None)).collect();
            return self.update(window, None, &ranges);
        };
        const RUN: u32 = (ZEROS / GRANULE) as u32;
        let ranges: Vec<_> = places
            .iter()
            .flat_map(|&(at, n)| (0..n).step_by(RUN as usize).map(move |i| (at + i, RUN.min(n - i), Some(0))))
            .collect();
        self.update(window, Some(zeros), &ranges);
    }

    /// Puts what was decided on the queue.
    fn send_mappings(&self, s: &mut State) {
        let asked = std::mem::take(&mut s.asked);
        let all = runs(&asked);
        for group in all.chunk_by(|a, b| a.0 == b.0 && matches!((a.2, b.2), (Shows::Nothing, Shows::Nothing)) || a.0 == b.0 && matches!((a.2, b.2), (Shows::Tile(x, _), Shows::Tile(y, _)) if x == y)) {
            let Some(window) = s.windows.get(&group[0].0) else { continue };
            match group[0].2 {
                Shows::Nothing => self.clear(window, &group.iter().map(|r| (r.1, r.3)).collect::<Vec<_>>()),
                Shows::Tile(heap, _) => {
                    // (A heap goes only after a word for each place that showed it, so none is asked for that is gone.)
                    let Some(heap) = s.heaps.get(&heap) else { continue };
                    let ranges: Vec<_> = group
                        .iter()
                        .map(|r| (r.1, r.3, match r.2 { Shows::Tile(_, at) => Some(at), Shows::Nothing => None }))
                        .collect();
                    self.update(window, Some(&heap.heap), &ranges);
                }
            }
        }
    }

    fn upload(&self, s: &mut State, bytes: u64) -> Result<Upload, String> {
        let done = self.copies_done();
        if let Some(i) = s.uploads.iter().position(|(value, u)| *value <= done && u.bytes >= bytes) {
            let (_, mut u) = s.uploads.remove(i).expect("found above");
            u.staged.clear();
            // SAFETY: the card is through with the list.
            unsafe {
                u.allocator.Reset().map_err(said("an upload list's memory"))?;
                u.list.Reset(&u.allocator, None).map_err(said("an upload list"))?;
            }
            return Ok(u);
        }
        let bytes = bytes.next_multiple_of(UPLOAD_STEP);
        let memory = if bytes == 0 { None } else { Some(upload_memory(&self.device, bytes)?) };
        let kind = if self.writer.is_some() { D3D12_COMMAND_LIST_TYPE_DIRECT } else { D3D12_COMMAND_LIST_TYPE_COPY };
        // SAFETY: plain creations.
        unsafe {
            let allocator: ID3D12CommandAllocator = self.device.CreateCommandAllocator(kind).map_err(said("an upload list's memory"))?;
            let list = self.device.CreateCommandList(0, kind, &allocator, None).map_err(said("an upload list"))?;
            Ok(Upload { memory, bytes, allocator, list, staged: Vec::new() })
        }
    }

    /// How far the copies are.
    fn copies_done(&self) -> u64 {
        // SAFETY: a plain query.
        self.writer.as_ref().map_or_else(|| self.done(), |(_, fence)| unsafe { fence.GetCompletedValue() })
    }

    /// Bytes at `from` are the card's from the next submission on, read here. False: they are to be marked instead.
    fn stage(&self, from: u64, len: u64) -> bool {
        let cut = self.staged().cut(&self.device, len);
        let Some((arena, at)) = cut else { return false };
        // SAFETY: mapped upload memory, this call's alone until it is in the list below.
        let there = unsafe { std::slice::from_raw_parts_mut((arena.at as u64 + at) as *mut u8, len as usize) };
        if !crate::host::read_title(from as *const u8, there) {
            return false;
        }
        self.staged().bytes.push(Bytes { from, len, arena, at });
        true
    }

    fn staged(&self) -> MutexGuard<'_, Staged> {
        self.staged.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Makes `cleared` zero, then copies what was `staged`, then title memory `changed`, to where it lies in the windows:
    /// recorded, and closed.
    fn copies(&self, s: &mut State, cleared: &[(u64, u64)], staged: &[Bytes], changed: &[(u64, u64)]) -> Result<Upload, String> {
        let u = self.upload(s, changed.iter().map(|(from, to)| to - from).sum())?;
        for &(from, to) in cleared {
            let Some(window) = s.windows.get(&((from / STEP) as u32)) else { continue };
            for at in (from..to).step_by(GRANULE as usize) {
                // SAFETY: the page is as long as a granule; the window's tiles are mapped ahead of this.
                unsafe { u.list.CopyBufferRegion(window, at % STEP, &self.zero, 0, GRANULE.min(to - at)) };
            }
        }
        // What was written later goes over what was there before.
        let behind = || -> Result<(), String> {
            let all = D3D12_GLOBAL_BARRIER {
                SyncBefore: D3D12_BARRIER_SYNC_COPY,
                SyncAfter: D3D12_BARRIER_SYNC_COPY,
                AccessBefore: D3D12_BARRIER_ACCESS_COPY_DEST,
                AccessAfter: D3D12_BARRIER_ACCESS_COPY_DEST,
            };
            let group = D3D12_BARRIER_GROUP {
                Type: D3D12_BARRIER_TYPE_GLOBAL,
                NumBarriers: 1,
                Anonymous: D3D12_BARRIER_GROUP_0 { pGlobalBarriers: &raw const all },
            };
            let list: ID3D12GraphicsCommandList7 = u.list.cast().map_err(said("a list with barriers"))?;
            // SAFETY: an open list; the barrier lives through the call.
            unsafe { list.Barrier(&[group]) };
            Ok(())
        };
        if !cleared.is_empty() && !(staged.is_empty() && changed.is_empty()) {
            behind()?;
        }
        // Those recorded since the last barrier.
        let mut beside: Vec<&Bytes> = Vec::new();
        for (i, b) in staged.iter().enumerate() {
            // (Bytes that are read again before the submission, all of them, need not go.)
            if staged[i + 1..].iter().any(|later| later.from <= b.from && later.from + later.len >= b.from + b.len) {
                continue;
            }
            if beside.iter().any(|before| before.meets(b.from, b.from + b.len)) {
                behind()?;
                beside.clear();
            }
            beside.push(b);
            let (mut at, end) = (b.from, b.from + b.len);
            while at < end {
                let to = ((at / STEP + 1) * STEP).min(end);
                if let Some(window) = s.windows.get(&((at / STEP) as u32)) {
                    // SAFETY: both are as long; the window's tiles are mapped ahead of this, and the arena is held by `b`.
                    unsafe { u.list.CopyBufferRegion(window, at % STEP, &b.arena.buffer, b.at + (at - b.from), to - at) };
                }
                at = to;
            }
        }
        if changed.iter().any(|&(from, to)| staged.iter().any(|b| b.meets(from, to))) {
            behind()?;
        }
        let mut at = 0;
        for &(from, to) in changed {
            let Some((buffer, start)) = &u.memory else { break };
            let len = to - from;
            // SAFETY: mapped memory of ours, as long as all of them together, which the card is through with.
            let there = unsafe { std::slice::from_raw_parts_mut((*start as u64 + at) as *mut u8, len as usize) };
            if let Some(window) = s.windows.get(&((from / STEP) as u32)) {
                // SAFETY: both buffers are as long; the window's tiles are mapped ahead of this on the same queue.
                let go = |i: u64, len: u64| unsafe { u.list.CopyBufferRegion(window, from % STEP + i, buffer, at + i, len) };
                if crate::host::read_title(from as *const u8, there) {
                    go(0, len);
                } else {
                    // Some page of it is gone. What is there goes, by the title's pages.
                    const PAGE: u64 = 4096;
                    let mut i = 0;
                    while i < len {
                        let n = (PAGE - (from + i) % PAGE).min(len - i);
                        if crate::host::read_title((from + i) as *const u8, &mut there[i as usize..(i + n) as usize]) {
                            go(i, n);
                        }
                        i += n;
                    }
                }
            }
            at += len;
        }
        // SAFETY: a list of ours.
        unsafe { u.list.Close() }.map_err(said("an upload list's end"))?;
        Ok(u)
    }

    /// Lets `queue` wait for the memory, unless it does.
    fn behind(&self, s: &mut State, queue: &ID3D12CommandQueue) -> Result<(), String> {
        let sent = s.sent;
        let waited = s.waited.entry(queue.as_raw() as usize).or_default();
        if self.done() < sent && *waited < sent {
            *waited = sent;
            // SAFETY: the value is on our queue already.
            unsafe { queue.Wait(&self.fence, sent) }.map_err(said("a wait for memory"))?;
        }
        Ok(())
    }
}

impl Card for Memory {
    fn window(&self, window: u32) -> Result<u64, String> {
        let made = stateless(&self.device, self.window)?;
        crate::host::name_kind(&made, || {
            format!("title addresses from {:#x}, begun {} tiles before", u64::from(window % EARLIER) * STEP, window / EARLIER)
        });
        // SAFETY: a plain query.
        let at = unsafe { made.GetGPUVirtualAddress() };
        let mut s = self.lock();
        if self.zeros.is_some() {
            self.clear(&made, &[(0, (self.window / GRANULE) as u32)]);
        }
        s.windows.insert(window, made);
        Ok(at)
    }

    fn heap(&self, n: u32, alone: bool) -> Result<usize, String> {
        let (made, whole, at) = if self.in_place && !alone {
            let made = heap(&self.device, D3D12_HEAP_TYPE_GPU_UPLOAD, HEAP)?;
            let mut whole: Option<ID3D12Resource> = None;
            let mut at = std::ptr::null_mut();
            // SAFETY: plain creations; the mapping stays as long as the buffer, which goes with the heap.
            unsafe {
                self.device
                    .CreatePlacedResource(&made, 0, &buffer(HEAP, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_COMMON, None, &mut whole)
                    .map_err(said("a heap's buffer"))?;
                whole.as_ref().ok_or("no buffer over a heap")?.Map(0, None, Some(&mut at)).map_err(said("a heap's address"))?;
            }
            (made, whole, at as usize)
        } else {
            (heap(&self.device, D3D12_HEAP_TYPE_DEFAULT, HEAP)?, None, 0)
        };
        crate::hostmem::heap(crate::hostmem::Pool::Copies, &made);
        self.lock().heaps.insert(n, Heap { heap: made, _whole: whole });
        Ok(at)
    }

    fn map(&self, mappings: &[Mapping]) {
        self.lock().asked.extend_from_slice(mappings);
    }

    unsafe fn copy(&self, from: u64, to: *mut u8, len: usize) {
        // SAFETY: the caller's.
        crate::host::read_title(from as *const u8, unsafe { std::slice::from_raw_parts_mut(to, len) });
    }

    fn gone(&self, heap: u32) {
        let mut s = self.lock();
        // What was asked for up to here goes first: it may name the heap.
        self.send_mappings(&mut s);
        if let Some(heap) = s.heaps.remove(&heap) {
            let behind = s.sent + 1;
            s.gone.push_back((behind, heap));
        }
    }
}

impl CardSpace {
    /// `in_place`: heaps are GPU upload heaps. `zeros`: places without memory show zeros. `writer`: the queue that runs all
    /// lists, for programs that write here.
    pub(crate) fn new(device: &ID3D12Device, in_place: bool, zeros: bool, writer: Option<&ID3D12CommandQueue>) -> Result<CardSpace, String> {
        CardSpace::with_windows(device, in_place, zeros, writer, WINDOW)
    }

    fn with_windows(device: &ID3D12Device, in_place: bool, zeros: bool, writer: Option<&ID3D12CommandQueue>, window: u64) -> Result<CardSpace, String> {
        // SAFETY: a plain creation.
        let fence = |_| unsafe { device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE) }.map_err(said("the copies' fence"));
        let writer = writer.map(|queue| fence(()).map(|fence| (queue.clone(), fence))).transpose()?;
        let (zero, at) = upload_memory(device, GRANULE)?;
        // SAFETY: mapped memory of ours of that length.
        unsafe { std::ptr::write_bytes(at as *mut u8, 0, GRANULE as usize) };
        let desc = D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_COPY, ..Default::default() };
        // SAFETY: plain creations.
        let (queue, fence) = unsafe {
            (
                device.CreateCommandQueue(&desc).map_err(said("the memory's queue"))?,
                device.CreateFence(0, D3D12_FENCE_FLAG_NONE).map_err(said("the memory's fence"))?,
            )
        };
        let zeros = zeros.then(|| heap(device, D3D12_HEAP_TYPE_DEFAULT, ZEROS)).transpose()?;
        Ok(CardSpace { space: Space::new(Memory { device: device.clone(), queue, fence, writer, zero, in_place, window, zeros, state: Mutex::default(), staged: Mutex::default() }), ends: Mutex::default() })
    }

    #[cfg(test)]
    fn space(&self) -> &Space<Memory> {
        &self.space
    }

    fn window(&self, n: u32) -> Option<ID3D12Resource> {
        self.space.host().lock().windows.get(&n).cloned()
    }

    /// The layer is in frame `now`; `started`, `finished`: its submissions.
    fn frames(&self, now: u64, started: u64, finished: u64) {
        let mut e = self.ends.lock().unwrap_or_else(|e| e.into_inner());
        if e.seen != now {
            e.seen = now;
            let ended = self.space.frame() - 1;
            e.resting.push_back((ended, started + 1, now + FRAMES));
        }
        let mut through = None;
        while e.resting.front().is_some_and(|&(_, after, begun)| after <= finished && begun <= now) {
            through = e.resting.pop_front().map(|r| r.0);
        }
        if let Some(frame) = through {
            self.space.through(frame);
        }
    }

    /// The title is done with `len` bytes at `start`, which somebody holds as `home`. What the processor cannot write in place
    /// is read here where programs write it: the title fills much of that each frame, and one thread submits.
    fn write(&self, start: u64, len: u64, home: Home) {
        if home != Home::Alone || !self.space.all_unseen(start, len) || !self.space.host().stage(start, len) {
            self.space.write(start, len);
        }
    }

    /// `len` bytes at `start`, new to who holds them, are zero for the lists sent from now on.
    fn clear(&self, start: u64, len: u64) {
        let end = start + len;
        let mut staged = self.space.host().staged();
        // What was read for who held them before is not for the new one. (What of it lies beside is owed still.)
        for b in staged.bytes.extract_if(.., |b| b.meets(start, end)) {
            if b.from < start {
                self.space.write(b.from, start - b.from);
            }
            if b.from + b.len > end {
                self.space.write(end, b.from + b.len - end);
            }
        }
        self.space.clear(start, len);
    }

    /// Lists sent to `queue` from now on find all memory held until now, with what the title said it was done with in it.
    pub(crate) fn before(&self, queue: &ID3D12CommandQueue) -> Result<(), String> {
        let m = self.space.host();
        let mut s = m.lock();
        // (Under the lock: another who submits now finds either these marks or the value behind their copy. The space asks
        // for the lock under its books', which this does not take.)
        let (cleared, bytes, changed) = {
            // (Together: what is made zero and then written is in one submission's work, or zero first.)
            let mut staged = m.staged();
            staged.trim();
            (self.space.cleared(), std::mem::take(&mut staged.bytes), self.space.changed())
        };
        let upload = if cleared.is_empty() && bytes.is_empty() && changed.is_empty() {
            Ok(None)
        } else {
            m.copies(&mut s, &cleared, &bytes, &changed).map(Some)
        };
        let upload = upload.inspect_err(|_| {
            // They are owed still, and go with the next submission.
            self.space.clear_again(&cleared);
            for (from, to) in changed.iter().copied().chain(bytes.iter().map(|b| (b.from, b.from + b.len))) {
                self.space.write(from, to - from);
            }
        });
        let upload = upload.map(|u| u.map(|u| Upload { staged: bytes, ..u }));
        let run = |queue: &ID3D12CommandQueue, u: &Upload| -> Result<(), String> {
            let list = u.list.cast().map_err(said("a list"))?;
            // SAFETY: a closed list of ours; what it names lives until it is through.
            unsafe { crate::listguard::execute(queue, &[Some(list)]) };
            Ok(())
        };
        let ours = m.writer.is_none() && matches!(upload, Ok(Some(_)));
        if !s.asked.is_empty() || ours || s.gone.back().is_some_and(|(value, _)| *value > s.sent) || s.sent == 0 {
            m.send_mappings(&mut s);
            if ours && let Ok(Some(u)) = &upload {
                run(&m.queue, u)?;
            }
            s.sent += 1;
            // SAFETY: our own queue and fence.
            unsafe { m.queue.Signal(&m.fence, s.sent) }.map_err(said("the memory's signal"))?;
        }
        let mut late = Ok(());
        match upload {
            Ok(Some(u)) => {
                let value = match &m.writer {
                    None => s.sent,
                    Some((writer, fence)) => {
                        m.behind(&mut s, writer)?;
                        run(writer, &u)?;
                        s.copied += 1;
                        // SAFETY: the writer's queue, under the submission lock, and our fence.
                        unsafe { crate::listguard::signal(writer, fence, s.copied) }.map_err(said("the copies' signal"))?;
                        if writer.as_raw() != queue.as_raw() {
                            // SAFETY: the value is on the writer's queue already.
                            unsafe { queue.Wait(fence, s.copied) }.map_err(said("a wait for copies"))?;
                        }
                        s.copied
                    }
                };
                s.uploads.push_back((value, u));
            }
            Ok(None) => {}
            Err(why) => late = Err(why),
        }
        let (done, copied) = (m.done(), m.copies_done());
        while s.gone.front().is_some_and(|(value, _)| *value <= done) {
            s.gone.pop_front();
        }
        // (What the card is through with holds no bytes for others: their memory is free for the next.)
        let mut long = 0;
        let mut kept = s.uploads.len();
        s.uploads.retain_mut(|(value, u)| {
            if *value > copied {
                return true;
            }
            u.staged.clear();
            long += usize::from(u.bytes > UPLOAD_STEP);
            let stays = kept <= UPLOADS_KEPT && (u.bytes <= UPLOAD_STEP || long <= LONG_UPLOADS_KEPT);
            kept -= usize::from(!stays);
            stays
        });
        m.behind(&mut s, queue)?;
        late
    }
}

/// The title's address space, where this run has it.
fn space() -> Option<&'static CardSpace> {
    static SPACE: OnceLock<Option<CardSpace>> = OnceLock::new();
    SPACE.get_or_init(|| {
        if larp_native::choice::side() != larp_native::pass::Side::Native
            || std::env::var("LARP_NATIVE_SPACE").is_ok_and(|v| v.trim() == "0")
        {
            return None;
        }
        let host = crate::host::host()?;
        let refused = |why: &str| tracing::warn!(why, "title addresses on the card: off, buffer objects lie where they did");
        // (A read of a place with no memory is defined from tier 2 on.)
        if host.caps.tiled_resources_tier < D3D12_TILED_RESOURCES_TIER_2.0 {
            refused("the device has no reserved buffers of tier 2");
            return None;
        }
        if !larp_shader::emit::root_end() {
            refused("LARP_ROOT_END=0: root buffers have no end, and neighbours lie behind them");
            return None;
        }
        let in_place = host.features.gpu_upload.on;
        let zeros = crate::sparse::zeros(host);
        // (`read`: what programs write lies where it did.)
        let read_only = std::env::var("LARP_NATIVE_SPACE").is_ok_and(|v| v.trim() == "read");
        let writer = (!read_only && crate::queues::for_kind(2) == crate::queues::GRAPHICS).then(|| &host.queues[crate::queues::GRAPHICS]);
        match CardSpace::new(&host.device, in_place, zeros, writer) {
            Ok(space) => {
                tracing::info!(in_place, zeros, written = writer.is_some(), "title addresses on the card: buffers lie at their own (LARP_NATIVE_SPACE)");
                Some(space)
            }
            Err(why) => {
                refused(&why);
                None
            }
        }
    })
    .as_ref()
}

/// Views of buffers made that ask nothing of a list, and objects whose views ask again since a write lock was opened anew.
pub(crate) static SETTLED: AtomicU64 = AtomicU64::new(0);
pub(crate) static REOPENED: AtomicU64 = AtomicU64::new(0);

/// Lasting tables published with no entry a list resolves for itself, and with some.
pub(crate) static LASTING: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Binds of lasting tables whose entries were asked about, and those answered by one look.
pub(crate) static BINDS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Whether views of buffers may ask nothing of the lists that use them ([`crate::shadow::Shadow::asks_nothing`]): with the
/// native recorder and one host queue. `LARP_NATIVE_SETTLED=0`: not.
pub(crate) fn settles() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = larp_native::choice::side() == larp_native::pass::Side::Native
            && crate::queues::for_kind(2) == crate::queues::GRAPHICS
            && !std::env::var("LARP_NATIVE_SETTLED").is_ok_and(|v| v.trim() == "0");
        if on {
            tracing::info!("views of buffers: held by the view, not by each list that uses it (LARP_NATIVE_SETTLED)");
        }
        on
    })
}

/// Whether buffer objects lie at their own addresses.
pub(crate) fn on() -> bool {
    space().is_some()
}

/// Constants are read in place only on 256 bytes. Off that each use of them is a copy: of the processor's for what it
/// writes itself; for what programs write one on the card, behind a wait for all stores before and between two changes of
/// state, 4 ms of a frame on an R9700. What begins off it lies elsewhere, where a copy begins on it.
const GRID: u64 = 256;

/// Copies of buffer objects made here since the start, and those that could not: none of the card's memory, or they begin
/// off [`GRID`]. Last, the copies of buffers that programs write.
static TAKEN: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Title memory `start..start + len` at its own address, until this goes.
pub(crate) struct Held {
    space: &'static CardSpace,
    start: u64,
    len: u64,
    home: Home,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.space.space.let_go(self.start, self.len);
    }
}

/// [`hold`] for a buffer that programs write.
pub(crate) fn hold_written(start: u64, len: u64) -> Option<(ID3D12Resource, u64, Held)> {
    space()?.space.host().writer.as_ref()?;
    let held = hold_as(start, len, Home::Alone)?;
    TAKEN[3].fetch_add(1, Ordering::Relaxed);
    Some(held)
}

/// Memory for the buffer object at `start`: its window, and where it begins there. Its bytes are the caller's to send
/// ([`Held::write`]). `None`: it is to lie elsewhere.
pub(crate) fn hold(start: u64, len: u64) -> Option<(ID3D12Resource, u64, Held)> {
    hold_as(start, len, Home::Card)
}

fn hold_as(start: u64, len: u64, home: Home) -> Option<(ID3D12Resource, u64, Held)> {
    let space = space()?;
    if !start.is_multiple_of(GRID) || len > LONGEST {
        TAKEN[2].fetch_add(1, Ordering::Relaxed);
        return None;
    }
    if !crate::shortmem::may_ask(crate::shortmem::Of::Card, len) {
        return None;
    }
    if let Err(why) = space.space.hold(start, len, home) {
        if TAKEN[1].fetch_add(1, Ordering::Relaxed) < 8 {
            tracing::warn!(?why, start = format_args!("{start:#x}"), len, "title addresses on the card: a buffer object lies elsewhere");
        }
        return None;
    }
    let held = Held { space, start, len, home };
    let window = space.window((start / STEP) as u32)?;
    TAKEN[0].fetch_add(1, Ordering::Relaxed);
    Some((window, start % STEP, held))
}

impl Held {
    /// The title is done with the first `len` bytes: the lists sent from now on find them.
    pub(crate) fn write(&self, len: u64) {
        self.space.write(self.start, len.min(self.len), self.home);
    }

    /// All of it is zero for the first lists that find it.
    pub(crate) fn clear(&self) {
        self.space.clear(self.start, self.len);
    }

    /// A buffer in which `address` lies on an element of `element` bytes, and where.
    pub(crate) fn on_grid(&self, address: u64, element: u64) -> Option<(ID3D12Resource, u64)> {
        let left = (self.start + self.len).checked_sub(address).filter(|left| *left != 0)?;
        let (window, at) = self.space.space.on_grid(address, left, element)?;
        Some((self.space.window(window)?, at))
    }
}

/// Ahead of what is sent to `queue`, under the submission lock ([`CardSpace::before`]).
pub(crate) fn before(queue: &ID3D12CommandQueue) {
    let Some(space) = space() else { return };
    let now = crate::frame::current();
    let (started, finished) = crate::host::submissions();
    space.frames(now, started, finished);
    if let Err(why) = space.before(queue) {
        static SAID: AtomicU64 = AtomicU64::new(0);
        if SAID.fetch_add(1, Ordering::Relaxed) < 8 {
            tracing::warn!(why, "title addresses on the card: bytes are late");
        }
    }
    static SAID_AT: AtomicU64 = AtomicU64::new(0);
    if now >= SAID_AT.load(Ordering::Relaxed) + 600 {
        SAID_AT.store(now, Ordering::Relaxed);
        let c = space.space.counts();
        let [here, refused, off, written] = [0, 1, 2, 3].map(|i| TAKEN[i].load(Ordering::Relaxed));
        tracing::info!(
            "title addresses on the card: {here} copies of buffers made so far, {written} of them for programs to write, {refused} refused, {off} not on {GRID} bytes or too long; {} MB held in {} MB of heaps, \
             {} MB of them the card's alone, {} times two kinds in one tile, {} tiles mapped; {} views of buffers made that ask nothing of a list, {} objects written again since; lasting tables published {} with no entry left to each list, {} with some; bound {} times by asking, {} by one look",
            c.held >> 20,
            c.heaps >> 20,
            c.alone >> 20,
            c.mixed,
            c.mapped,
            SETTLED.load(Ordering::Relaxed),
            REOPENED.load(Ordering::Relaxed),
            LASTING[0].load(Ordering::Relaxed),
            LASTING[1].load(Ordering::Relaxed),
            BINDS[0].load(Ordering::Relaxed),
            BINDS[1].load(Ordering::Relaxed)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_shows_what_was_asked_for_last_and_rows_are_one_call() {
        let shows = |tile, heap, at| Mapping::Shows { window: 1, tile, heap, at };
        let asked = [shows(4, 0, 0), shows(5, 0, 1), shows(6, 0, 2), shows(9, 2, 7), Mapping::Nothing { window: 1, tile: 9 }, shows(5, 3, 0)];
        assert_eq!(
            runs(&asked).iter().map(|r| (r.1, r.3, r.2 == Shows::Nothing)).collect::<Vec<_>>(),
            [(9, 1, true), (4, 1, false), (6, 1, false), (5, 1, false)]
        );
        assert_eq!(runs(&asked[..3]).len(), 1);
    }

    struct Reader {
        queue: ID3D12CommandQueue,
        fence: ID3D12Fence,
        device: ID3D12Device,
        n: u64,
    }

    impl Reader {
        fn new(device: &ID3D12Device) -> Reader {
            // SAFETY: plain creations.
            unsafe {
                Reader {
                    queue: device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).unwrap(),
                    fence: device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap(),
                    device: device.clone(),
                    n: 0,
                }
            }
        }

        /// What the card finds at a title address, in the window it begins in.
        fn read(&mut self, c: &CardSpace, address: u64, len: u64) -> Vec<u8> {
            c.before(&self.queue).unwrap();
            let window = c.space().host().lock().windows[&((address / STEP) as u32)].clone();
            // SAFETY: plain creations and copies of ours, waited for.
            unsafe {
                let mut back: Option<ID3D12Resource> = None;
                let properties = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
                self.device
                    .CreateCommittedResource(&properties, D3D12_HEAP_FLAG_NONE, &buffer(len, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_COPY_DEST, None, &mut back)
                    .unwrap();
                let back = back.unwrap();
                let allocator: ID3D12CommandAllocator = self.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
                let list: ID3D12GraphicsCommandList = self.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
                list.CopyBufferRegion(&back, 0, &window, address % STEP, len);
                list.Close().unwrap();
                self.queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
                self.n += 1;
                self.queue.Signal(&self.fence, self.n).unwrap();
                self.fence.SetEventOnCompletion(self.n, windows::Win32::Foundation::HANDLE::default()).unwrap();
                let mut at = std::ptr::null_mut();
                back.Map(0, None, Some(&mut at)).unwrap();
                std::slice::from_raw_parts(at as *const u8, len as usize).to_vec()
            }
        }
    }

    #[test]
    fn a_place_rests_until_a_later_submission_is_done_and_some_frames_have_begun() {
        let _one = crate::softdevice::one();
        let Some(device) = software() else { return };
        let c = CardSpace::with_windows(&device, false, false, None, 64 << 20).unwrap();
        let at = 40 * STEP;
        c.frames(1, 10, 10);
        c.space().hold(at, 100, Home::Card).unwrap();
        c.space().let_go(at, 100);
        c.frames(2, 20, 19);
        // Enough frames, and the submission after the frame is not through.
        c.frames(9, 30, 20);
        assert!(c.space().card(at).is_some());
        c.frames(9, 30, 21);
        assert_eq!(c.space().card(at), None);
        // Through, and too few frames.
        c.space().hold(at, 100, Home::Card).unwrap();
        c.space().let_go(at, 100);
        c.frames(10, 30, 30);
        c.frames(13, 40, 40);
        assert!(c.space().card(at).is_some());
        c.frames(14, 40, 40);
        assert_eq!(c.space().card(at), None);
    }

    fn software() -> Option<ID3D12Device> {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain queries and creations.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).ok()?;
            let adapter: IDXGIAdapter = factory.EnumWarpAdapter().ok()?;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).ok()?;
        }
        device
    }

    fn has_upload_heaps(device: &ID3D12Device) -> bool {
        let mut o = D3D12_FEATURE_DATA_D3D12_OPTIONS16::default();
        // SAFETY: a plain query of that size.
        unsafe { device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS16, (&raw mut o).cast(), size_of_val(&o) as u32) }.is_ok()
            && o.GPUUploadHeapSupported.as_bool()
    }

    /// The same for heaps the processor writes in place and for those it does not reach.
    fn the_card_reads_what_the_title_wrote(device: &ID3D12Device, in_place: bool, zeros: bool, written: bool) {
        const G: usize = GRANULE as usize;
        let mut reader = Reader::new(device);
        let c = CardSpace::with_windows(device, in_place, zeros, written.then_some(&reader.queue), 64 << 20).unwrap();
        // The title's memory: ours, where a step begins, as the windows are short.
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        let at = (32..512)
            // SAFETY: asks for free addresses.
            .map(|step| unsafe { VirtualAlloc((step * STEP) as *const _, 4 * G, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) } as u64)
            .find(|at| *at != 0)
            .expect("the beginning of a step is free");
        // SAFETY: just made, as long, and let go at the end.
        let title = unsafe { std::slice::from_raw_parts_mut(at as *mut u8, 4 * G) };
        title.iter_mut().enumerate().for_each(|(i, b)| *b = (i * 7 + i / 253) as u8);
        c.space().hold(at, 3 * GRANULE, Home::Card).unwrap();
        c.space().write(at, 3 * GRANULE);
        assert!(reader.read(&c, at, 3 * GRANULE) == title[..3 * G]);
        // Three bytes over a granule's end, told of twice, and beside them one nobody told of.
        title[G - 2..G + 2].fill(0xee);
        c.space().write(at + GRANULE - 2, 3);
        c.space().write(at + GRANULE - 2, 3);
        let there = reader.read(&c, at + GRANULE - 2, 4);
        assert_eq!(there[..3], [0xee; 3]);
        assert_ne!(there[3], 0xee);
        // Zeros, and what is written after them over them.
        c.space().clear(at + 100, 2 * GRANULE);
        c.space().write(at + 200, 50);
        let there = reader.read(&c, at, 3 * GRANULE);
        assert!(there[..98] == title[..98] && there[200..250] == title[200..250]);
        assert!(there[100..200].iter().chain(&there[250..2 * G + 100]).all(|b| *b == 0));
        assert!(there[2 * G + 100..] == title[2 * G + 100..3 * G]);
        // Its memory goes to another address, and comes with that one's bytes.
        c.space().let_go(at, 3 * GRANULE);
        c.space().through(0);
        assert_eq!(c.space().card(at), None);
        c.space().hold(at + 3 * GRANULE, GRANULE, Home::Card).unwrap();
        c.space().write(at + 3 * GRANULE, GRANULE);
        assert!(reader.read(&c, at + 3 * GRANULE, GRANULE) == title[3 * G..]);
        // SAFETY: a plain query.
        unsafe { device.GetDeviceRemovedReason() }.unwrap();
        // SAFETY: made above; nobody reads it any more.
        unsafe { VirtualFree(at as *mut _, 0, MEM_RELEASE) };
    }

    #[test]
    fn the_card_reads_what_the_title_wrote_on_the_software_device() {
        let _one = crate::softdevice::one();
        let Some(device) = software() else { return };
        let has = has_upload_heaps(&device);
        println!("written in place too: {has}");
        for written in [false, true] {
            the_card_reads_what_the_title_wrote(&device, false, false, written);
            the_card_reads_what_the_title_wrote(&device, false, true, written);
            if has {
                the_card_reads_what_the_title_wrote(&device, true, true, written);
            }
        }
        if has {
            both_kinds_of_memory_in_one_window(&device);
        }
    }

    fn both_kinds_of_memory_in_one_window(device: &ID3D12Device) {
        const G: usize = GRANULE as usize;
        let mut reader = Reader::new(device);
        let c = CardSpace::with_windows(device, true, true, Some(&reader.queue), 64 << 20).unwrap();
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        let at = (32..512)
            // SAFETY: asks for free addresses.
            .map(|step| unsafe { VirtualAlloc((step * STEP) as *const _, 3 * G, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) } as u64)
            .find(|at| *at != 0)
            .expect("the beginning of a step is free");
        // SAFETY: just made, as long, and let go at the end.
        let title = unsafe { std::slice::from_raw_parts_mut(at as *mut u8, 3 * G) };
        title.iter_mut().enumerate().for_each(|(i, b)| *b = (i * 5 + i / 251) as u8);
        let half = GRANULE + 4096;
        c.space().hold(at, half, Home::Alone).unwrap();
        c.space().clear(at, half);
        c.space().hold(at + half, GRANULE, Home::Card).unwrap();
        c.space().write(at + half, GRANULE);
        // (Read at the call: what the title writes there after it is not the card's before it says so again.)
        c.write(at + 512, 256, Home::Alone);
        let then = title[512..768].to_vec();
        title[512..768].fill(7);
        let there = reader.read(&c, at, 3 * GRANULE);
        assert!(there[..512].iter().chain(&there[768..half as usize]).all(|b| *b == 0));
        assert!(there[512..768] == then[..] && there[half as usize..] == title[half as usize..]);
        // Of several in one submission the last one's bytes stay, also where they lie over a part of an earlier one's.
        c.write(at, 1024, Home::Alone);
        title[256..512].fill(9);
        c.write(at + 256, 256, Home::Alone);
        title[..256].fill(11);
        c.write(at, 128, Home::Alone);
        let first = title[128];
        let there = reader.read(&c, at, 1024);
        assert!(there[..128].iter().all(|b| *b == 11) && there[128] != first && there[256..512].iter().all(|b| *b == 9));
        assert!(there[512..768].iter().all(|b| *b == 7));
        // What was read for who held it before does not go over the zeros of the next.
        c.write(at, 1024, Home::Alone);
        c.clear(at, 512);
        let there = reader.read(&c, at, 1024);
        assert!(there[..512].iter().all(|b| *b == 0) && there[512..768].iter().all(|b| *b == 7));
        // SAFETY: made above; nobody reads it any more.
        unsafe { VirtualFree(at as *mut _, 0, MEM_RELEASE) };
    }
}
