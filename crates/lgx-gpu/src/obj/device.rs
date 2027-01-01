//! The device: one static object at the console
//! layout, created by `D3D12XboxCreateDevice`.

use std::ffi::c_void;
use std::mem::offset_of;
use std::sync::atomic::{AtomicBool, Ordering};

use lgx_gpu_common::object::{self, DEVICE as KIND, answer, guid, missing_table};

use super::{
    E_FAIL, HRESULT, IID_UNKNOWN, Iid, Object, S_FALSE, S_OK, Table, This, d3d12_object, descriptor_heap, fence,
    hidden_return, list, once, pso, put, queue, resource, root,
};

/// `ID3D12Device`; the title also imports it as data.
pub const IID: Iid = guid(0x189819f1, 0x1db6, 0x4b57, [0xbe, 0x54, 0x18, 0x21, 0x33, 0x9b, 0x85, 0xf7]);

/// `ID3D12Device1` to `ID3D12Device8`, then `ID3D12Device11`, which the
/// title creates its device as.
pub const LEVEL_IIDS: [Iid; 9] = [
    guid(0x77acce80, 0x638e, 0x4e65, [0x88, 0x95, 0xc1, 0xf2, 0x33, 0x86, 0x86, 0x3e]),
    guid(0x30baa41e, 0xb15b, 0x475c, [0xa0, 0xbb, 0x1a, 0xf5, 0xc5, 0xb6, 0x43, 0x28]),
    guid(0x81dadc15, 0x2bad, 0x4392, [0x93, 0xc5, 0x10, 0x13, 0x45, 0xc4, 0xaa, 0x98]),
    guid(0xe865df17, 0xa9ee, 0x46f9, [0xa4, 0x63, 0x30, 0x98, 0x31, 0x5a, 0xa2, 0xe5]),
    guid(0x8b4f173b, 0x2fea, 0x4b80, [0x8f, 0x58, 0x43, 0x07, 0x19, 0x1a, 0xb9, 0x5d]),
    guid(0xc70b221b, 0x40e4, 0x4a17, [0x89, 0xaf, 0x02, 0x5a, 0x07, 0x27, 0xa6, 0xdc]),
    guid(0x5c014b53, 0x68a1, 0x4b9b, [0x8b, 0xd1, 0xdd, 0x60, 0x46, 0xb9, 0x35, 0x8b]),
    guid(0x728f1fa2, 0xea11, 0x4a9f, [0x9b, 0x52, 0x9b, 0x42, 0xa4, 0x84, 0xd5, 0xc9]),
    IID_DEVICE11,
];
/// `ID3D12Device11`: creating the device as it selects the newer list and
/// queue layouts.
pub const IID_DEVICE11: Iid = guid(0x5405c344, 0xd457, 0x444e, [0xb4, 0xdd, 0x23, 0x66, 0xe4, 0x5a, 0xee, 0x39]);

/// The interface version the layouts were checked against (2.4).
pub const INTERFACE_VERSION: u32 = 0x0002_0004;

/// Slot count: IUnknown 3, object 4, device 76 to 0x290, the levels 1-8 to
/// 0x3a0, then levels 9-11, whose console layout is U.
pub const SLOTS: usize = 160;

/// Console descriptor strides: views, samplers, RTV, DSV.
pub const STRIDES: [u32; 4] = [32, 16, 128, 128];

#[repr(C)]
pub struct Device {
    obj: Object,
    /// GPU address of a null constant buffer; none.
    null_cb: u64,
    /// Byte 0 non-zero: the title calls the table instead of inlining.
    out_of_line: [u32; 16],
    p: DevicePriv,
}

/// Ours, past the console layout.
struct DevicePriv {
    /// Created as `ID3D12Device11`: lists and queues take the newer tables.
    newer: AtomicBool,
}

/// End of the console layout.
pub const CONSOLE_SIZE: usize = 0x58;
const _: () = {
    assert!(offset_of!(Device, obj) == 0);
    assert!(offset_of!(Device, null_cb) == 0x10);
    assert!(offset_of!(Device, out_of_line) == 0x18);
    assert!(offset_of!(Device, p) == CONSOLE_SIZE);
};

static DEVICE: Device = Device {
    obj: Object::new(&TABLE),
    null_cb: 0,
    out_of_line: [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    p: DevicePriv { newer: AtomicBool::new(false) },
};

/// The device, as the title holds it.
pub fn device() -> This {
    (&raw const DEVICE).cast()
}

/// Whether `p` is the device (for [`hidden_return`]).
fn is_ours(p: *const c_void) -> bool {
    p == device().cast()
}

/// Whether lists and queues take the newer tables.
pub(crate) fn newer() -> bool {
    DEVICE.p.newer.load(Ordering::Relaxed)
}

/// Whether `iid` names the device: `IUnknown`, its first interface or a
/// level.
pub(crate) fn is_device(iid: *const Iid) -> bool {
    object::is(iid, &[IID_UNKNOWN, IID]) || object::is(iid, &LEVEL_IIDS)
}

/// `D3D12XboxCreateDevice(adapter, parameters, iid, out)`: checks the
/// interface version, needs the host device, and hands out the device.
/// Refusals log why and leave null in `out`.
///
/// # Safety
/// `parameters` is null or points at the title's parameters; `iid` is
/// null or an interface id; `out` is null or a writable pointer slot.
pub unsafe extern "system" fn create_device(
    _adapter: *const c_void,
    parameters: *const u32,
    iid: *const c_void,
    out: *mut *mut c_void,
) -> HRESULT {
    let refuse = |why: &str| {
        tracing::error!("lgx: D3D12XboxCreateDevice refused: {why}");
        put(out, std::ptr::null_mut());
        E_FAIL
    };
    // SAFETY: the title passes its parameters, the version first.
    let Some(&version) = (unsafe { parameters.as_ref() }) else {
        return refuse("no parameters");
    };
    if version != INTERFACE_VERSION {
        return refuse(&format!("interface version {version:#x}, the layouts are {INTERFACE_VERSION:#x}'s"));
    }
    let iid = iid.cast::<Iid>();
    if !is_device(iid) {
        return refuse("not asked for a device interface");
    }
    if let Err(why) = super::host() {
        return refuse(why);
    }
    if super::allocator().is_none() {
        once!(warn, "lgx: no title allocator given; committed resources have none");
    }
    // Heaps, title memory and the pipeline resolver, before the title makes any list.
    if crate::setup::install().is_none() {
        once!(warn, "lgx: no layer installed (no host device); draws are skipped");
    }
    let newer = object::is(iid, &[IID_DEVICE11]);
    DEVICE.p.newer.store(newer, Ordering::Relaxed);
    tracing::info!(newer, "lgx: device made");
    if out.is_null() {
        return S_FALSE;
    }
    answer(KIND, iid, Some(device()), out.cast())
}

extern "system" fn query_interface(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    answer(KIND, iid, is_device(iid).then_some(this), out)
}

extern "system" fn node_count(_: This) -> u32 {
    1
}

extern "system" fn increment_size(_: This, kind: u32) -> u32 {
    STRIDES.get(kind as usize).copied().unwrap_or(0)
}

/// `GetDeviceRemovedReason`: the host's failures end the run instead.
extern "system" fn removed_reason(_: This) -> HRESULT {
    S_OK
}

pub use crate::tex::size::AllocationInfo;
use crate::tex::size::{self as sizes, AllocationInfo1};
use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DESC;

/// `D3D12_RESOURCE_DESC1`: the description, then a sampler feedback mip region.
#[repr(C)]
struct ResourceDesc1 {
    desc: D3D12_RESOURCE_DESC,
    _mip_region: [u32; 3],
}
const _: () = assert!(size_of::<ResourceDesc1>() == 72);

/// The title's `count` descriptions at `p` (none for null).
///
/// # Safety
/// `p` is null or points at `count` of them.
unsafe fn descs<'a, T>(p: *const T, count: u32) -> &'a [T] {
    if p.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(p, count as usize) } }
}

/// `GetResourceAllocationInfo(nodes, count, descs)` (0xc8), returned through the hidden first argument: the console's
/// sizes, placed one after another (`tex::size`).
extern "system" fn allocation_info(
    a: *mut c_void,
    b: *mut c_void,
    _nodes: u32,
    count: u32,
    descs_at: *const D3D12_RESOURCE_DESC,
) -> *mut AllocationInfo {
    let (_, ret) = hidden_return::<AllocationInfo>(a, b, is_ours);
    // SAFETY: the title passes `count` descriptions.
    put(ret, sizes::run(unsafe { descs(descs_at, count) }, |_, _| ()));
    ret
}

/// `GetResourceAllocationInfo2(nodes, count, descs1, infos)` (0x360): as 0xc8, also telling where each resource goes.
extern "system" fn allocation_info2(
    a: *mut c_void,
    b: *mut c_void,
    _nodes: u32,
    count: u32,
    descs_at: *const ResourceDesc1,
    infos: *mut AllocationInfo1,
) -> *mut AllocationInfo {
    let (_, ret) = hidden_return::<AllocationInfo>(a, b, is_ours);
    // SAFETY: the title passes `count` descriptions.
    let all = unsafe { descs(descs_at, count) };
    let total = sizes::run(all.iter().map(|d| &d.desc), |i, info| {
        if !infos.is_null() {
            // SAFETY: the title passes room for `count` entries.
            unsafe { infos.add(i).write(info) };
        }
    });
    put(ret, total);
    ret
}

/// `D3D12_HEAP_PROPERTIES`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeapProperties {
    pub kind: u32,
    pub page: u32,
    pub pool: u32,
    pub creation_nodes: u32,
    pub visible_nodes: u32,
}
const _: () = assert!(size_of::<HeapProperties>() == 20);

/// `GetCustomHeapProperties` (0xd0), returned through the hidden first
/// argument: one memory pool, CPU pages by heap type.
extern "system" fn custom_heap_properties(
    a: *mut c_void,
    b: *mut c_void,
    _nodes: u32,
    heap_type: u32,
) -> *mut HeapProperties {
    let (_, ret) = hidden_return::<HeapProperties>(a, b, is_ours);
    const CUSTOM: u32 = 4;
    const POOL_L0: u32 = 1;
    // DEFAULT: no CPU access; UPLOAD: write-combined; READBACK: write-back.
    let page = match heap_type {
        1 => 1,
        2 => 2,
        3 => 3,
        _ => 0,
    };
    let props = if page == 0 {
        HeapProperties::default()
    } else {
        HeapProperties { kind: CUSTOM, page, pool: POOL_L0, creation_nodes: 1, visible_nodes: 1 }
    };
    put(ret, props);
    ret
}

static TABLE: Table<SLOTS> = {
    let mut f = d3d12_object(missing_table::<KIND, SLOTS>());
    f[0] = query_interface as *const ();
    f[7] = node_count as *const (); // 0x38
    f[8] = queue::create as *const (); // 0x40
    f[9] = list::create_allocator as *const (); // 0x48
    f[10] = pso::create_graphics as *const (); // 0x50
    f[11] = pso::create_compute as *const (); // 0x58
    f[12] = list::create_list as *const (); // 0x60
    f[14] = descriptor_heap::create as *const (); // 0x70
    f[15] = increment_size as *const (); // 0x78
    f[16] = root::create as *const (); // 0x80
    f[17] = crate::desc::create::create_cbv as *const (); // 0x88
    f[18] = crate::desc::create::create_srv as *const (); // 0x90
    f[19] = crate::desc::create::create_uav as *const (); // 0x98
    f[20] = crate::desc::views::create_rtv as *const (); // 0xa0
    f[21] = crate::desc::views::create_dsv as *const (); // 0xa8
    f[22] = crate::desc::samplers::create_sampler as *const (); // 0xb0
    f[23] = crate::desc::create::copy as *const (); // 0xb8
    f[24] = crate::desc::create::copy_simple as *const (); // 0xc0
    f[25] = allocation_info as *const (); // 0xc8, hidden return
    f[26] = custom_heap_properties as *const (); // 0xd0, hidden return
    f[27] = resource::create_committed as *const (); // 0xd8
    f[36] = fence::create as *const (); // 0x120
    f[37] = removed_reason as *const (); // 0x128
    f[39] = super::query::create as *const (); // 0x138
    f[41] = super::list_signature::create as *const (); // 0x148
    f[48] = queue::create_x as *const (); // 0x180
    f[69] = object::ignore as *const (); // 0x228 debug filter
    f[70] = super::placed_view::create_srv as *const (); // 0x230 placed SRV (desc, view desc + address, handle)
    f[71] = super::placed_view::create_uav as *const (); // 0x238 placed UAV
    f[49] = object::ignore as *const (); // 0x188 (id, value) device setting at creation (0x142478440: 287, 1)
    f[73] = list::create_list_x as *const (); // 0x248
    f[78] = super::present::set_frame_interval as *const (); // 0x270
    f[79] = super::present::schedule_frame_event as *const (); // 0x278
    f[80] = super::present::wait_frame_event as *const (); // 0x280
    f[81] = super::present::frame_statistics as *const (); // 0x288
    f[55] = pso::cache_graphics as *const (); // 0x1b8 cache, fails
    f[61] = crate::desc::samplers::create_sampler_x as *const (); // 0x1e8
    f[62] = pso::create_compute_x as *const (); // 0x1f0
    f[67] = pso::cache_compute as *const (); // 0x218 cache, fails
    f[86] = pso::create_stream as *const (); // 0x2b0 stream
    f[108] = allocation_info2 as *const (); // 0x360, hidden return
    f[127] = resource::create_committed_layout as *const (); // 0x3f8 committed with an initial layout
    f[133] = resource::create_at_address as *const (); // 0x428 CreatePlacedResourceX (at a title address)
    Table(f)
};

/// The device table, for the own-object test.
pub fn table() -> &'static Table<SLOTS> {
    &TABLE
}
