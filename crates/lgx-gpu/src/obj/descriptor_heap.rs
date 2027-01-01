//! Title descriptor heaps: `HeapDesc{kind, count, flags, nodes}`, optionally followed by the newer title's
//! placement `{address, size}` (its own memory, taken when `size == count × stride`). Handles are plain addresses,
//! CPU == GPU: both start getters return the heap's start (slots 0x48, 0x50); slot sizes are the console's
//! ([`super::device::STRIDES`]). The heap memory is zeroed; what a slot holds is what the view calls write.
//!
//! Shader-visible view and sampler heaps live in 32-bit title memory, class G: the title keeps their handles as
//! 32-bit values and the translator resolves a 32-bit table base to the G window (`byte = lo − G_BASE`). The title's
//! own view heap (1,245,184 slots) is placed at the first piece of its 32-bit ring (0x141E86440), which title memory
//! puts in the G slot; an unplaced shader-visible heap takes G memory served for it
//! ([`crate::mem::TitleMemory::reserve_served`]), and process memory only where the G slot is not held (logged).
//! Other heaps (RTV, DSV records) stay in process memory.

use lgx_gpu_common::object::{self, DESCRIPTOR_HEAP as KIND, answer, guid, hand_out, missing_table, release_boxed};

use std::sync::atomic::{AtomicU64, Ordering};

use super::device::STRIDES;
use crate::mem::title;
use super::{
    E_INVALIDARG, HRESULT, IID_DEVICE_CHILD, IID_OBJECT, IID_PAGEABLE, IID_UNKNOWN, Iid, Object, Table, This, d3d12_object,
    is_ours, once, parent_device, put,
};

/// `ID3D12DescriptorHeap`.
pub const IID: Iid = guid(0x8efb471d, 0x616c, 0x4f49, [0x90, 0xf7, 0x12, 0x7b, 0xb7, 0x63, 0xfa, 0x51]);
const IIDS: [Iid; 5] = [IID, IID_PAGEABLE, IID_DEVICE_CHILD, IID_OBJECT, IID_UNKNOWN];

/// IUnknown 3, object 4, device child 1, heap 3, room.
pub const SLOTS: usize = 16;

/// `D3D12_DESCRIPTOR_HEAP_DESC` as the title passes it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeapDesc {
    pub kind: u32,
    pub count: u32,
    pub flags: u32,
    pub nodes: u32,
}

/// The newer title's placement after the description.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Placement {
    pub address: u64,
    pub size: u64,
}

#[repr(C)]
struct DescriptorHeap {
    obj: Object,
    desc: HeapDesc,
    start: u64,
    memory: Memory,
    /// Its bytes in the card's view of the heaps ([`show`]), 0 for none.
    shown: u64,
}

/// Whose memory a heap is.
enum Memory {
    /// The title's (its placement).
    Title,
    /// G memory served for it.
    G,
    /// Process memory.
    Process(#[allow(dead_code)] Box<[u64]>),
}

impl Drop for DescriptorHeap {
    fn drop(&mut self) {
        VIEW_HEAPS.lock().unwrap_or_else(|e| e.into_inner()).retain(|&(s, _)| s != self.start);
        if self.shown != 0
            && let Some(host) = crate::host::vk_made()
            && let Err(e) = host.memory.hide(self.start, self.shown)
        {
            tracing::warn!(start = format_args!("{:#x}", self.start), "lgx: a heap stays in the card's view: {e}");
        }
        if let Memory::G = self.memory
            && let Err(e) = title().release_served(self.start)
        {
            tracing::warn!(start = format_args!("{:#x}", self.start), "lgx: heap memory not released: {e}");
        }
    }
}

/// The view heaps alive (start, bytes): the roots of the placed-view texture sweep (`resource::sweep`), which reads
/// them through a guarded copy (a heap may go while it reads).
static VIEW_HEAPS: std::sync::Mutex<Vec<(u64, u64)>> = std::sync::Mutex::new(Vec::new());

/// The view heaps alive now.
pub(crate) fn view_heaps() -> Vec<(u64, u64)> {
    VIEW_HEAPS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Whether `at` is a slot of a live view heap.
pub(crate) fn in_view_heap(at: u64) -> bool {
    VIEW_HEAPS.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|&(s, n)| (s..s + n).contains(&at))
}

/// Shader-visible heaps outside the G slot (the title's placement elsewhere, or no G slot held).
pub static OUTSIDE_G: AtomicU64 = AtomicU64::new(0);

/// Whether a heap of this description is shader visible (views or samplers).
fn shader_visible(d: &HeapDesc) -> bool {
    d.kind <= 1 && d.flags & 1 != 0
}

/// Shows a shader-visible heap to the programs that take descriptors by slot; the bytes shown (0: none).
fn show(start: u64, size: u64) -> u64 {
    let Some(host) = crate::pso::spirv::on().then(crate::host::vk).flatten() else { return 0 };
    match host.memory.show(start, size) {
        Ok(()) => size,
        Err(e) => {
            tracing::error!(start = format_args!("{start:#x}"), size, "lgx: a title heap the card's programs cannot read: {e}");
            0
        }
    }
}

/// Device `CreateDescriptorHeap(desc, iid, out)` (0x70).
pub(crate) extern "system" fn create(_: This, desc: *const HeapDesc, iid: *const Iid, out: *mut This) -> HRESULT {
    put(out, std::ptr::null());
    // SAFETY: the title's description, read during the call.
    let Some(&d) = (unsafe { desc.as_ref() }) else { return E_INVALIDARG };
    let Some(&stride) = STRIDES.get(d.kind as usize) else { return E_INVALIDARG };
    let size = u64::from(stride) * u64::from(d.count.max(1));
    // SAFETY: the newer title passes the placement after the description.
    let placement = unsafe { desc.add(1).cast::<Placement>().read_unaligned() };
    let visible = shader_visible(&d);
    let (start, memory) = if placement.address >= 0x1_0000 && placement.size == size {
        (placement.address, Memory::Title)
    } else if let Some(at) = visible.then(|| g_memory(size)).flatten() {
        (at, Memory::G)
    } else {
        let mut mem = vec![0u64; size.div_ceil(8) as usize].into_boxed_slice();
        (mem.as_mut_ptr() as u64, Memory::Process(mem))
    };
    if visible && !title().g_range().contains(&start) {
        let n = OUTSIDE_G.fetch_add(1, Ordering::Relaxed) + 1;
        if n.is_power_of_two() {
            tracing::warn!(start = format_args!("{start:#x}"), size, n, "lgx: a shader-visible title heap outside the G slot (its 32-bit handles do not resolve)");
        }
    }
    tracing::debug!(kind = d.kind, count = d.count, visible, start = format_args!("{start:#x}"), "lgx: descriptor heap");
    if d.kind == 0 {
        VIEW_HEAPS.lock().unwrap_or_else(|e| e.into_inner()).push((start, size));
        if visible && matches!(memory, Memory::Title) {
            crate::stream::views::title_heap(start, d.count);
        }
    }
    let shown = if visible { show(start, size) } else { 0 };
    hand_out(KIND, Box::new(DescriptorHeap { obj: Object::new(&TABLE), desc: d, start, memory, shown }), iid, &IIDS, out)
}

/// `size` bytes of G memory, zeroed, if the G slot is held and has room.
fn g_memory(size: u64) -> Option<u64> {
    match title().reserve_hot(size) {
        Ok(at) => {
            // SAFETY: served read-write, `size` rounded up to 64 KiB; bytes an earlier heap left are cleared.
            unsafe { std::ptr::write_bytes(at as *mut u8, 0, size as usize) };
            Some(at)
        }
        Err(e) => {
            once!(warn, "lgx: a shader-visible title heap in process memory: {e}");
            None
        }
    }
}

extern "system" fn query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    answer(KIND, iid, object::is(iid, &IIDS).then_some(this), out)
}

extern "system" fn release(this: This) -> u32 {
    release_boxed::<DescriptorHeap>(this)
}

/// `GetDesc` (0x40), returned through the hidden first argument.
extern "system" fn get_desc(a: *mut std::ffi::c_void, b: *mut std::ffi::c_void) -> *mut HeapDesc {
    let (this, ret) = super::hidden_return::<HeapDesc>(a, b, |p| super::has_table(p, &[TABLE.0.as_ptr()]));
    // SAFETY: ours (called through our table).
    put(ret, unsafe { (*this.cast::<DescriptorHeap>()).desc });
    ret
}

/// `GetCPUDescriptorHandleForHeapStart` / `GetGPUDescriptorHandleForHeapStart` (0x48, 0x50).
extern "system" fn start(this: This) -> u64 {
    // SAFETY: as above.
    let h = unsafe { &*this.cast::<DescriptorHeap>() };
    debug_assert!(match &h.memory {
        Memory::Process(m) => m.as_ptr() as u64 == h.start,
        _ => true,
    });
    h.start
}

static TABLE: Table<SLOTS> = {
    let mut f = d3d12_object(missing_table::<KIND, SLOTS>());
    f[0] = query as *const ();
    f[2] = release as *const ();
    f[7] = parent_device as *const (); // 0x38
    f[8] = get_desc as *const (); // 0x40
    f[9] = start as *const (); // 0x48
    f[10] = start as *const (); // 0x50
    Table(f)
};
pub(crate) fn table() -> &'static Table<SLOTS> { &TABLE } // the slot coverage

/// Heaps of a kept submission, by the handles a test gives them.
#[cfg(test)]
#[allow(clippy::type_complexity)]
pub(crate) static KEPT: std::sync::Mutex<Vec<(usize, (u32, u64, u32))>> = std::sync::Mutex::new(Vec::new());

/// The type, start address and slot count of title heap `p`, if it is one of ours.
pub fn span(p: This) -> Option<(u32, u64, u32)> {
    #[cfg(test)]
    if let Some(s) = KEPT.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|s| s.0 == p as usize) {
        return Some(s.1);
    }
    // SAFETY: ours by its table; the title holds it during the call.
    is_ours(p, &TABLE).then(|| unsafe { &*p.cast::<DescriptorHeap>() }).map(|h| (h.desc.kind, h.start, h.desc.count))
}
