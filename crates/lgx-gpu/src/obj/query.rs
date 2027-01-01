//! Query heaps: device +0x138 `CreateQueryHeap(desc, iid, out)`, a host query heap of the same
//! type and count behind the title's object.
//!
//! The title makes its query pools in 0x142481AA0, by the pool's type byte at +58: type 1 (occlusion) is a heap
//! `{type 0, count, node mask 1}` used with query kind 0; type 4 (pipeline statistics) a heap of type 2 used with
//! kind 3; type 2 (timestamps) has no heap at all (its timestamps are 64-bit writes, [`crate::rec::query`]). The
//! console's heap and query types are D3D12's numbers (from these pairs).

use lgx_gpu_common::object::{self, QUERY_HEAP as KIND, answer, guid, hand_out, missing_table, release_boxed};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_QUERY_HEAP_DESC, D3D12_QUERY_HEAP_TYPE, D3D12_QUERY_HEAP_TYPE_COPY_QUEUE_TIMESTAMP,
    D3D12_QUERY_HEAP_TYPE_OCCLUSION, D3D12_QUERY_HEAP_TYPE_PIPELINE_STATISTICS, D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
};

use super::{
    E_INVALIDARG, HRESULT, IID_DEVICE_CHILD, IID_OBJECT, IID_PAGEABLE, IID_UNKNOWN, Iid, Object, Table, This,
    d3d12_object, is_ours, parent_device, put,
};

/// `ID3D12QueryHeap`.
pub const IID: Iid = guid(0x0d9658ae, 0xed45, 0x469e, [0xa6, 0x1d, 0x97, 0x0e, 0xc5, 0x83, 0xca, 0xb4]);
const IIDS: [Iid; 5] = [IID, IID_PAGEABLE, IID_DEVICE_CHILD, IID_OBJECT, IID_UNKNOWN];

/// IUnknown 3, object 4, device child 1, room.
pub const SLOTS: usize = 16;

#[repr(C)]
pub struct QueryHeap {
    obj: Object,
    /// `D3D12_QUERY_HEAP_TYPE`.
    pub ty: i32,
    pub count: u32,
    /// What the card counted for its queries.
    pub(crate) answers: crate::rec::occlusion::Answers,
}

/// The query heap behind `this`, if it is one of ours.
pub fn heap(this: This) -> Option<&'static QueryHeap> {
    // SAFETY: ours by its table; the title holds the object while a list uses it.
    is_ours(this, &TABLE).then(|| unsafe { &*this.cast::<QueryHeap>() })
}

/// Bytes one query of a heap of `ty` resolves to (D3D12's layouts; the console's pipeline statistics layout is U).
pub fn result_size(ty: D3D12_QUERY_HEAP_TYPE) -> u64 {
    match ty {
        D3D12_QUERY_HEAP_TYPE_PIPELINE_STATISTICS => {
            size_of::<windows::Win32::Graphics::Direct3D12::D3D12_QUERY_DATA_PIPELINE_STATISTICS>() as u64
        }
        _ => 8,
    }
}

/// Device +0x138 `CreateQueryHeap(desc, iid, out)`.
pub(crate) extern "system" fn create(_: This, desc: *const D3D12_QUERY_HEAP_DESC, iid: *const Iid, out: *mut This) -> HRESULT {
    put(out, std::ptr::null());
    // SAFETY: the title's description, valid for this call.
    let Some(&desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    let known = [
        D3D12_QUERY_HEAP_TYPE_OCCLUSION,
        D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
        D3D12_QUERY_HEAP_TYPE_PIPELINE_STATISTICS,
        D3D12_QUERY_HEAP_TYPE_COPY_QUEUE_TIMESTAMP,
    ];
    if desc.Count == 0 || !known.contains(&desc.Type) {
        tracing::warn!(ty = desc.Type.0, count = desc.Count, "lgx: a query heap of a type the layer does not take");
        return E_INVALIDARG;
    }
    let h = Box::new(QueryHeap { obj: Object::new(&TABLE), ty: desc.Type.0, count: desc.Count, answers: std::sync::Mutex::new(vec![None; desc.Count as usize]) });
    hand_out(KIND, h, iid, &IIDS, out)
}

extern "system" fn query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    answer(KIND, iid, object::is(iid, &IIDS).then_some(this), out)
}

extern "system" fn release(this: This) -> u32 {
    release_boxed::<QueryHeap>(this)
}

static TABLE: Table<SLOTS> = {
    let mut f = d3d12_object(missing_table::<KIND, SLOTS>());
    f[0] = query as *const ();
    f[2] = release as *const ();
    f[7] = parent_device as *const (); // 0x38
    Table(f)
};
pub(crate) fn table() -> &'static Table<SLOTS> { &TABLE } // the slot coverage
