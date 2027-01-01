//! Command queues: the title reads the list type at
//! +0x10. Submission, signals and waits go to the host ([`super::Host`]).

use std::mem::offset_of;

use lgx_gpu_common::object::{self, QUEUE as KIND, answer, guid, hand_out, missing_table, release_boxed};

use super::{
    E_FAIL, E_INVALIDARG, E_POINTER, HRESULT, IID_DEVICE_CHILD, IID_OBJECT, IID_PAGEABLE, IID_UNKNOWN, Iid,
    Object, S_OK, Table, This, d3d12_object, device, fence, list, once, parent_device, put,
};

pub const IID: Iid = guid(0x0ec870a6, 0x5d7e, 0x4c22, [0x8c, 0xfc, 0x5b, 0xaa, 0xe0, 0x76, 0x16, 0xed]);
const IIDS: [Iid; 5] = [IID, IID_PAGEABLE, IID_DEVICE_CHILD, IID_OBJECT, IID_UNKNOWN];

/// The newer queues' length (to 0x128), so an unknown method logs.
pub const SLOTS: usize = 38;

/// The newer layout's slot for an older one: two methods were added
/// before Signal (0x70 → 0x80).
pub const fn newer_slot(slot: usize) -> usize {
    if slot >= 14 { slot + 2 } else { slot }
}

/// `CreateCommandQueue`'s description; `GetDesc` returns it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QueueDesc {
    pub kind: u32,
    pub priority: i32,
    pub flags: u32,
    pub nodes: u32,
}

/// `CreateCommandQueueX`'s description.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct QueueDescX {
    pub kind: u32,
    pub flags: u32,
    pub engine_or_pipe: u32,
    pub queue: u32,
}

#[repr(C)]
struct Queue {
    obj: Object,
    kind: u32,
    desc: QueueDesc,
    /// The host queue that runs it.
    host: u32,
}
pub const KIND_OFFSET: usize = 0x10;
const _: () = {
    assert!(offset_of!(Queue, kind) == KIND_OFFSET);
    assert!(offset_of!(Queue, desc) == 0x14);
    assert!(size_of::<QueueDesc>() == 16 && size_of::<QueueDescX>() == 16);
};

/// The host queue that runs title queue `this` (ours).
pub(crate) fn host_index(this: This) -> u32 {
    queue(this).host
}

fn queue<'a>(this: This) -> &'a Queue {
    // SAFETY: called through our table, so `this` is one of our queues.
    unsafe { &*this.cast::<Queue>() }
}

fn make(desc: QueueDesc, iid: *const Iid, out: *mut This) -> HRESULT {
    let host = match super::host().map_err(str::to_owned).and_then(|h| h.open_queue(desc.kind)) {
        Ok(host) => host,
        Err(why) => {
            tracing::error!(kind = desc.kind, "lgx: queue refused: {why}");
            put(out, std::ptr::null());
            return E_FAIL;
        }
    };
    let newer = device::newer();
    let queue = Box::new(Queue {
        obj: Object::new(if newer { &NEWER_TABLE } else { &OLD_TABLE }),
        kind: desc.kind,
        desc,
        host,
    });
    hand_out(KIND, queue, iid, &IIDS, out)
}

/// Device `CreateCommandQueue(desc, iid, out)` (0x40).
pub(crate) extern "system" fn create(_: This, desc: *const QueueDesc, iid: *const Iid, out: *mut This) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    match unsafe { desc.as_ref() } {
        Some(&desc) => make(desc, iid, out),
        None => {
            put(out, std::ptr::null());
            E_INVALIDARG
        }
    }
}

/// Device `CreateCommandQueueX(desc, iid, out)` (0x180): the host picks
/// engines, so it is made as on PC.
pub(crate) extern "system" fn create_x(_: This, desc: *const QueueDescX, iid: *const Iid, out: *mut This) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    match unsafe { desc.as_ref() } {
        Some(x) => make(QueueDesc { kind: x.kind, ..QueueDesc::default() }, iid, out),
        None => {
            put(out, std::ptr::null());
            E_INVALIDARG
        }
    }
}

extern "system" fn query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    answer(KIND, iid, object::is(iid, &IIDS).then_some(this), out)
}

extern "system" fn release(this: This) -> u32 {
    release_boxed::<Queue>(this)
}

/// Hands closed lists of ours to the host; others are logged and left out.
fn submit(this: This, count: u32, lists: *const This) {
    if count == 0 || lists.is_null() {
        return;
    }
    // SAFETY: the title passes `count` list pointers.
    let lists = unsafe { std::slice::from_raw_parts(lists, count as usize) };
    let good: Vec<This> = lists.iter().copied().filter(|&l| list::is_list(l) && list::submittable(l)).collect();
    if good.len() != lists.len() {
        once!(error, "lgx: a submission held lists that are not ours or not closed; left out");
    }
    crate::counters::bump(crate::counters::Counter::Submissions);
    if let Ok(host) = super::host() {
        super::present::between::submitted(&good);
        host.execute(queue(this).host, &good);
    }
}

/// 0x50 `ExecuteCommandLists(count, lists)`.
extern "system" fn execute(this: This, count: u32, lists: *const This) {
    submit(this, count, lists);
}

/// 0x108 (0x118 newer) `ExecuteCommandListsX(count, lists, token, flags)`.
extern "system" fn execute_x(this: This, count: u32, lists: *const This, _token: u64, _flags: u32) -> HRESULT {
    submit(this, count, lists);
    S_OK
}

/// 0x70 (0x80 newer) `Signal(fence, value)`.
extern "system" fn signal(this: This, fence: This, value: u64) -> HRESULT {
    let fence = match fence::checked(fence) {
        Ok(f) => f,
        Err(hr) => return hr,
    };
    match super::host() {
        Ok(host) => host.signal(queue(this).host, fence, value),
        Err(_) => fence.reach(value),
    }
    S_OK
}

/// 0x78 (0x88 newer) `Wait(fence, value)`.
extern "system" fn wait(this: This, fence: This, value: u64) -> HRESULT {
    let fence = match fence::checked(fence) {
        Ok(f) => f,
        Err(hr) => return hr,
    };
    if let Ok(host) = super::host() {
        host.wait(queue(this).host, fence, value);
    }
    S_OK
}

/// 0x80 (0x90 newer) `GetTimestampFrequency(out)`.
extern "system" fn timestamp_frequency(this: This, out: *mut u64) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    match super::host().ok().and_then(|h| h.timestamp_frequency(queue(this).host)) {
        Some(hz) => {
            put(out, hz);
            S_OK
        }
        None => E_FAIL,
    }
}

/// 0xd0 (0xe0 newer) `GetDesc`, returned through the hidden first argument.
extern "system" fn desc(a: *mut std::ffi::c_void, b: *mut std::ffi::c_void) -> *mut QueueDesc {
    let (this, ret) = super::hidden_return::<QueueDesc>(a, b, |p| super::has_table(p, &[OLD_TABLE.0.as_ptr(), NEWER_TABLE.0.as_ptr()]));
    put(ret, queue(this).desc);
    ret
}

/// Written methods by older slot.
const METHODS: [(usize, *const ()); 13] = [
    (0, query as *const ()),
    (2, release as *const ()),
    (7, parent_device as *const ()),        // 0x38
    (10, execute as *const ()),             // 0x50
    (11, object::ignore as *const ()),      // 0x58 set marker
    (12, object::ignore as *const ()),      // 0x60 begin event
    (13, object::ignore as *const ()),      // 0x68 end event
    (14, signal as *const ()),              // 0x70
    (15, wait as *const ()),                // 0x78
    (16, timestamp_frequency as *const ()), // 0x80
    (26, desc as *const ()),                // 0xd0
    (30, super::present::present_x as *const ()), // 0xf0 PresentX
    (33, execute_x as *const ()),           // 0x108
    // Signal2X 0x100 comes with R12,
    // CopyPageMappingsBatchX 0xe8 is not served (the pager is replaced).
];

const fn queue_table(newer: bool) -> Table<SLOTS> {
    let mut f = d3d12_object(missing_table::<KIND, SLOTS>());
    let mut i = 0;
    while i < METHODS.len() {
        let (slot, method) = METHODS[i];
        f[if newer { newer_slot(slot) } else { slot }] = method;
        i += 1;
    }
    Table(f)
}

static OLD_TABLE: Table<SLOTS> = queue_table(false);
static NEWER_TABLE: Table<SLOTS> = queue_table(true);

/// The two queue tables, for the own-object test.
pub fn tables() -> (&'static Table<SLOTS>, &'static Table<SLOTS>) {
    (&OLD_TABLE, &NEWER_TABLE)
}
