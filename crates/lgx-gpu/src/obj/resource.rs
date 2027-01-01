//! Title resources: buffers are ranges of title memory, their GPU address their title address
//! (the card sees title memory at the same addresses); textures are card images ([`crate::tex::image`]), uploaded
//! from their console bytes at their title address when they have one.
//!
//! How the title makes textures: its texture creator 0x14193DE10 calls slot 0x428 at a title address and slot 0x3f8
//! (committed: CPU-access textures, render targets and depth with a clear value). How the title makes buffers: its
//! one buffer creator 0x14006DC20 takes memory from its arenas and calls device slot 0x428 (`CreatePlacedResourceX`)
//! at that address. Committed resources (slot 0xd8) take memory from the title's allocator (`XMemAlloc`) where title
//! memory serves it, else title memory directly.
//!
//! Slots: 0xd8 `CreateCommittedResource`, 0x3f8 the committed form with an initial layout, 0x428 at a title address;
//! 0x40 Map (title memory: its title address), 0x48 Unmap (a texture's bytes go up into its card image), 0x50
//! GetDesc (hidden return), 0x58 GetGPUVirtualAddress.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use lgx_gpu_common::object::{self, E_OUTOFMEMORY, RESOURCE as KIND, answer, guid, hand_out, missing_table, release_boxed};
use windows::Win32::Graphics::Direct3D12::*;

use crate::mem::{Class, title};
use crate::tex::image::{self, CardImage};

use super::{
    E_INVALIDARG, HRESULT, S_OK, IID_DEVICE_CHILD, IID_OBJECT, IID_PAGEABLE, IID_UNKNOWN, Iid, Object, Table, This,
    d3d12_object, is_ours, once, parent_device, put,
};

/// `ID3D12Resource`, `ID3D12Resource1`, `ID3D12Resource2`.
pub const IID: Iid = guid(0x696442be, 0xa72e, 0x4059, [0xbc, 0x79, 0x5b, 0x5c, 0x98, 0x04, 0x0f, 0xad]);
const IID1: Iid = guid(0x9d5be9ff, 0x0e09, 0x4a8b, [0x8f, 0x88, 0x3c, 0xb3, 0xb3, 0x10, 0x07, 0x77]);
const IID2: Iid = guid(0xbe36ec3b, 0xea85, 0x4aeb, [0xa4, 0x5a, 0xe9, 0xd7, 0x64, 0x04, 0xa4, 0x95]);
const IIDS: [Iid; 7] = [IID, IID1, IID2, IID_PAGEABLE, IID_DEVICE_CHILD, IID_OBJECT, IID_UNKNOWN];

/// IUnknown 3, object 4, device child 1, resource 7, room.
pub const SLOTS: usize = 24;

#[repr(C)]
pub struct Resource {
    obj: Object,
    desc: D3D12_RESOURCE_DESC,
    kind: Kind,
}

enum Kind {
    /// A card image; its title address and the memory there, if it has them.
    Texture { image: Option<Arc<CardImage>>, va: Option<u64>, memory: Option<Memory> },
    /// `desc.Width` bytes of title memory at `va`.
    Buffer { va: u64, memory: Memory },
}

/// Whose memory a resource is.
enum Memory {
    /// The title's (placed at its address).
    Title,
    /// The title's allocator's, freed with these attributes.
    Allocated(u64),
    /// Title memory served for this buffer, released with it.
    Served,
}

impl Drop for Resource {
    fn drop(&mut self) {
        match &self.kind {
            Kind::Buffer { va, memory } => give_back(*va, memory),
            Kind::Texture { va: Some(va), memory, image } => {
                TEXTURES_DROPPED.fetch_add(1, Ordering::Relaxed);
                if let Some(img) = image {
                    image::untrack(*va, img);
                    released(img.clone());
                }
                if let Some(memory) = memory {
                    give_back(*va, memory);
                }
            }
            Kind::Texture { image, .. } => {
                TEXTURES_DROPPED.fetch_add(1, Ordering::Relaxed);
                if let Some(img) = image {
                    released(img.clone());
                }
            }
        }
    }
}

fn give_back(va: u64, memory: &Memory) {
    match *memory {
        Memory::Title => {}
        Memory::Allocated(attributes) => {
            if let Some((_, free)) = super::allocator() {
                free(va as *mut _, attributes);
            }
        }
        Memory::Served => {
            if let Err(e) = title().release_served(va) {
                tracing::warn!(va = format_args!("{va:#x}"), "lgx: buffer memory not released: {e}");
            }
        }
    }
}

/// Title texture objects made and dropped (their last reference released).
pub static TEXTURES_MADE: AtomicU64 = AtomicU64::new(0);
pub static TEXTURES_DROPPED: AtomicU64 = AtomicU64::new(0);

/// Buffers made whose memory the card has no view of: the card reads nothing there.
pub static UNSERVED_BUFFERS: AtomicU64 = AtomicU64::new(0);

fn ours<'a>(this: This) -> Option<&'a Resource> {
    // SAFETY: ours by its table; the title holds the object while it uses the result.
    is_ours(this, &TABLE).then(|| unsafe { &*this.cast::<Resource>() })
}

/// The card image of a title texture, if `this` is one of ours and has one. It has memory from here on.
pub fn image(this: This) -> Option<Arc<CardImage>> {
    match &ours(this)?.kind {
        Kind::Texture { image, .. } => image.clone().filter(CardImage::ready),
        Kind::Buffer { .. } => None,
    }
}

/// The same, with or without memory yet.
pub(crate) fn image_as_made(this: This) -> Option<Arc<CardImage>> {
    match &ours(this)?.kind {
        Kind::Texture { image, .. } => image.clone(),
        Kind::Buffer { .. } => None,
    }
}

/// A title texture in title memory: its address and description, if `this` is one of ours and such a texture.
pub fn texture_in_title_memory(this: This) -> Option<(u64, D3D12_RESOURCE_DESC)> {
    let r = ours(this)?;
    match r.kind {
        Kind::Texture { va: Some(va), .. } => Some((va, r.desc)),
        _ => None,
    }
}

/// A title buffer: its title address (its GPU address) and length, if `this` is one of ours and a buffer.
pub fn buffer(this: This) -> Option<(u64, u64)> {
    let r = ours(this)?;
    match r.kind {
        Kind::Buffer { va, .. } => Some((va, r.desc.Width)),
        Kind::Texture { .. } => None,
    }
}

/// The description a title resource was made with.
pub fn desc(this: This) -> Option<D3D12_RESOURCE_DESC> {
    ours(this).map(|r| r.desc)
}

/// Device `CreateCommittedResource(heap, heap_flags, desc, state, clear, iid, out)` (0xd8).
pub(crate) extern "system" fn create_committed(
    _: This,
    heap: *const D3D12_HEAP_PROPERTIES,
    _heap_flags: u32,
    desc: *const D3D12_RESOURCE_DESC,
    _state: i32,
    _clear: *const D3D12_CLEAR_VALUE,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    put(out, std::ptr::null());
    // SAFETY: the title's descriptions, valid for this call.
    let (Some(heap), Some(&desc)) = (unsafe { heap.as_ref() }, unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    committed(desc, heap.Type.0 as u32, iid, out)
}

/// Device slot 0x3f8 (`this, heap_properties, heap_flags, desc, initial_layout, clear, session, castable count,
/// castable formats, iid, out`): the committed form the title's texture creator calls for its CPU-access textures and
/// targets (0x14193DE10).
#[allow(clippy::too_many_arguments)]
pub(crate) extern "system" fn create_committed_layout(
    _: This,
    heap: *const D3D12_HEAP_PROPERTIES,
    _heap_flags: u32,
    desc: *const D3D12_RESOURCE_DESC,
    _layout: u32,
    _clear: *const D3D12_CLEAR_VALUE,
    _session: *const std::ffi::c_void,
    _castable_count: u32,
    _castable: *const u32,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    put(out, std::ptr::null());
    // SAFETY: the title's descriptions, valid for this call.
    let (Some(heap), Some(&desc)) = (unsafe { heap.as_ref() }, unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    committed(desc, heap.Type.0 as u32, iid, out)
}

fn committed(desc: D3D12_RESOURCE_DESC, heap_type: u32, iid: *const Iid, out: *mut This) -> HRESULT {
    if desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
        let Some((va, memory)) = committed_memory(desc.Width, heap_type) else {
            return E_OUTOFMEMORY;
        };
        return hand_out_buffer(desc, va, memory, iid, out);
    }
    // A committed texture: title memory of its console size from the title's allocator, as the console's runtime
    // takes it (the title counts those allocations: its back-buffer pool 0x14247AD10).
    let held = super::allocator().zip(crate::tex::size::one(&desc)).and_then(|((alloc, _), info)| {
        let attributes = committed_attributes(info.size, heap_type);
        let p = alloc(info.size as usize, attributes) as u64;
        (p != 0).then_some((p, Memory::Allocated(attributes)))
    });
    match held {
        Some((va, memory)) => texture(desc, Some(va), Some(memory), false, iid, out),
        None => texture(desc, None, None, false, iid, out),
    }
}

/// Device `CreatePlacedResourceX(gpu_address, desc, initial_layout, clear, iid, out)` (0x428): a resource at a title
/// address. A buffer is that range of title memory; a texture is a card image whose bytes go up from the address
/// (usually already there: a file read, then the texture placed on it).
pub(crate) extern "system" fn create_at_address(
    _: This,
    gpu_address: u64,
    desc: *const D3D12_RESOURCE_DESC,
    _layout: u32,
    _clear: *const D3D12_CLEAR_VALUE,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    put(out, std::ptr::null());
    // SAFETY: the title's description, valid for this call.
    let Some(&desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_BUFFER {
        // A texture the title creates at a streamed handle (`LGX_STREAM`).
        if crate::stream::enabled() && crate::stream::handles::is_handle(gpu_address) {
            return at_handle(desc, gpu_address, iid, out);
        }
        let va = (gpu_address != 0).then_some(gpu_address);
        return texture(desc, va, va.map(|_| Memory::Title), true, iid, out);
    }
    if gpu_address == 0 || desc.Width == 0 {
        return E_INVALIDARG;
    }
    let given = title().back_buffer(gpu_address, desc.Width);
    if given > 0 {
        static GIVEN: AtomicU64 = AtomicU64::new(0);
        static BUFFERS: AtomicU64 = AtomicU64::new(0);
        let (all, n) = (GIVEN.fetch_add(given, Ordering::Relaxed) + given, BUFFERS.fetch_add(1, Ordering::Relaxed) + 1);
        if n.is_power_of_two() {
            tracing::info!(at = format_args!("{gpu_address:#x}"), width = desc.Width, n, all_mib = all >> 20, "lgx mem: a placed buffer's pages had no memory; they have now");
        }
    }
    hand_out_buffer(desc, gpu_address, Memory::Title, iid, out)
}

/// A resource created at a handle address: a mip handle has no object (success, the out
/// pointer null, said once); a loaded handle's object stands over the title memory it kept, with no card image (the
/// handle's texture is the stream's); a handle that is not alive is refused.
fn at_handle(desc: D3D12_RESOURCE_DESC, handle: u64, iid: *const Iid, out: *mut This) -> HRESULT {
    use crate::stream::facade::{AtHandle, facade};
    match facade().at_handle(handle) {
        AtHandle::Mip => {
            once!(info, "lgx stream: a resource created at a mip handle gets no object");
            S_OK
        }
        AtHandle::Loaded(va) => {
            TEXTURES_MADE.fetch_add(1, Ordering::Relaxed);
            let r = Box::new(Resource { obj: Object::new(&TABLE), desc, kind: Kind::Texture { image: None, va: Some(va), memory: Some(Memory::Title) } });
            hand_out(KIND, r, iid, &IIDS, out)
        }
        AtHandle::Dead => {
            once!(warn, handle = format_args!("{handle:#x}"), "lgx stream: a resource created at a handle that is not alive");
            E_INVALIDARG
        }
    }
}

/// The title allocator's attributes for a committed resource: its graphics allocator (128 at bit 16), 64 KiB or 2 MiB
/// pages (bits 14-15), 64 KiB alignment (log2 at bit 24), cached memory for DEFAULT heaps, write-combined for the
/// others (bits 29-32).
fn committed_attributes(width: u64, heap_type: u32) -> u64 {
    const GRAPHICS_ALLOCATOR: u64 = 128 << 16;
    const DEFAULT: u32 = 1;
    let pages: u64 = if width >= 2 << 20 { 2 } else { 1 };
    let memory: u64 = if heap_type == DEFAULT { 1 } else { 3 };
    GRAPHICS_ALLOCATOR | pages << 14 | 16 << 24 | memory << 29
}

/// Memory for a committed buffer of `width` bytes, zeroed: the title allocator's where the card sees it, else title
/// memory served for it.
fn committed_memory(width: u64, heap_type: u32) -> Option<(u64, Memory)> {
    let mem = title();
    if let Some((alloc, free)) = super::allocator() {
        let attributes = committed_attributes(width, heap_type);
        let p = alloc(width as usize, attributes) as u64;
        if p != 0 && mem.resolve(p).is_some() {
            // SAFETY: the allocator handed out `width` bytes at `p`.
            unsafe { std::ptr::write_bytes(p as *mut u8, 0, width as usize) };
            return Some((p, Memory::Allocated(attributes)));
        }
        if p != 0 {
            once!(info, "lgx: the title allocator's committed memory is not card memory; committed buffers take title memory");
            free(p as *mut _, attributes);
        }
    }
    let len = width.next_multiple_of(64 << 10);
    match mem.reserve_served(len, Class::Cached, 1 << 32, (1 << 40) - 1, 0) {
        Ok(va) => {
            // SAFETY: served read-write for `len` bytes.
            unsafe { std::ptr::write_bytes(va as *mut u8, 0, len as usize) };
            Some((va, Memory::Served))
        }
        Err(e) => {
            tracing::warn!(width, "lgx: committed buffer memory refused: {e}");
            None
        }
    }
}

fn hand_out_buffer(desc: D3D12_RESOURCE_DESC, va: u64, memory: Memory, iid: *const Iid, out: *mut This) -> HRESULT {
    if title().resolve(va).is_none() {
        let n = UNSERVED_BUFFERS.fetch_add(1, Ordering::Relaxed) + 1;
        if n.is_power_of_two() {
            tracing::warn!(va = format_args!("{va:#x}"), width = desc.Width, n, "lgx: a buffer in memory the card has no view of");
        }
    }
    let r = Box::new(Resource { obj: Object::new(&TABLE), desc, kind: Kind::Buffer { va, memory } });
    hand_out(KIND, r, iid, &IIDS, out)
}

/// A card image for a title texture description; tracked at `va` and uploaded from it when `upload`.
fn texture(desc: D3D12_RESOURCE_DESC, va: Option<u64>, memory: Option<Memory>, upload: bool, iid: *const Iid, out: *mut This) -> HRESULT {
    // The title makes several objects over one texture: what the card writes through one is read through the others.
    let shared = va.filter(|_| desc.Flags.0 & CARD_WRITES != 0).and_then(image::at).filter(|i| i.desc == desc);
    // One of the title's render-target pool gets its memory at its first use.
    let late = va.is_some_and(|va| crate::mem::target_pool::takes(&desc, va));
    // (The pool before this one goes first, if the card is past it now: both at once are more than some cards have.)
    if va.is_some_and(crate::mem::target_pool::holds)
        && let Some(host) = crate::host::vk()
    {
        crate::mem::retire::collect(&host.dev.raw);
    }
    let image = match shared.map_or_else(|| if late { CardImage::late(&desc) } else { CardImage::new(&desc) }, Ok) {
        Ok(i) => Some(i),
        Err(e) => {
            once!(warn, error = %e, "lgx: a card image was not made; the texture has none (its views read zero)");
            None
        }
    };
    if let (Some(va), Some(img)) = (va, &image) {
        let len = crate::tex::size::one(&desc).map_or(0, |i| i.size);
        if late {
            crate::mem::target_pool::member(img, va, len);
        }
        image::track(va, len, img);
        if upload {
            image::upload(img, va, image::Source::Create, None);
        }
    }
    TEXTURES_MADE.fetch_add(1, Ordering::Relaxed);
    let r = Box::new(Resource { obj: Object::new(&TABLE), desc, kind: Kind::Texture { image, va, memory } });
    hand_out(KIND, r, iid, &IIDS, out)
}

/// Textures made for placed views (device 0x230 / 0x238) at an address where the title made none, by address and
/// shape: one per kind, reused by every view of it. The title aliases textures on one range and keeps sampling older
/// ones through views it holds, so none goes for being overlapped; one goes when no descriptor names it any more
/// ([`sweep`]) or the title frees the memory under it ([`views_freed`]).
type ViewKey = (u64, u64, u32, u32, u16, u16, (i32, u32));

/// Below every key at `va`.
fn first_at(va: u64) -> ViewKey {
    (va, 0, 0, 0, 0, 0, (0, 0))
}

struct ViewTexture {
    /// Title bytes it covers.
    len: u64,
    /// Its T# base: descriptors naming it hold an address in `[base, base + card)`.
    base: u64,
    /// The bytes from `base` on: the image's, or for one in the render-target pool all of the pool's, whose memory it
    /// keeps.
    card: u64,
    /// The same of its twins (its unordered access views name those): base and card bytes.
    twins: Vec<(u64, u64)>,
    /// Sweeps in a row that found no descriptor naming it.
    unseen: u8,
    /// The sweep epoch of the last view made of it.
    touched: u64,
    img: Arc<CardImage>,
}

impl ViewTexture {
    fn new(img: Arc<CardImage>, len: u64) -> ViewTexture {
        let base = |i: &CardImage| lgx_vk::desc::image_base(&crate::desc::create::srv_slot(i, None));
        let twins = img.twins.iter().flat_map(|t| std::iter::once(&t.depth).chain(&t.stencil)).map(|t| (base(t), t.card_bytes)).collect();
        let (at, card) = img.pool_span().unwrap_or_else(|| (base(&img), img.card_bytes));
        ViewTexture { len, base: at, card, twins, unseen: 0, touched: SWEEP_EPOCH.load(Ordering::Relaxed), img }
    }
}

/// Images of textures the title released, held until no descriptor names them: a slot left in a view heap, or a list
/// recorded before and submitted after, must not read memory given to something else.
static RELEASED: std::sync::Mutex<Vec<ViewTexture>> = std::sync::Mutex::new(Vec::new());

fn released(img: Arc<CardImage>) {
    // (One without memory was never viewed.)
    if !img.has_memory() {
        return;
    }
    RELEASED.lock().unwrap_or_else(|e| e.into_inner()).push(ViewTexture::new(img, 0));
    sweeper();
}

/// Lets go of the images held for descriptors that may still name them, as the sweeps do in time.
#[cfg(test)]
pub(crate) fn forget_released() {
    let held = std::mem::take(&mut *RELEASED.lock().unwrap_or_else(|e| e.into_inner()));
    drop(held);
}

static VIEW_MADE: std::sync::Mutex<std::collections::BTreeMap<ViewKey, ViewTexture>> = std::sync::Mutex::new(std::collections::BTreeMap::new());
/// The largest span a view texture covers: how far below an address an overlapping one can start.
static VIEW_SPAN: AtomicU64 = AtomicU64::new(0);
/// View textures held now, and their title bytes.
pub static VIEW_TEXTURES_LIVE: AtomicU64 = AtomicU64::new(0);
pub static VIEW_TEXTURE_BYTES: AtomicU64 = AtomicU64::new(0);
/// View textures a newer one was made over (aliased; kept).
pub static VIEW_TEXTURES_REPLACED: AtomicU64 = AtomicU64::new(0);
/// View textures let go because no descriptor named them for two sweeps.
pub static VIEW_TEXTURES_SWEPT: AtomicU64 = AtomicU64::new(0);
pub static VIEW_TEXTURES_FREED: AtomicU64 = AtomicU64::new(0);
pub static VIEW_TEXTURES_MADE: AtomicU64 = AtomicU64::new(0);
/// The sweep's count, read by the view makers: a texture viewed since the sweep before the last is kept.
static SWEEP_EPOCH: AtomicU64 = AtomicU64::new(1);
/// Slots outside the view heaps a placed view of a view texture was written to (the title's own records): roots too.
static OUTSIDE: std::sync::Mutex<Option<std::collections::HashSet<u64>>> = std::sync::Mutex::new(None);

fn drop_entry(k: &ViewKey, t: &ViewTexture) {
    image::untrack(k.0, &t.img);
    VIEW_TEXTURES_LIVE.fetch_sub(1, Ordering::Relaxed);
    VIEW_TEXTURE_BYTES.fetch_sub(t.len, Ordering::Relaxed);
}

/// The title freed `[at, at + len)`: the placed-view images made at addresses there go (to the grave: work in flight
/// may still read them).
pub fn views_freed(at: u64, len: u64) {
    let mut made = VIEW_MADE.lock().unwrap_or_else(|e| e.into_inner());
    let keys: Vec<ViewKey> = made.range(first_at(at)..first_at(at.saturating_add(len))).map(|(k, _)| *k).collect();
    let mut gone = Vec::with_capacity(keys.len());
    for k in keys {
        if let Some(t) = made.remove(&k) {
            drop_entry(&k, &t);
            gone.push(t.img);
        }
    }
    drop(made);
    VIEW_TEXTURES_FREED.fetch_add(gone.len() as u64, Ordering::Relaxed);
}

/// A placed view of a view texture was written to `handle`: a slot outside the view heaps is kept as a root.
pub(crate) fn view_written(handle: u64) {
    if handle != 0 && !super::descriptor_heap::in_view_heap(handle) {
        OUTSIDE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(handle);
    }
}

/// Copies `out.len()` bytes at `at` of this process, or fails where a page is not readable (a heap let go, a record
/// decommitted) instead of faulting.
pub fn read_guarded(at: u64, out: &mut [u8]) -> bool {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut n = 0usize;
    // SAFETY: the system copies what is readable and reports the rest; `out` is ours.
    unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const _, out.as_mut_ptr().cast(), out.len(), &mut n) != 0 && n == out.len() }
}

/// Writes `bytes` at `at` of this process, or nothing where the page cannot be written.
fn write_guarded(at: u64, bytes: &[u8]) -> bool {
    use windows_sys::Win32::System::Diagnostics::Debug::WriteProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut n = 0usize;
    // SAFETY: the system writes what can be written and reports the rest; `bytes` is ours.
    unsafe { WriteProcessMemory(GetCurrentProcess(), at as *const _, bytes.as_ptr().cast(), bytes.len(), &mut n) != 0 && n == bytes.len() }
}

/// The title freed its render-target pool, whose textures it released before: a new set of them is about to be made, as
/// large as the old. So what it released goes now, and not after the sweeps that make sure of it otherwise. The title does
/// not write again every slot it gave views of them: such a slot is emptied, as a program that reads it must not meet
/// memory given to something else. (The title is past all use of memory it frees.)
pub(crate) fn let_go_released() {
    let from = std::time::Instant::now();
    let held = || {
        let r = RELEASED.lock().unwrap_or_else(|e| e.into_inner());
        (r.len(), r.iter().map(|t| t.img.card_bytes).sum::<u64>() >> 20)
    };
    let targets = || lgx_vk::ledger::bytes()[lgx_vk::ledger::Owner::Targets as usize] >> 20;
    let (before, held_before) = (held(), targets());
    sweep(true);
    if let Some(host) = crate::host::vk() {
        crate::mem::retire::collect(&host.dev.raw);
    }
    let after = held();
    tracing::info!(textures = before.0, mib = before.1, slots_emptied = SLOTS_EMPTIED.load(Ordering::Relaxed), left = after.0, left_mib = after.1, targets_before_mib = held_before, targets_mib = targets(), ms = from.elapsed().as_millis() as u64, "lgx tex: the title freed its render-target pool; the textures it released go now");
}

/// Slots emptied as what they named went, since the start.
static SLOTS_EMPTIED: AtomicU64 = AtomicU64::new(0);

/// The one of `ranges` (by start: start, end, whose) that `b` lies in: whose it is.
fn whose(ranges: &[(u64, u64, u64)], b: u64) -> Option<u64> {
    let i = ranges.partition_point(|&(s, ..)| s <= b);
    (b != 0 && i > 0 && b < ranges[i - 1].1).then(|| ranges[i - 1].2)
}

/// Whether a texture stays after a sweep numbered `epoch`, which found it `named` or not. `touched`: the sweep it was
/// last viewed at; `unseen`: how many in a row did not find it.
fn stays(named: bool, touched: u64, epoch: u64, unseen: &mut u8) -> bool {
    *unseen = if named || touched + 1 >= epoch { 0 } else { *unseen + 1 };
    *unseen < 2
}

/// The sweep (every two seconds, or as [`sweep_due`] says, from the first view texture on): marks the view textures a
/// descriptor names, reading every view heap and every outside slot a view of one was written to; one neither named nor viewed for two sweeps
/// in a row goes (to the grave, which holds it past work in flight). The card reads a texture only through a T#,
/// and every T# the title can bind lies in a view heap (or is copied there from a slot kept here), so this is the
/// texture's lifetime however the title aliases or copies.
///
/// `at_once`: the textures the title released all go, and the slots that name them are emptied. Returns the card bytes of those
/// it did not find and that wait for the next.
fn sweep(at_once: bool) -> u64 {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let epoch = SWEEP_EPOCH.fetch_add(1, Ordering::Relaxed) + 1;
    // The address ranges to look for, sorted by base; those of textures that go whoever names them.
    let (ranges, going): (Vec<(u64, u64, u64)>, std::collections::HashSet<u64>) = {
        let made = VIEW_MADE.lock().unwrap_or_else(|e| e.into_inner());
        let released = RELEASED.lock().unwrap_or_else(|e| e.into_inner());
        if made.is_empty() && released.is_empty() {
            return 0;
        }
        let mut r: Vec<(u64, u64, u64)> = made
            .values()
            .chain(released.iter())
            .flat_map(|t| std::iter::once(&(t.base, t.card)).chain(&t.twins).map(|&(at, len)| (at, at + len.max(256), t.base)).collect::<Vec<_>>())
            .collect();
        r.sort_unstable();
        let mut going: std::collections::HashSet<u64> = if at_once { released.iter().map(|t| t.base).collect() } else { Default::default() };
        made.values().for_each(|t| _ = going.remove(&t.base));
        (r, going)
    };
    // Slots to be emptied.
    let mut emptied: Vec<u64> = Vec::new();
    let mut named = |at: u64, slot: &[u8], seen: &mut std::collections::HashSet<u64>| match whose(&ranges, lgx_vk::desc::image_base(slot)) {
        Some(t) if going.contains(&t) => {
            emptied.push(at);
            false
        }
        Some(t) => {
            seen.insert(t);
            true
        }
        None => false,
    };
    let mut seen = std::collections::HashSet::new();
    let mut buf = vec![0u8; 1 << 20];
    for (start, size) in super::descriptor_heap::view_heaps() {
        let mut at = start;
        while at < start + size {
            let n = ((start + size - at) as usize).min(buf.len());
            if read_guarded(at, &mut buf[..n]) {
                for (k, slot) in buf[..n].chunks_exact(32).enumerate() {
                    named(at + 32 * k as u64, slot, &mut seen);
                }
            }
            at += n as u64;
        }
    }
    let outside: Vec<u64> = OUTSIDE.lock().unwrap_or_else(|e| e.into_inner()).iter().flat_map(|s| s.iter().copied()).collect();
    let mut stale = Vec::new();
    for h in outside {
        let mut slot = [0u8; 32];
        if !(read_guarded(h, &mut slot) && named(h, &slot, &mut seen)) {
            stale.push(h);
        }
    }
    if let Some(set) = OUTSIDE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        for h in &stale {
            set.remove(h);
        }
    }
    for at in emptied {
        // (Written since with something else: that stays. One outside the heaps is a record of the title's own.)
        let mut slot = [0u8; 32];
        if read_guarded(at, &mut slot) && whose(&ranges, lgx_vk::desc::image_base(&slot)).is_some_and(|t| going.contains(&t)) {
            if super::descriptor_heap::in_view_heap(at) {
                crate::desc::create::empty_slot(at);
            } else {
                write_guarded(at, &crate::desc::create::NOTHING);
            }
            SLOTS_EMPTIED.fetch_add(1, Ordering::Relaxed);
        }
    }
    // (One released since the ranges were listed was not looked for.)
    let looked_for: std::collections::HashSet<u64> = ranges.iter().map(|r| r.2).collect();
    let (let_go, leaving) = {
        let mut r = RELEASED.lock().unwrap_or_else(|e| e.into_inner());
        let gone = r
            .extract_if(.., |t| {
                let named = seen.contains(&t.base) || !looked_for.contains(&t.base);
                !stays(named, t.touched, epoch, &mut t.unseen) || at_once && !named
            })
            .collect::<Vec<_>>();
        (gone, r.iter().filter(|t| !seen.contains(&t.base)).map(|t| t.img.card_bytes).sum())
    };
    drop(let_go);
    let mut made = VIEW_MADE.lock().unwrap_or_else(|e| e.into_inner());
    let mut gone = Vec::new();
    made.retain(|k, t| {
        if stays(seen.contains(&t.base), t.touched, epoch, &mut t.unseen) {
            return true;
        }
        drop_entry(k, t);
        gone.push(t.img.clone());
        false
    });
    drop(made);
    let swept = VIEW_TEXTURES_SWEPT.fetch_add(gone.len() as u64, Ordering::Relaxed) + gone.len() as u64;
    if epoch % 15 == 0 || gone.len() >= 256 {
        tracing::info!(
            live = VIEW_TEXTURES_LIVE.load(Ordering::Relaxed),
            live_mib = VIEW_TEXTURE_BYTES.load(Ordering::Relaxed) >> 20,
            named = seen.len(),
            swept_now = gone.len(),
            swept,
            made = VIEW_TEXTURES_MADE.load(Ordering::Relaxed),
            aliased = VIEW_TEXTURES_REPLACED.load(Ordering::Relaxed),
            freed = VIEW_TEXTURES_FREED.load(Ordering::Relaxed),
            released_held = RELEASED.lock().unwrap_or_else(|e| e.into_inner()).len(),
            "lgx tex: placed-view textures swept"
        );
    }
    leaving
}

/// Card bytes of the textures a sweep could let go.
fn sweepable() -> u64 {
    let sum = |t: &ViewTexture| t.img.card_bytes;
    let made: u64 = VIEW_MADE.lock().unwrap_or_else(|e| e.into_inner()).values().map(sum).sum();
    made + RELEASED.lock().unwrap_or_else(|e| e.into_inner()).iter().map(sum).sum::<u64>()
}

/// The turns between sweeps when little has come to be let go, and how much more, or on its way out, is a reason to sweep
/// at once.
const SWEEP_TURNS: u32 = 15;
const SWEEP_AT_ONCE: u64 = 64 << 20;

/// Whether to sweep this turn, `turns` after the last sweep, which left `left` bytes, `leaving` of them released and named
/// nowhere; there are `now`. A sweep reads every view heap, and those lie in card memory, which the CPU reads slowly over
/// the bus.
fn sweep_due(turns: u32, left: u64, leaving: u64, now: u64) -> bool {
    turns >= SWEEP_TURNS || leaving >= SWEEP_AT_ONCE || now >= left.saturating_add(SWEEP_AT_ONCE)
}

fn sweeper() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new().name("lgx view sweep".into()).spawn(|| {
            let (mut turns, mut left, mut leaving) = (0, 0, 0);
            loop {
                std::thread::sleep(std::time::Duration::from_secs(2));
                turns += 1;
                if crate::mem::fewer_queries() && !sweep_due(turns, left, leaving, sweepable()) {
                    continue;
                }
                leaving = sweep(false);
                (turns, left) = (0, sweepable());
            }
        });
    });
}

/// The flags of textures the card writes: render target, depth, unordered access.
const CARD_WRITES: i32 = 7;

/// Whether live image `img` is the texture a placed view describes as `desc` at the same address: its shape, with at
/// least the mips and slices asked for, and its format; for one the card writes also another format of the same texel
/// size (a typeless target viewed under a typed description), as a second image there would not have its contents.
fn stands_for(img: &CardImage, desc: &D3D12_RESOURCE_DESC) -> bool {
    let d = &img.desc;
    let of_3d = d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D;
    let slices = if of_3d { d.DepthOrArraySize == desc.DepthOrArraySize } else { d.DepthOrArraySize.max(1) >= desc.DepthOrArraySize.max(1) };
    let shape = d.Dimension == desc.Dimension && d.Width == desc.Width && d.Height == desc.Height && slices && img.mips >= u32::from(desc.MipLevels) && d.SampleDesc.Count.max(1) == desc.SampleDesc.Count.max(1);
    let texel = |d: &D3D12_RESOURCE_DESC| image::console_layout(d).map(|t| (t.planes.len(), t.planes[0].layout.desc.block, t.planes[0].layout.desc.element_bytes));
    shape && (d.Format == desc.Format || (d.Flags.0 & CARD_WRITES != 0 && texel(d).is_some_and(|t| t.1 == 1 && Some(t) == texel(desc))))
}

/// Marks `img`, made for a view at `va`, as viewed now; false when the sweep has taken it out.
fn view_again(va: u64, img: &Arc<CardImage>) -> bool {
    let mut made = VIEW_MADE.lock().unwrap_or_else(|e| e.into_inner());
    let t = made.range_mut(first_at(va)..).take_while(|(k, _)| k.0 == va).map(|(_, t)| t).find(|t| Arc::ptr_eq(&t.img, img));
    t.map(|t| t.touched = SWEEP_EPOCH.load(Ordering::Relaxed)).is_some()
}

/// The card image of the texture at `va` for a placed view: the live one there with the same description, or one
/// made now and uploaded from the address.
pub(crate) fn image_for_view(va: u64, desc: &D3D12_RESOURCE_DESC) -> Option<Arc<CardImage>> {
    if va == 0 || desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
        return None;
    }
    // What the card is to write that `img` was not made for.
    let missing = |img: &CardImage| desc.Flags.0 & CARD_WRITES & !img.desc.Flags.0;
    // (One made for a view alone, and never written by the card, is made again below; the title's own is all there is.)
    let made_again = |img: &CardImage| img.held.load(Ordering::Acquire) && missing(img) != 0 && img.desc.Flags.0 & CARD_WRITES == 0;
    if let Some(img) = image::at(va).filter(|i| stands_for(i, desc) && !made_again(i)) {
        if missing(&img) != 0 {
            super::once!(error, va = format_args!("{va:#x}"), missing = missing(&img), "lgx tex: a view asks for a use its image was not made for");
        }
        // One made for a view may be on its way out in a sweep that has read this slot's heap already: marked here it
        // stays, and one gone meanwhile is made again.
        if !img.held.load(Ordering::Acquire) || view_again(va, &img) {
            return Some(img).filter(CardImage::ready);
        }
    }
    let key = (va, desc.Width, desc.Height, desc.Format.0 as u32, desc.MipLevels, desc.DepthOrArraySize, (desc.Dimension.0, desc.SampleDesc.Count.max(1)));
    let epoch = SWEEP_EPOCH.load(Ordering::Relaxed);
    let mut made = VIEW_MADE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(t) = made.get_mut(&key) {
        t.touched = epoch;
        if !made_again(&t.img) {
            if missing(&t.img) != 0 {
                super::once!(error, va = format_args!("{va:#x}"), missing = missing(&t.img), "lgx tex: a view asks for a use its image was not made for");
            }
            return Some(t.img.clone());
        }
    }
    // The title's bytes are still all its contents: another with all uses takes its place, uploaded from there. The old
    // one is kept while a descriptor may name it, and shows what the title wrote.
    if let Some(t) = made.remove(&key) {
        super::once!(info, va = format_args!("{va:#x}"), missing = missing(&t.img), "lgx tex: an image made for reading is made again, to be written");
        drop_entry(&key, &t);
        released(t.img);
    }
    let len = crate::tex::size::one(desc).map_or(0, |i| i.size);
    let from = va.saturating_sub(VIEW_SPAN.load(Ordering::Relaxed));
    let overlapped = made.range(first_at(from)..first_at(va.saturating_add(len.max(1)))).filter(|(k, t)| k.0 + t.len.max(1) > va).count();
    VIEW_TEXTURES_REPLACED.fetch_add(overlapped as u64, Ordering::Relaxed);
    let img = CardImage::new(desc).ok()?;
    img.held.store(true, Ordering::Release);
    // The title's own texture there keeps the address's writes; this one is uploaded once, as made.
    if image::at(va).is_none() {
        image::track(va, len, &img);
    }
    image::upload(&img, va, image::Source::View, None);
    made.insert(key, ViewTexture::new(img.clone(), len));
    drop(made);
    VIEW_SPAN.fetch_max(len, Ordering::Relaxed);
    VIEW_TEXTURES_LIVE.fetch_add(1, Ordering::Relaxed);
    VIEW_TEXTURE_BYTES.fetch_add(len, Ordering::Relaxed);
    VIEW_TEXTURES_MADE.fetch_add(1, Ordering::Relaxed);
    sweeper();
    Some(img)
}

extern "system" fn query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    answer(KIND, iid, object::is(iid, &IIDS).then_some(this), out)
}

extern "system" fn release(this: This) -> u32 {
    release_boxed::<Resource>(this)
}

/// `Map` (0x40): title memory, its CPU address its title address. A texture without title memory is refused.
extern "system" fn map(this: This, _sub: u32, _range: *const D3D12_RANGE, out: *mut *mut std::ffi::c_void) -> HRESULT {
    // SAFETY: ours (the title calls it through our table).
    let va = match unsafe { &(*this.cast::<Resource>()).kind } {
        Kind::Buffer { va, .. } => Some(*va),
        Kind::Texture { va, image, .. } => {
            if let Some(img) = image.as_ref().filter(|_| crate::rec::home::on()) {
                img.locked(crate::rec::home::is_read_lock(this, out as usize));
            }
            *va
        }
    };
    match va {
        Some(va) => {
            put(out, va as *mut _);
            S_OK
        }
        None => {
            put(out, std::ptr::null_mut());
            once!(warn, "lgx: Map of a texture without title memory refused");
            E_INVALIDARG
        }
    }
}

/// `Unmap` (0x48): the bytes the title wrote in a mapped texture go up into its card image in the next prologue. An
/// empty written range (`{0, 0}`) sends nothing.
extern "system" fn unmap(this: This, _sub: u32, range: *const D3D12_RANGE) {
    // SAFETY: ours (the title calls it through our table).
    let Kind::Texture { image: Some(img), va: Some(va), .. } = (unsafe { &(*this.cast::<Resource>()).kind }) else { return };
    if img.was_locked_to_read() {
        return;
    }
    // SAFETY: the title's range, valid for this call (null: all of it written).
    if let Some(r) = unsafe { range.as_ref() }
        && r.End <= r.Begin
    {
        return;
    }
    image::upload(img, *va, image::Source::Unmap, None);
}

/// `GetDesc` (0x50), returned through the hidden first argument.
extern "system" fn get_desc(a: *mut std::ffi::c_void, b: *mut std::ffi::c_void) -> *mut D3D12_RESOURCE_DESC {
    let (this, ret) = super::hidden_return::<D3D12_RESOURCE_DESC>(a, b, |p| super::has_table(p, &[TABLE.0.as_ptr()]));
    // SAFETY: ours (the title calls it through our table).
    put(ret, unsafe { (*this.cast::<Resource>()).desc });
    ret
}

/// `GetGPUVirtualAddress` (0x58): a buffer's title address, and a texture's where it has one.
extern "system" fn gpu_address(this: This) -> u64 {
    // SAFETY: ours (the title calls it through our table).
    match unsafe { &(*this.cast::<Resource>()).kind } {
        Kind::Buffer { va, .. } => *va,
        Kind::Texture { va, .. } => va.unwrap_or(0),
    }
}

static TABLE: Table<SLOTS> = {
    let mut f = d3d12_object(missing_table::<KIND, SLOTS>());
    f[0] = query as *const ();
    f[2] = release as *const ();
    f[7] = parent_device as *const (); // 0x38
    f[8] = map as *const (); // 0x40
    f[9] = unmap as *const (); // 0x48
    f[10] = get_desc as *const (); // 0x50
    f[11] = gpu_address as *const (); // 0x58
    Table(f)
};
pub(crate) fn table() -> &'static Table<SLOTS> { &TABLE } // the slot coverage

#[cfg(test)]
mod sweep_tests {
    use super::*;

    #[test]
    fn a_sweep_is_due_with_time_or_with_much_to_let_go() {
        assert!(!sweep_due(1, 0, 0, 0) && !sweep_due(SWEEP_TURNS - 1, 5, 0, 5 + SWEEP_AT_ONCE - 1));
        assert!(sweep_due(SWEEP_TURNS, 0, 0, 0), "in time");
        assert!(sweep_due(1, 5, 0, 5 + SWEEP_AT_ONCE), "at once");
        assert!(!sweep_due(1, 1 << 40, 0, 0), "less than was left");
        assert!(!sweep_due(1, 1 << 40, SWEEP_AT_ONCE - 1, 1 << 40) && sweep_due(1, 1 << 40, SWEEP_AT_ONCE, 1 << 40), "much that is on its way out");
    }

    #[test]
    fn an_address_is_of_the_texture_it_lies_in() {
        let ranges = [(0x100, 0x200, 1), (0x200, 0x300, 2), (0x900, 0xA00, 2)];
        let of = |b| whose(&ranges, b);
        assert_eq!([0, 0xFF, 0x100, 0x1FF, 0x200, 0x300, 0x9FF, 0xA00].map(of), [None, None, Some(1), Some(1), Some(2), None, Some(2), None]);
    }

    #[test]
    fn a_guarded_write_fails_where_there_is_no_memory() {
        let mut to = [7u64];
        assert!(write_guarded(to.as_mut_ptr() as u64, &[0; 8]) && to == [0]);
        assert!(!write_guarded(0, &[0; 8]) && !write_guarded(8, &[0; 8]));
    }

    #[test]
    fn a_texture_goes_after_two_sweeps_that_did_not_find_it() {
        // Released during sweep 7: the next one may have begun before.
        let mut unseen = 0;
        assert!(stays(false, 7, 8, &mut unseen) && stays(false, 7, 9, &mut unseen) && !stays(false, 7, 10, &mut unseen));
        // Found in between: counted anew.
        let mut unseen = 1;
        assert!(stays(true, 7, 20, &mut unseen) && stays(false, 7, 21, &mut unseen) && !stays(false, 7, 22, &mut unseen));
    }

    #[test]
    fn a_guarded_read_fails_where_there_is_no_memory() {
        let mut out = [0u8; 8];
        assert!(read_guarded([7u64].as_ptr() as u64, &mut out) && u64::from_le_bytes(out) == 7);
        assert!(!read_guarded(0, &mut out) && !read_guarded(8, &mut out));
    }
}
