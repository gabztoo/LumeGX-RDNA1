//! Command allocators and command lists. A list keeps
//! the console head the title's inlined code reads, with the put pointer
//! and every limit zero so every command arrives as a table call. Lists
//! take the older or the newer table by how the device was created.

use std::cell::UnsafeCell;
use std::mem::offset_of;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use lgx_gpu_common::object::{
    self, ALLOCATOR, LIST as KIND, answer, guid, hand_out, missing_table, release_boxed,
};

use super::{
    E_FAIL, E_INVALIDARG, HRESULT, IID_DEVICE_CHILD, IID_OBJECT, IID_PAGEABLE, IID_UNKNOWN, Iid, Object,
    S_OK, Table, This, d3d12_object, device, is_ours, once, parent_device,
};
use crate::mem::retire::Recording;
use crate::rec::barrier;
use crate::rec::gate::{self, Segment};
use crate::rec::state::{Kept, Track};
use crate::rec::{self, AllocState, ListState, calls, clear, copy, dispatch, draw, indirect, query};

pub const ALLOCATOR_IID: Iid =
    guid(0x6102dee4, 0xaf59, 0x4b09, [0xb9, 0x99, 0xb4, 0x4d, 0x73, 0xf0, 0x9b, 0x24]);
const ALLOCATOR_IIDS: [Iid; 5] = [ALLOCATOR_IID, IID_PAGEABLE, IID_DEVICE_CHILD, IID_OBJECT, IID_UNKNOWN];

/// The list interfaces up to the console's `ID3D12GraphicsCommandList6`
/// (which the title asks for), then the device child's.
const LIST_IIDS: [Iid; 11] = [
    guid(0x7116d91c, 0xe7e4, 0x47ce, [0xb8, 0xc6, 0xec, 0x81, 0x68, 0xf4, 0x37, 0xe5]),
    guid(0x5b160d0f, 0xac1b, 0x4185, [0x8b, 0xa8, 0xb3, 0xae, 0x42, 0xa5, 0xa4, 0x55]),
    guid(0x553103fb, 0x1fe7, 0x4557, [0xbb, 0x38, 0x94, 0x6d, 0x7d, 0x0e, 0x7c, 0xa7]),
    guid(0x38c3e585, 0xff17, 0x412c, [0x91, 0x50, 0x4f, 0xc6, 0xf9, 0xd7, 0x2a, 0x28]),
    guid(0x6fda83a7, 0xb84c, 0x4e38, [0x9a, 0xc8, 0xc7, 0xbd, 0x22, 0x01, 0x6b, 0x3d]),
    guid(0x8754318e, 0xd3a9, 0x4541, [0x98, 0xcf, 0x64, 0x5b, 0x50, 0xdc, 0x48, 0x74]),
    guid(0x55050859, 0x4024, 0x474c, [0x98, 0xcf, 0x64, 0x5b, 0x51, 0xdc, 0x48, 0x74]),
    guid(0xc3827890, 0x4024, 0x474c, [0x98, 0xcf, 0x64, 0x5b, 0x51, 0xdc, 0x48, 0x74]),
    IID_DEVICE_CHILD,
    IID_OBJECT,
    IID_UNKNOWN,
];

/// List table length (160 slots, both layouts).
pub const SLOTS: usize = 160;
/// Allocator table: IUnknown 3, object 4, device child 1, allocator 2, room.
pub const ALLOCATOR_SLOTS: usize = 24;

/// The newer layout's slot for an older one: two methods were added
/// before ExecuteIndirect (0x1d8 → 0x1e8), everything from there moves
///
pub const fn newer_slot(slot: usize) -> usize {
    if slot >= 59 { slot + 2 } else { slot }
}

#[repr(C)]
struct Allocator {
    obj: Object,
    kind: u32,
    p: AllocState,
}
const _: () = assert!(offset_of!(Allocator, kind) == 0x10);

/// The console head, then ours from [`PRIVATE`].
#[repr(C)]
struct List {
    obj: Object,
    kind: u32,
    _p: u32,
    /// Put pointer, then the plain, draw, API and unbiased API limits: all
    /// zero, so every inline packet check fails.
    put: [u64; 5],
    reserved: [u32; 64],
    cpu: u32,
    gfx_headers: [u32; 128],
    cs_headers: [u32; 128],
    /// The newer title's state flush copies a pipeline's packet here.
    pso_shadow: [u32; 8],
    /// Placeholder for the newer layout past +0x564, whose size is U
    /// 1 KiB kept zero for the title.
    newer: [u32; 256],
    /// Up to [`PRIVATE`]; filled with [`CANARY`], so a title write past
    /// the placeholder is seen (logged once).
    tail: [u8; 28],
    p: ListPriv,
}

/// Ours, past the console head.
struct ListPriv {
    newer: bool,
    open: AtomicBool,
    /// The allocator given at creation or the last reset.
    allocator: AtomicUsize,
    /// The recording state, touched only by the thread recording the list.
    state: UnsafeCell<ListState>,
    /// What it does to the title's trees, touched as the state is.
    trees: UnsafeCell<crate::trees::Ops>,
}

impl Drop for ListPriv {
    /// Freed while open: its command buffer takes no more.
    fn drop(&mut self) {
        if *self.open.get_mut()
            && let Some(cb) = self.state.get_mut().recording()
        {
            rec::leases::close(cb);
        }
    }
}

/// Layout.
pub const PUT: usize = 0x18;
pub const PSO_SHADOW: usize = 0x544;
/// Where the newer layout's known part ends, and our placeholder's end.
pub const NEWER_KNOWN_END: usize = 0x564;
pub const NEWER_END: usize = 0x964;
/// Start of the private part.
pub const PRIVATE: usize = 0x980;
const CANARY: u8 = 0xa5;
const _: () = {
    assert!(offset_of!(List, kind) == 0x10);
    assert!(offset_of!(List, put) == PUT);
    assert!(offset_of!(List, reserved) == 0x40);
    assert!(offset_of!(List, cpu) == 0x140);
    assert!(offset_of!(List, gfx_headers) == 0x144);
    assert!(offset_of!(List, cs_headers) == 0x344);
    assert!(offset_of!(List, pso_shadow) == PSO_SHADOW);
    assert!(offset_of!(List, newer) == NEWER_KNOWN_END);
    assert!(offset_of!(List, newer) + size_of::<[u32; 256]>() == NEWER_END);
    assert!(offset_of!(List, tail) == NEWER_END);
    assert!(offset_of!(List, p) == PRIVATE);
};

/// The recording state of list `this` (ours).
pub(crate) fn state<'a>(this: This) -> &'a mut ListState {
    // SAFETY: `this` is one of our lists; one thread records a list at a
    // time (the console's rule and D3D12's), and each call takes the state
    // once and drops it before returning.
    unsafe { &mut *private(this).state.get() }
}

/// What list `this` (ours) does to the title's trees.
pub(crate) fn trees_of<'a>(this: This) -> &'a mut crate::trees::Ops {
    // SAFETY: as [`state`].
    unsafe { &mut *private(this).trees.get() }
}

/// The recording state of list `p`, for the harness's checks; `None` if
/// `p` is not one of our lists.
///
/// # Safety
/// No thread records `p` while the reference lives.
pub unsafe fn state_of<'a>(p: This) -> Option<&'a ListState> {
    is_list(p).then(|| &*state(p))
}

/// The allocator state of list `this` (ours): its slabs.
pub(crate) fn allocator_of<'a>(this: This) -> &'a AllocState {
    allocator_state(private(this).allocator.load(Ordering::Relaxed))
}

fn allocator_state<'a>(allocator: usize) -> &'a AllocState {
    // SAFETY: a list keeps one of our allocators; the title keeps it alive
    // while lists recorded on it are recorded or executing.
    unsafe { &(*(allocator as *const Allocator)).p }
}

/// Opens list `this` on `allocator`: a command buffer of the allocator's pool (one left open from an earlier
/// recording is abandoned to its pool's next reset).
fn open_host(s: &mut ListState, allocator: &AllocState) {
    s.allocator = Some(std::ptr::NonNull::from(allocator));
    s.open = Some(Recording::open());
    let cb = rec::open_host_list(s.kind, allocator);
    s.broken = cb.is_none() && allocator.records();
    s.record_into(cb);
}

/// What a submission takes from a list: its closed host lists in order, each with the gates in front of it (back
/// to the pool after) and its title writes, and the allocator to mark.
pub(crate) struct Taken<'a> {
    pub segs: Vec<Segment>,
    pub alloc: &'a AllocState,
    /// Keeps what the lists may name until the submission is out.
    pub open: Option<Recording>,
    /// Told where the submission went, for a kept list.
    pub track: Option<Arc<Track>>,
    /// The list is only a full wait: it has no host lists, and the queue's own full barrier goes out in its place.
    pub wait: bool,
}

/// What a submission takes from list `this` (ours, closed). A closed list executed again without a reset runs again
/// as recorded (D3D12's rule and the console's: the title records its preamble lists once and executes them in every
/// submission, `submit_thread_main` 0x142482660): its kept host lists, gates and writes go out again. D3D12 refuses a
/// list whose earlier execution has not finished, so then it waits for it (up to 5 s, like an allocator reset). A list
/// of global barriers at most (the preamble lists: a cache action and a full wait, device creator 0x142478440) is a
/// full wait for earlier work at every execution: the queue's own full barrier goes out, no host list.
/// Refused (counted) when its allocator was reset since, or when the recording held scratch chunks (let go at the
/// first execution's end).
pub(crate) fn take_for_submit<'a>(this: This) -> Option<Taken<'a>> {
    let p = private(this);
    let s = state(this);
    let alloc = allocator_state(p.allocator.load(Ordering::Acquire));
    if !s.lives.is_empty() {
        crate::mem::target_pool::check::sent(std::mem::take(&mut s.lives));
    }
    let mut segs = std::mem::take(&mut s.segs);
    let open = s.open.take().map(Recording::taken);
    match s.take_recording() {
        Some(list) => segs.push(Segment { list, gates: std::mem::take(&mut s.gates), marks: std::mem::take(&mut s.marks), ends: false }),
        None if segs.is_empty() => {
            let taken = again(s, alloc)?;
            if !taken.wait {
                trees_of(this).executed(alloc);
            }
            return Some(taken);
        }
        None => {}
    }
    trees_of(this).executed(alloc);
    // (Of a last part that has no host list.)
    if let Some(last) = segs.last_mut() {
        last.marks.append(&mut s.marks);
    }
    let wait = !s.work && !s.texture_barriers && segs.len() == 1 && segs[0].gates.is_empty() && segs[0].marks.is_empty();
    s.work = false;
    if let Some(k) = s.kept.take() {
        k.retire(s.kind);
    }
    if wait {
        drop(segs);
        let track = Arc::new(Track::default());
        s.kept = Some(Kept { segs: Vec::new(), generation: alloc.generation(), track, wait: true });
        return Some(Taken { segs: Vec::new(), alloc, open, track: None, wait: true });
    }
    let track = Arc::new(Track::default());
    track.taken();
    s.kept = Some(Kept { segs: segs.clone(), generation: alloc.generation(), track: track.clone(), wait: false });
    Some(Taken { segs, alloc, open, track: Some(track), wait: false })
}

/// A closed list executed again: what its last submission took, if it can run again.
fn again<'a>(s: &mut ListState, alloc: &'a AllocState) -> Option<Taken<'a>> {
    use crate::counters::{Counter, bump};
    if crate::rec::device().is_none() {
        return None;
    }
    let refuse = |why: &str| {
        bump(Counter::ListsAgainRefused);
        once!(warn, why, "lgx: a list executed again without a reset is not sent");
        None
    };
    let Some(k) = s.kept.as_ref() else { return refuse("it held scratch memory or was never submitted") };
    if k.generation != alloc.generation() {
        return refuse("its allocator was reset since");
    }
    if k.wait {
        bump(Counter::ListsAgain);
        return Some(Taken { segs: Vec::new(), alloc, open: None, track: None, wait: true });
    }
    if !k.track.idle(Duration::ZERO) {
        once!(warn, "lgx: a list executed again while its earlier execution runs; waiting for it");
        if !k.track.idle(Duration::from_secs(5)) {
            return refuse("its earlier execution did not finish");
        }
    }
    k.track.taken();
    bump(Counter::ListsAgain);
    Some(Taken { segs: k.segs.clone(), alloc, open: Some(Recording::again()), track: Some(k.track.clone()), wait: false })
}

fn private<'a>(this: This) -> &'a ListPriv {
    // SAFETY: `this` is one of our lists; only the private part is
    // referenced, the console head stays the title's.
    unsafe { &(*this.cast::<List>()).p }
}

/// Checks what the title must leave alone: the put pointer and limits
/// zero, the canary past the placeholder intact. Logged once each.
fn check_head(this: This) {
    let l = this.cast::<List>();
    // SAFETY: `this` is one of our lists; plain reads of its head.
    let (put, tail) = unsafe { ((&raw const (*l).put).read_volatile(), (&raw const (*l).tail).read_volatile()) };
    if put != [0; 5] {
        once!(error, ?put, "lgx: a list's put pointer or limits are not zero");
    }
    debug_assert_eq!(put, [0; 5], "list put and limits must stay zero");
    if tail != [CANARY; 28] {
        once!(warn, "lgx: the title wrote past list+{NEWER_END:#x}: the newer layout is larger (A4 §7.5)");
    }
}

/// Device `CreateCommandAllocator(kind, iid, out)` (0x48).
pub(crate) extern "system" fn create_allocator(_: This, kind: u32, iid: *const Iid, out: *mut This) -> HRESULT {
    let allocator = Box::new(Allocator { obj: Object::new(&ALLOCATOR_TABLE), kind, p: AllocState::new(kind) });
    hand_out(ALLOCATOR, allocator, iid, &ALLOCATOR_IIDS, out)
}

fn make(kind: u32, allocator: This, iid: *const Iid, out: *mut This) -> HRESULT {
    if !is_ours(allocator, &ALLOCATOR_TABLE) {
        tracing::error!("lgx: list made without one of our allocators");
        super::put(out, std::ptr::null());
        return E_INVALIDARG;
    }
    let newer = device::newer();
    let mut s = ListState::new(kind);
    open_host(&mut s, allocator_state(allocator as usize));
    let list = Box::new(List {
        obj: Object::new(if newer { &NEWER_TABLE } else { &OLD_TABLE }),
        kind,
        _p: 0,
        put: [0; 5],
        reserved: [0; 64],
        cpu: 0,
        gfx_headers: [0; 128],
        cs_headers: [0; 128],
        pso_shadow: [0; 8],
        newer: [0; 256],
        tail: [CANARY; 28],
        p: ListPriv {
            newer,
            open: AtomicBool::new(true),
            allocator: AtomicUsize::new(allocator as usize),
            state: UnsafeCell::new(s),
            trees: Default::default(),
        },
    });
    hand_out(KIND, list, iid, &LIST_IIDS, out)
}

/// Device `CreateCommandList(nodes, kind, allocator, pipeline, iid, out)`
/// (0x60). Lists start open.
pub(crate) extern "system" fn create_list(
    _: This,
    _nodes: u32,
    kind: u32,
    allocator: This,
    _pipeline: This,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    make(kind, allocator, iid, out)
}

/// `CreateCommandListX`'s description.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct ListDesc {
    pub kind: u32,
    pub flags: u32,
    pub nodes: u32,
    pub barrier_batch: u32,
}

/// Device `CreateCommandListX(desc, allocator, pipeline, iid, out)` (0x248).
pub(crate) extern "system" fn create_list_x(
    _: This,
    desc: *const ListDesc,
    allocator: This,
    _pipeline: This,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        super::put(out, std::ptr::null());
        return E_INVALIDARG;
    };
    make(desc.kind, allocator, iid, out)
}

extern "system" fn allocator_query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    answer(ALLOCATOR, iid, object::is(iid, &ALLOCATOR_IIDS).then_some(this), out)
}

extern "system" fn allocator_release(this: This) -> u32 {
    release_boxed::<Allocator>(this)
}

/// Allocator 0x40 `Reset`: once the card is past it, the host allocator
/// is reset and the slabs rewound.
extern "system" fn allocator_reset(this: This) -> HRESULT {
    // SAFETY: called through our table, so `this` is one of our allocators.
    if unsafe { &(*this.cast::<Allocator>()).p }.reset() { S_OK } else { E_FAIL }
}

extern "system" fn list_query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    answer(KIND, iid, object::is(iid, &LIST_IIDS).then_some(this), out)
}

extern "system" fn list_release(this: This) -> u32 {
    release_boxed::<List>(this)
}

/// 0x40 `GetType`.
extern "system" fn list_type(this: This) -> u32 {
    // SAFETY: `this` is one of our lists; the kind is ours to read.
    unsafe { (&raw const (*this.cast::<List>()).kind).read() }
}

/// 0x48 `Close`.
extern "system" fn close(this: This) -> HRESULT {
    check_head(this);
    if !private(this).open.swap(false, Ordering::AcqRel) {
        return E_FAIL;
    }
    let s = state(this);
    // Finish the last indirect table on the recording thread, before submission.
    s.close_records();
    rec::home::at_end(s);
    if let Some(cb) = s.outside()
        && !rec::close_host_list(cb)
    {
        s.take_recording();
        s.broken = true;
    }
    if !s.broken && crate::counters::batch_stats() {
        s.batch.publish(&s.stats);
    }
    // (E_OUTOFMEMORY: the one reason a host list is refused.)
    if s.broken { object::E_OUTOFMEMORY } else { S_OK }
}

/// Reopens list `this` on `allocator` with the state of a new list.
fn reopen(this: This, allocator: usize) {
    let p = private(this);
    if p.open.load(Ordering::Acquire)
        && let Some(cb) = state(this).outside()
    {
        // Reset of an open list: its command buffer is ended and abandoned to its pool's next reset.
        rec::close_host_list(cb);
    }
    let s = state(this);
    s.reset();
    super::present::between::forget(this as usize);
    trees_of(this).clear();
    if is_ours(allocator as This, &ALLOCATOR_TABLE) {
        open_host(s, allocator_state(allocator));
    } else {
        once!(warn, "lgx: a list opened without one of our allocators; it records nothing on the host");
    }
    p.allocator.store(allocator, Ordering::Relaxed);
    p.open.store(true, Ordering::Release);
}

/// 0x50 `Reset(allocator, pipeline)`.
extern "system" fn reset(this: This, allocator: This, _pipeline: This) -> HRESULT {
    if !is_ours(allocator, &ALLOCATOR_TABLE) {
        return E_INVALIDARG;
    }
    check_head(this);
    reopen(this, allocator as usize);
    S_OK
}

/// 0x448 (0x458 newer) `ResetX(allocator, 0, 0)`: the title's command list ring 0x142474C50 → 0x142474CC0 passes the
/// allocator to record on, and traps on failure. One that is not ours keeps the list's own.
extern "system" fn reset_x(this: This, allocator: This, _a: usize, _b: usize) -> HRESULT {
    check_head(this);
    let allocator = if is_ours(allocator, &ALLOCATOR_TABLE) { allocator as usize } else { private(this).allocator.load(Ordering::Relaxed) };
    reopen(this, allocator);
    S_OK
}

/// 0x4a0 (newer lists) `(size, alignment) -> pointer`: memory of the list, the title's until the allocator is reset.
/// The builder writes through what it gets, mostly unchecked, so an error code must never be the answer.
extern "system" fn allocate_upload(this: This, size: u32, alignment: u32) -> *mut u8 {
    // SAFETY: the thread that records the list, one at a time on its allocator.
    let got = unsafe { allocator_of(this).uploads() }.alloc(u64::from(size.max(1)), u64::from(alignment.max(16)));
    if got.is_none() {
        once!(error, size, alignment, "lgx: a list's upload memory refused");
    }
    got.unwrap_or(0) as *mut u8
}

/// Written methods by older slot. Slots 26-58 are the title's (checked against the title's calls:
/// `ResourceBarrier` 0xd0, queries 0xe0-0xf0, root signatures 0x108/0x110, tables 0x118/0x120, constants 0x140,
/// root views 0x158-0x170, vertex buffers 0x180, render targets 0x190, clears 0x198/0x1a0); D3D12's own order puts
/// the queries after the clears, the console puts them after the barrier.
const METHODS: [(usize, *const ()); 65] = [
    (0, list_query as *const ()),
    (2, list_release as *const ()),
    (7, parent_device as *const ()),             // 0x38
    (8, list_type as *const ()),                 // 0x40
    (9, close as *const ()),                     // 0x48
    (10, reset as *const ()),                    // 0x50
    (12, draw::draw_instanced as *const ()),     // 0x60
    (13, draw::draw_indexed as *const ()),       // 0x68
    (14, dispatch::dispatch_direct as *const ()), // 0x70
    (15, copy::copy_buffer_region as *const ()), // 0x78 CopyBufferRegion: 0x1404F4210, 0x142490110
    (16, copy::copy_texture_region as *const ()), // 0x80 CopyTextureRegion (no title call site found)
    (17, copy::copy_resource as *const ()),      // 0x88 CopyResource (no title call site found)
    (20, calls::set_topology as *const ()),      // 0xa0
    (21, calls::set_viewports as *const ()),     // 0xa8
    (22, calls::set_scissors as *const ()),      // 0xb0
    (23, calls::set_blend_factor as *const ()),  // 0xb8
    (24, calls::set_stencil_ref as *const ()),   // 0xc0
    (25, calls::set_pipeline as *const ()),      // 0xc8
    (26, barrier::resource_barrier as *const ()), // 0xd0
    (28, query::begin as *const ()),             // 0xe0
    (29, query::end as *const ()),               // 0xe8
    (30, query::resolve as *const ()),           // 0xf0
    (31, query::set_predication as *const ()),   // 0xf8
    (32, calls::set_heaps as *const ()),         // 0x100
    (33, calls::set_compute_root as *const ()),  // 0x108
    (34, calls::set_graphics_root as *const ()), // 0x110
    (35, calls::compute_table as *const ()),     // 0x118
    (36, calls::graphics_table as *const ()),    // 0x120
    (37, calls::compute_constant as *const ()),  // 0x128
    (38, calls::graphics_constant as *const ()), // 0x130
    (39, calls::compute_constants as *const ()), // 0x138
    (40, calls::graphics_constants as *const ()), // 0x140
    (41, calls::compute_view as *const ()),      // 0x148 CBV
    (42, calls::graphics_view as *const ()),     // 0x150 CBV
    (43, calls::compute_view as *const ()),      // 0x158 SRV
    (44, calls::graphics_view as *const ()),     // 0x160 SRV
    (45, calls::compute_view as *const ()),      // 0x168 UAV
    (46, calls::graphics_view as *const ()),     // 0x170 UAV
    (47, calls::set_index_buffer as *const ()),  // 0x178
    (48, calls::set_vertex_buffers as *const ()), // 0x180
    (50, calls::set_targets as *const ()),       // 0x190
    (51, clear::clear_dsv as *const ()),         // 0x198
    (52, clear::clear_rtv as *const ()),         // 0x1a0
    (55, object::ignore as *const ()),           // 0x1b8 DiscardResource
    (56, object::ignore as *const ()),           // 0x1c0 SetMarker
    (57, object::ignore as *const ()),           // 0x1c8 BeginEvent
    (58, object::ignore as *const ()),           // 0x1d0 EndEvent
    (59, indirect::execute_indirect as *const ()), // 0x1d8 (0x1e8 newer) ExecuteIndirect
    (60, copy::copy_memory as *const ()),        // 0x1e0 (0x1f0 newer) CopyMemory: 0x140979650
    (68, calls::set_depth_bounds as *const ()),  // 0x220 (0x230 newer) OMSetDepthBounds
    (69, gate::write32 as *const ()),            // 0x228 (0x238 newer) bottom-of-pipe write32
    (70, query::write64 as *const ()),           // 0x230 (0x240 newer) timestamp or bottom-of-pipe write64
    (71, gate::wait32 as *const ()),             // 0x238 (0x248 newer) wait on a 32-bit word
    (72, gate::wait64 as *const ()),             // 0x240 (0x250 newer) wait on a 64-bit word
    (73, object::ignore as *const ()),           // 0x248 (0x258 newer) PS depth order: the flush 0x140032520
    (78, dispatch::dispatch_x as *const ()),     // 0x270 DispatchX (0x280 newer)
    (83, copy::copy_texture_region_x as *const ()), // 0x298 (0x2a8 newer) CopyTextureRegionX: 0x1404F4210
    (84, copy::copy_resource_x as *const ()),    // 0x2a0 (0x2b0 newer) CopyResourceX: 0x1404F4210, 0x14248C230
    (99, object::ignore as *const ()),           // 0x318 (0x328 newer) driver hint (2, 1): 0x1450A5EB0
    (124, object::ignore as *const ()),          // 0x3e0 (0x3f0 newer) shading rate: the flush 0x140032520
    (125, object::ignore as *const ()),          // 0x3e8 (0x3f8 newer) shading rate image: 0x14248C140, 0x1400575F0
    (127, draw::dispatch_mesh as *const ()),     // 0x3f8 (0x408 newer) DispatchMesh
    (129, object::ignore as *const ()),          // 0x408 (0x418 newer) cache action
    (130, barrier::sync_full as *const ()),      // 0x410 (0x420 newer) wait for earlier work
    (137, reset_x as *const ()),                 // 0x448
];

const fn list_table(newer: bool) -> Table<SLOTS> {
    let mut f = d3d12_object(missing_table::<KIND, SLOTS>());
    let mut i = 0;
    while i < METHODS.len() {
        let (slot, method) = METHODS[i];
        f[if newer { newer_slot(slot) } else { slot }] = method;
        i += 1;
    }
    if newer {
        // 0x490 `Barrier(count, groups)`: the newer table only.
        f[146] = barrier::barrier_groups as *const ();
        // 0x470 the quad sample mask: the newer table only (the title's flush, 0x140032520).
        f[142] = calls::set_quad_mask as *const ();
        // 0x4a0 `(size, alignment) -> pointer`: the newer table only (the ray-tracing builder's calls).
        f[148] = allocate_upload as *const ();
    }
    Table(f)
}

static OLD_TABLE: Table<SLOTS> = list_table(false);
static NEWER_TABLE: Table<SLOTS> = list_table(true);

static ALLOCATOR_TABLE: Table<ALLOCATOR_SLOTS> = {
    let mut f = d3d12_object(missing_table::<ALLOCATOR, ALLOCATOR_SLOTS>());
    f[0] = allocator_query as *const ();
    f[2] = allocator_release as *const ();
    f[7] = parent_device as *const (); // 0x38
    f[8] = allocator_reset as *const (); // 0x40
    f[9] = object::ignore as *const (); // 0x48 allocation callback
    Table(f)
};

/// The two list tables and the allocator table, for the own-object test.
pub fn tables() -> (&'static Table<SLOTS>, &'static Table<SLOTS>, &'static Table<ALLOCATOR_SLOTS>) {
    (&OLD_TABLE, &NEWER_TABLE, &ALLOCATOR_TABLE)
}

/// Whether `p` is one of our lists.
pub fn is_list(p: This) -> bool {
    is_ours(p, &OLD_TABLE) || is_ours(p, &NEWER_TABLE)
}

/// Whether list `p` (ours) is closed, ready to submit; checks its head.
pub(crate) fn submittable(p: This) -> bool {
    check_head(p);
    !private(p).open.load(Ordering::Acquire)
}

/// Whether list `p` (ours) has the newer table.
pub fn is_newer(p: This) -> bool {
    private(p).newer
}
