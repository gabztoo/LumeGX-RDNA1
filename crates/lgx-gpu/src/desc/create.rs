//! View creation: what the title's view calls write into its 32-byte slots, card-native.
//!
//! - **Buffer views** (CBV, buffer SRV/UAV): the card's V# for the range at its title address (title memory is the
//!   card's at the same address): `Descriptors::buffer` for raw and constant views, with the stride patched into
//!   word 1 bits 16-29 for structured and constant views (the title reads those with `idxen`, I: the GFX12 V# keeps
//!   STRIDE where GFX10 had it); `Descriptors::texel` for typed views.
//! - **Texture views**: the T# of a view of the resource's card image (`Descriptors::image_of_view`).
//! - Null resource: zero words.
//!
//! Slots (console device table): 0x88 CBV `(desc, handle)`, 0x90 SRV `(resource, desc, handle)`, 0x98 UAV
//! `(resource, counter, desc, handle)`, 0xb8 `CopyDescriptors`, 0xc0 `CopyDescriptorsSimple` (slot bytes move as they
//! are: card descriptors are position-free).

use ash::vk;
use lgx_vk::desc::BufferKind;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::obj::{This, device::STRIDES, once, placed_view::DEFAULT_MAPPING, resource};
use crate::tex::image::{CardImage, ViewKey, vk_format};

/// Bytes of one element of a typed buffer format.
pub fn bytes_of_pub(f: vk::Format) -> u64 {
    bytes_of(f)
}

fn bytes_of(f: vk::Format) -> u64 {
    buffer_element(f).unwrap_or(4)
}

/// Bytes of one element of `f` where it is a format of the card's typed buffers; `None` for the others (depth,
/// sRGB, shared exponent, 16-bit packed, blocks): a typed access through one could hang the card.
pub(crate) fn buffer_element(f: vk::Format) -> Option<u64> {
    use vk::Format as F;
    Some(match f {
        F::R32G32B32A32_SFLOAT | F::R32G32B32A32_UINT | F::R32G32B32A32_SINT => 16,
        F::R32G32B32_SFLOAT | F::R32G32B32_UINT | F::R32G32B32_SINT => 12,
        F::R16G16B16A16_SFLOAT | F::R16G16B16A16_UNORM | F::R16G16B16A16_UINT | F::R16G16B16A16_SNORM | F::R16G16B16A16_SINT => 8,
        F::R32G32_SFLOAT | F::R32G32_UINT | F::R32G32_SINT => 8,
        F::R16G16_SFLOAT | F::R16G16_UNORM | F::R16G16_UINT | F::R16G16_SNORM | F::R16G16_SINT => 4,
        F::R8G8_UNORM | F::R8G8_UINT | F::R8G8_SNORM | F::R8G8_SINT => 2,
        F::R16_SFLOAT | F::R16_UNORM | F::R16_UINT | F::R16_SNORM | F::R16_SINT => 2,
        F::R8_UNORM | F::R8_UINT | F::R8_SNORM | F::R8_SINT => 1,
        F::R32_SFLOAT | F::R32_UINT | F::R32_SINT => 4,
        F::R8G8B8A8_UNORM | F::R8G8B8A8_UINT | F::R8G8B8A8_SNORM | F::R8G8B8A8_SINT | F::B8G8R8A8_UNORM => 4,
        F::A2B10G10R10_UNORM_PACK32 | F::A2B10G10R10_UINT_PACK32 | F::B10G11R11_UFLOAT_PACK32 => 4,
        _ => return None,
    })
}

/// The words of a V#, and back.
pub(crate) fn words(v: [u8; 16]) -> [u32; 4] {
    std::array::from_fn(|k| lgx_vk::desc::dword(&v, k))
}

pub(crate) fn bytes(w: [u32; 4]) -> [u8; 16] {
    let mut v = [0; 16];
    for (b, w) in v.chunks_exact_mut(4).zip(w) {
        b.copy_from_slice(&w.to_le_bytes());
    }
    v
}

/// A typed view's V# where the card can take a typed access through it, else one without records (loads read 0,
/// stores are dropped): `lgx_isa::typed`. `element`: the bytes of one.
fn typed_or_empty(v: [u8; 16], element: u64) -> [u8; 16] {
    if lgx_isa::typed::safe_element(words(v), element as u32, 0) {
        return v;
    }
    once!(warn, "lgx desc: a typed buffer view whose access could hang the card (misaligned, or no such format); it reads 0");
    bytes(lgx_isa::typed::NO_RECORDS)
}

/// The card V# of a raw or strided range (`stride` 0: raw bytes).
pub fn card_buffer(va: u64, bytes: u64, stride: u32, kind: BufferKind) -> Option<[u8; 16]> {
    let host = crate::host::vk()?;
    let mut v = host.desc.buffer(va, bytes.max(4), kind);
    if stride > 0 {
        let mut w1 = u32::from_le_bytes([v[4], v[5], v[6], v[7]]);
        w1 = (w1 & !(0x3fff << 16)) | ((stride & 0x3fff) << 16);
        v[4..8].copy_from_slice(&w1.to_le_bytes());
    }
    Some(v)
}

/// A view was made of `bytes` at `va`: what of them the card has no memory for gets some. The title names buffers in its
/// alias pool by address alone (device 0x230, 0x238: no resource is made), and a scalar load from pages with nothing
/// bound loses the card ([`crate::mem::TitleMemory::back_buffer`]).
fn on_card(va: u64, bytes: u64) {
    if bytes != 0 && !crate::mem::WINDOW.contains(&va) && !crate::mem::title().g_range().contains(&va) {
        crate::counters::bump(crate::counters::Counter::ViewsOutside);
        once!(warn, va = format_args!("{va:#x}"), bytes, "lgx desc: a buffer view outside the title's memory");
    }
    crate::mem::by_class::viewed(va, bytes);
    crate::mem::apart::viewed(va, bytes);
    crate::mem::ring::viewed(va, bytes);
    crate::mem::title().back_buffer(va, bytes);
}

/// Whether a view at `va` is of nothing: no buffer lies in the first 64 KiB, and a descriptor there would lose the card
/// where the console reads 0.
fn of_nothing(va: u64) -> bool {
    let nothing = va < 0x1_0000;
    if nothing {
        crate::counters::bump(crate::counters::Counter::ViewsOfNothing);
    }
    nothing
}

/// The slot of a view of a whole buffer (one without a description, or with one of another kind).
pub(crate) fn whole_buffer(va: u64, width: u64) -> [u8; 32] {
    if of_nothing(va) {
        return v_slot([0; 16]);
    }
    on_card(va, width);
    v_slot(card_buffer(va, width, 0, BufferKind::Storage).unwrap_or([0; 16]))
}

/// The card V# of a buffer view over `[va, va + width)`: `first` / `count` elements of `stride` bytes (0: raw 4-byte
/// words when `raw`, else elements of the typed `format`); `storage` for a UAV.
pub(crate) fn buffer_view(va: u64, width: u64, first: u64, count: u32, stride: u32, raw: bool, format: DXGI_FORMAT, storage: bool) -> [u8; 16] {
    let Some(host) = crate::host::vk() else { return [0; 16] };
    let typed = stride == 0 && !raw && format != DXGI_FORMAT_R32_TYPELESS && format != DXGI_FORMAT_UNKNOWN;
    let vf = vk_format(format.0 as u32);
    let elem = if stride > 0 {
        u64::from(stride)
    } else if typed {
        bytes_of(vf)
    } else {
        4
    };
    if of_nothing(va) {
        return if typed { self::bytes(lgx_isa::typed::NO_RECORDS) } else { [0; 16] };
    }
    let base = va + first * elem;
    let bytes = (u64::from(count) * elem).min(width.saturating_sub(first * elem));
    on_card(base, bytes);
    if storage {
        crate::mem::apart::card_writes(base, bytes);
    }
    if typed && buffer_element(vf).is_some() {
        return typed_or_empty(host.desc.texel(base, bytes.max(elem), vf, storage), elem);
    }
    if typed {
        once!(warn, format = format.0, "lgx desc: a typed buffer view of a format with no card buffer format; it reads 0");
        return self::bytes(lgx_isa::typed::NO_RECORDS);
    }
    if stride > 0 {
        if crate::pso::spirv::on() && !crate::pso::native::console_views() {
            return host.desc.in_bytes(base, stride, bytes / elem * elem, BufferKind::Storage);
        }
        // structured: idxen loads bounded at the element count (lgx-vk `Descriptors::structured`)
        return host.desc.structured(base, stride, (bytes / elem) as u32, BufferKind::Storage);
    }
    card_buffer(base, bytes, 0, BufferKind::Storage).unwrap_or([0; 16])
}

/// The card V# of a constant view: 16-byte elements, so the title's idxen loads, scalar loads and raw loads are all
/// bounded or read as the console's view (lgx-vk `Descriptors::structured`, card test `constant_view_scalar_and_raw_loads`).
fn constant_view(va: u64, bytes: u64) -> Option<[u8; 16]> {
    if of_nothing(va) {
        return Some([0; 16]);
    }
    on_card(va, bytes);
    if crate::pso::spirv::on() && !crate::pso::native::console_views() {
        return Some(crate::host::vk()?.desc.in_bytes(va, 0, bytes.next_multiple_of(16).max(16), BufferKind::Storage));
    }
    Some(crate::host::vk()?.desc.structured(va, 16, bytes.div_ceil(16).max(1) as u32, BufferKind::Storage))
}

/// The slot of a view of nothing: every kind of access finds nothing there and reads zeros (the device takes null
/// descriptors, lgx-vk `Device`). It is also what a slot holds that the title
/// never wrote.
pub(crate) const NOTHING: [u8; 32] = [0; 32];

/// Writes a view of the title's into its slot; `what` made it, for the pool's check.
pub(crate) fn write_slot(handle: u64, words: [u8; 32], what: &str) {
    if handle == 0 {
        return;
    }
    super::slots::writing(handle, what);
    if crate::stream::enabled() {
        crate::stream::views::write_slot(handle, &words);
    } else {
        // SAFETY: a title view handle is the address of a 32-byte slot of one of its descriptor heaps.
        unsafe { (handle as *mut [u8; 32]).write_unaligned(words) };
        crate::mem::written(handle, 32);
    }
}

/// Empties a slot the title gives back, or one that names a texture that goes.
pub(crate) fn empty_slot(at: u64) {
    if crate::stream::enabled() {
        crate::stream::views::write_slot(at, &NOTHING);
    } else {
        // SAFETY: a slot of a live view heap of the title's, which has no more use for what it holds.
        unsafe { (at as *mut [u8; 32]).write_unaligned(NOTHING) };
        crate::mem::written(at, 32);
    }
}

/// Moves `count` of the title's slots of heap kind `kind` from `src` to `dst`, as a memmove.
fn move_slots(dst: u64, src: u64, count: u64, kind: u32) {
    const { assert!(STRIDES[0] as u64 == crate::stream::holders::SLOT) };
    let len = count * u64::from(STRIDES[kind as usize]);
    if kind == 0 {
        super::slots::copying(dst, len);
    }
    if kind == 0 && crate::stream::enabled() {
        crate::stream::views::copy_slots(dst, src, count);
    } else {
        // SAFETY: the title's slots, `count` of its heap's stride each; ranges may overlap (memmove).
        unsafe { std::ptr::copy(src as *const u8, dst as *mut u8, len as usize) };
        crate::mem::written(dst, len);
    }
}

/// (Both halves: the programs read the second.)
pub(crate) fn v_slot(v: [u8; 16]) -> [u8; 32] {
    lgx_vk::desc::with_plain(v)
}

/// The view formats of a depth texture's stencil plane: of 24-bit, 32-bit and the console's 16-bit depth.
const STENCIL_VIEWS: [i32; 3] = [47, 22, 120];

pub(crate) fn srv_key(img: &CardImage, d: Option<&D3D12_SHADER_RESOURCE_VIEW_DESC>) -> ViewKey {
    let all = ViewKey { format: vk::Format::UNDEFINED, view_type: img.view_type(), mip: 0, mips: img.mips, layer: 0, layers: img.layers, depth_only: true, stencil: false };
    let Some(d) = d else { return all };
    let format = if d.Format == DXGI_FORMAT_UNKNOWN { vk::Format::UNDEFINED } else { vk_format(d.Format.0 as u32) };
    let mips = |n: u32| if n == u32::MAX || n == 0 { img.mips } else { n };
    use vk::ImageViewType as T;
    // SAFETY: the union member the view dimension names.
    let (view_type, mip, n, layer, layers) = unsafe {
        match d.ViewDimension {
            D3D12_SRV_DIMENSION_TEXTURE1D => (T::TYPE_1D, d.Anonymous.Texture1D.MostDetailedMip, mips(d.Anonymous.Texture1D.MipLevels), 0, 1),
            D3D12_SRV_DIMENSION_TEXTURE1DARRAY => {
                let a = d.Anonymous.Texture1DArray;
                (T::TYPE_1D_ARRAY, a.MostDetailedMip, mips(a.MipLevels), a.FirstArraySlice, a.ArraySize)
            }
            D3D12_SRV_DIMENSION_TEXTURE2D => (T::TYPE_2D, d.Anonymous.Texture2D.MostDetailedMip, mips(d.Anonymous.Texture2D.MipLevels), 0, 1),
            D3D12_SRV_DIMENSION_TEXTURE2DARRAY => {
                let a = d.Anonymous.Texture2DArray;
                (T::TYPE_2D_ARRAY, a.MostDetailedMip, mips(a.MipLevels), a.FirstArraySlice, a.ArraySize)
            }
            D3D12_SRV_DIMENSION_TEXTURE2DMS => (T::TYPE_2D, 0, 1, 0, 1),
            D3D12_SRV_DIMENSION_TEXTURE2DMSARRAY => {
                let a = d.Anonymous.Texture2DMSArray;
                (T::TYPE_2D_ARRAY, 0, 1, a.FirstArraySlice, a.ArraySize)
            }
            D3D12_SRV_DIMENSION_TEXTURE3D => (T::TYPE_3D, d.Anonymous.Texture3D.MostDetailedMip, mips(d.Anonymous.Texture3D.MipLevels), 0, 1),
            D3D12_SRV_DIMENSION_TEXTURECUBE => (T::CUBE, d.Anonymous.TextureCube.MostDetailedMip, mips(d.Anonymous.TextureCube.MipLevels), 0, 6),
            D3D12_SRV_DIMENSION_TEXTURECUBEARRAY => {
                let a = d.Anonymous.TextureCubeArray;
                (T::CUBE_ARRAY, a.MostDetailedMip, mips(a.MipLevels), a.First2DArrayFace, a.NumCubes * 6)
            }
            _ => return all,
        }
    };
    let view_type = match (view_type, img.ty) {
        (T::TYPE_3D, t) if t != vk::ImageType::TYPE_3D => img.view_type(),
        (v, vk::ImageType::TYPE_3D) if v != T::TYPE_3D => T::TYPE_3D,
        (T::CUBE | T::CUBE_ARRAY, _) if img.layers < 6 => T::TYPE_2D_ARRAY,
        (v, _) => v,
    };
    // SAFETY: the union member the view dimension names.
    let plane = unsafe {
        match d.ViewDimension {
            D3D12_SRV_DIMENSION_TEXTURE2D => d.Anonymous.Texture2D.PlaneSlice,
            D3D12_SRV_DIMENSION_TEXTURE2DARRAY => d.Anonymous.Texture2DArray.PlaneSlice,
            _ => 0,
        }
    };
    let stencil = plane == 1 || STENCIL_VIEWS.contains(&d.Format.0);
    ViewKey { format, view_type, mip, mips: n, layer, layers: layers.max(1), depth_only: true, stencil }
}

fn uav_key(img: &CardImage, d: Option<&D3D12_UNORDERED_ACCESS_VIEW_DESC>) -> ViewKey {
    let all = ViewKey { format: vk::Format::UNDEFINED, view_type: img.view_type(), mip: 0, mips: 1, layer: 0, layers: img.layers, depth_only: false, stencil: false };
    let Some(d) = d else { return all };
    let format = if d.Format == DXGI_FORMAT_UNKNOWN { vk::Format::UNDEFINED } else { vk_format(d.Format.0 as u32) };
    use vk::ImageViewType as T;
    // SAFETY: the union member the view dimension names.
    let (view_type, mip, layer, layers) = unsafe {
        match d.ViewDimension {
            D3D12_UAV_DIMENSION_TEXTURE1D => (T::TYPE_1D, d.Anonymous.Texture1D.MipSlice, 0, 1),
            D3D12_UAV_DIMENSION_TEXTURE1DARRAY => {
                let a = d.Anonymous.Texture1DArray;
                (T::TYPE_1D_ARRAY, a.MipSlice, a.FirstArraySlice, a.ArraySize)
            }
            D3D12_UAV_DIMENSION_TEXTURE2D => (T::TYPE_2D, d.Anonymous.Texture2D.MipSlice, 0, 1),
            D3D12_UAV_DIMENSION_TEXTURE2DARRAY => {
                let a = d.Anonymous.Texture2DArray;
                (T::TYPE_2D_ARRAY, a.MipSlice, a.FirstArraySlice, a.ArraySize)
            }
            D3D12_UAV_DIMENSION_TEXTURE3D => (T::TYPE_3D, d.Anonymous.Texture3D.MipSlice, 0, 1),
            _ => return all,
        }
    };
    ViewKey { format, view_type, mip, mips: 1, layer, layers: layers.max(1), depth_only: false, stencil: false }
}

/// The T# slot of a texture view of `img`.
pub(crate) fn texture_slot(img: &CardImage, key: ViewKey, storage: bool) -> [u8; 32] {
    if storage && !img.storage {
        once!(warn, "lgx desc: a storage view of a texture made without storage; zero words");
        return NOTHING;
    }
    img.words(key, storage).unwrap_or(NOTHING)
}

pub(crate) fn srv_slot(img: &CardImage, d: Option<&D3D12_SHADER_RESOURCE_VIEW_DESC>) -> [u8; 32] {
    mapped(texture_slot(img, srv_key(img, d), false), d.map_or(DEFAULT_MAPPING, |d| d.Shader4ComponentMapping))
}

/// The T# `t` read through the title's component mapping: for each channel three bits, 0-3 a channel of the view, 4 zero,
/// 5 one. The T# has the same (word 3 bits 0-11: 0 zero, 1 one, 4-7 the texel's channels), and already holds what the
/// format and the view need (alpha-only, stencil in green); the mapping picks among those.
fn mapped(mut t: [u8; 32], mapping: u32) -> [u8; 32] {
    // (A mapping made by D3D12's macro has bit 12 set; without it the title left the field empty.)
    if mapping == DEFAULT_MAPPING || mapping & 1 << 12 == 0 || t == NOTHING {
        return t;
    }
    let w3 = lgx_vk::desc::dword(&t, 3);
    let of_view = |channel: u32| w3 >> (3 * channel) & 7;
    let select = (0..4).fold(0, |select, channel| {
        let to = match mapping >> (3 * channel) & 7 {
            from @ 0..=3 => of_view(from),
            4 => 0,
            5 => 1,
            _ => {
                once!(warn, mapping = format_args!("{mapping:#x}"), "lgx desc: a component mapping D3D12 does not have; the channel stays");
                of_view(channel)
            }
        };
        select | to << (3 * channel)
    });
    t[12..16].copy_from_slice(&(w3 & !0xFFF | select).to_le_bytes());
    t
}

/// The image an unordered access view of `img` is of, and the view's key: a depth texture's is one of its twins'.
pub(crate) fn uav_view<'a>(img: &'a CardImage, d: Option<&D3D12_UNORDERED_ACCESS_VIEW_DESC>) -> (&'a CardImage, ViewKey) {
    let Some(twins) = &img.twins else { return (img, uav_key(img, d)) };
    // SAFETY: the union member the view dimension names.
    let plane = d.map_or(0, |d| unsafe {
        match d.ViewDimension {
            D3D12_UAV_DIMENSION_TEXTURE2D => d.Anonymous.Texture2D.PlaneSlice,
            D3D12_UAV_DIMENSION_TEXTURE2DARRAY => d.Anonymous.Texture2DArray.PlaneSlice,
            _ => 0,
        }
    });
    let (twin, format) = twins.of_view(d.map_or(0, |d| d.Format.0 as u32), plane);
    (twin, ViewKey { format, ..uav_key(twin, d) })
}

pub(crate) fn uav_slot(img: &CardImage, d: Option<&D3D12_UNORDERED_ACCESS_VIEW_DESC>) -> [u8; 32] {
    let (img, key) = uav_view(img, d);
    texture_slot(img, key, true)
}

/// Device `CreateConstantBufferView(desc, handle)` (0x88): the card's V# of the range, 16-byte stride (the title
/// reads constant views with `idxen` loads, `VBatchVertexCxformEAlpha` c9f68342).
pub(crate) extern "system" fn create_cbv(_: This, desc: *const D3D12_CONSTANT_BUFFER_VIEW_DESC, handle: u64) {
    // SAFETY: the title's description, read during the call.
    let words = match unsafe { desc.as_ref() } {
        Some(d) if d.BufferLocation != 0 => v_slot(constant_view(d.BufferLocation, u64::from(d.SizeInBytes)).unwrap_or([0; 16])),
        _ => NOTHING,
    };
    write_slot(handle, words, "view");
}

/// The slot of a view of a ray-tracing structure. The programs take the address out of it and read the structure
/// themselves, so an empty slot is a read at address 0, which the card is lost to, and no null descriptor helps. The selected route supplies a native cell,
/// a software tree in title memory, or an empty tree for an unavailable view.
fn tree_slot(at: u64) -> [u8; 32] {
    let Some((va, bytes)) = crate::trees::view(at).or_else(|| {
        once!(info, "lgx desc: no tree for this view, using an empty tree");
        crate::pso::spirv::no_tree()
    }) else {
        return NOTHING;
    };
    v_slot(card_buffer(va, bytes, 0, BufferKind::Storage).unwrap_or([0; 16]))
}

/// Device `CreateShaderResourceView(resource, desc, handle)` (0x90).
pub(crate) extern "system" fn create_srv(_: This, resource: This, desc: *const D3D12_SHADER_RESOURCE_VIEW_DESC, handle: u64) {
    // SAFETY: the title's description, read during the call.
    let d = unsafe { desc.as_ref() }.copied();
    let words = if let Some(d) = d.filter(|d| d.ViewDimension == D3D12_SRV_DIMENSION_RAYTRACING_ACCELERATION_STRUCTURE) {
        // SAFETY: the member of a view of this kind.
        tree_slot(unsafe { d.Anonymous.RaytracingAccelerationStructure }.Location)
    } else if let Some((va, width)) = resource::buffer(resource) {
        match d {
            // SAFETY: the buffer member of a buffer view.
            Some(d) if d.ViewDimension == D3D12_SRV_DIMENSION_BUFFER => unsafe {
                let b = d.Anonymous.Buffer;
                let raw = b.Flags.contains(D3D12_BUFFER_SRV_FLAG_RAW);
                v_slot(buffer_view(va, width, b.FirstElement, b.NumElements, b.StructureByteStride, raw, d.Format, false))
            },
            _ => whole_buffer(va, width),
        }
    } else if let Some(w) = in_place(resource, d.map(|d| (d.Format.0 as u32, d.Shader4ComponentMapping)), false) {
        w
    } else if let Some(img) = resource::image(resource) {
        srv_slot(&img, d.as_ref())
    } else {
        NOTHING
    };
    write_slot(handle, words, "view");
}

/// A linear texture in title memory read where it is (`tex::image::linear_in_place`); `view` = (format, mapping).
fn in_place(resource: This, view: Option<(u32, u32)>, storage: bool) -> Option<[u8; 32]> {
    let (va, desc) = resource::texture_in_title_memory(resource)?;
    let (format, mapping) = view.unwrap_or((0, DEFAULT_MAPPING));
    (mapping == DEFAULT_MAPPING).then(|| crate::tex::image::linear_in_place(va, &desc, format, storage)).flatten()
}

/// Device `CreateUnorderedAccessView(resource, counter, desc, handle)` (0x98).
pub(crate) extern "system" fn create_uav(_: This, resource: This, counter: This, desc: *const D3D12_UNORDERED_ACCESS_VIEW_DESC, handle: u64) {
    if !counter.is_null() {
        once!(warn, "lgx desc: a UAV counter resource is not wired (U: the title's use)");
    }
    // SAFETY: the title's description, read during the call.
    let d = unsafe { desc.as_ref() }.copied();
    let words = if let Some((va, width)) = resource::buffer(resource) {
        match d {
            // SAFETY: the buffer member of a buffer view.
            Some(d) if d.ViewDimension == D3D12_UAV_DIMENSION_BUFFER => unsafe {
                let b = d.Anonymous.Buffer;
                let raw = b.Flags.contains(D3D12_BUFFER_UAV_FLAG_RAW);
                v_slot(buffer_view(va, width, b.FirstElement, b.NumElements, b.StructureByteStride, raw, d.Format, true))
            },
            _ => {
                crate::mem::apart::card_writes(va, width);
                whole_buffer(va, width)
            }
        }
    } else if let Some(w) = in_place(resource, d.map(|d| (d.Format.0 as u32, DEFAULT_MAPPING)), true) {
        w
    } else if let Some(img) = resource::image(resource) {
        uav_slot(&img, d.as_ref())
    } else {
        NOTHING
    };
    write_slot(handle, words, "view");
}

/// Device `CopyDescriptorsSimple(count, dst, src, kind)` (0xc0): the slots' bytes.
pub(crate) extern "system" fn copy_simple(_: This, count: u32, dst: u64, src: u64, kind: u32) {
    if dst == 0 || src == 0 || kind as usize >= STRIDES.len() {
        return;
    }
    move_slots(dst, src, u64::from(count), kind);
}

/// Device `CopyDescriptors(dst_ranges, dst_starts, dst_sizes, src_ranges, src_starts, src_sizes, kind)` (0xb8).
#[allow(clippy::too_many_arguments)]
pub(crate) extern "system" fn copy(
    _: This,
    dst_ranges: u32,
    dst_starts: *const u64,
    dst_sizes: *const u32,
    src_ranges: u32,
    src_starts: *const u64,
    src_sizes: *const u32,
    kind: u32,
) {
    let Some(&stride) = STRIDES.get(kind as usize) else { return };
    let stride = u64::from(stride);
    // SAFETY: the title's size arrays hold `*_ranges` entries.
    let size = |sizes: *const u32, i: u32| if sizes.is_null() { 1 } else { u64::from(unsafe { *sizes.add(i as usize) }) };
    let (mut di, mut d_off, mut si, mut s_off) = (0u32, 0u64, 0u32, 0u64);
    while di < dst_ranges && si < src_ranges {
        // SAFETY: the title's arrays of `*_ranges` entries.
        let (d0, s0) = unsafe { (*dst_starts.add(di as usize), *src_starts.add(si as usize)) };
        let (dn, sn) = (size(dst_sizes, di), size(src_sizes, si));
        let n = (dn - d_off).min(sn - s_off);
        if n > 0 && d0 != 0 && s0 != 0 {
            move_slots(d0 + d_off * stride, s0 + s_off * stride, n, kind);
        }
        d_off += n;
        s_off += n;
        if d_off >= dn {
            di += 1;
            d_off = 0;
        }
        if s_off >= sn {
            si += 1;
            s_off = 0;
        }
    }
}

#[cfg(test)]
mod mappings {
    use super::*;
    use crate::tex::on_card::{Card, Texture};

    /// D3D12's mapping of the four channels.
    fn mapping(c: [u32; 4]) -> u32 {
        c[0] | c[1] << 3 | c[2] << 6 | c[3] << 9 | 1 << 12
    }

    #[test]
    fn a_mapping_picks_among_the_views_channels() {
        // A T# of an alpha-only view: (0, 0, 0, red).
        let mut t = [0xA5; 32];
        t[12..16].copy_from_slice(&(0xBEEF_0000u32 | 4 << 9).to_le_bytes());
        let word = |t: [u8; 32]| lgx_vk::desc::dword(&t, 3);
        assert_eq!(mapping([0, 1, 2, 3]), DEFAULT_MAPPING);
        assert_eq!(mapped(t, DEFAULT_MAPPING), t);
        assert_eq!(mapped(t, 0), t, "a field left empty is no mapping");
        // Alpha everywhere; one in the last.
        let got = mapped(t, mapping([3, 3, 3, 5]));
        assert_eq!(word(got), 0xBEEF_0000 | 4 | 4 << 3 | 4 << 6 | 1 << 9);
        assert_eq!((&got[..12], &got[16..]), (&t[..12], &t[16..]), "nothing else changes");
        assert_eq!(mapped(NOTHING, mapping([3, 3, 3, 5])), NOTHING);
    }

    /// The same channels as the driver writes for a view made with the mapping.
    #[test]
    fn the_drivers_words_of_a_mapped_view_select_the_same() {
        let Some(card) = Card::get() else { return };
        use vk::ComponentSwizzle as S;
        let t = Texture::new(28, 0, [16, 16], 1);
        let img = t.image();
        let plain = srv_slot(&img, None);
        let of = [S::R, S::G, S::B, S::A, S::ZERO, S::ONE];
        for m in [[0, 0, 0, 5], [3, 2, 1, 0], [4, 4, 4, 0], [1, 5, 4, 3]] {
            let [r, g, b, a] = m.map(|c| of[c as usize]);
            let range = vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, level_count: 1, layer_count: 1, ..Default::default() };
            let ci = vk::ImageViewCreateInfo::default().image(img.image).view_type(vk::ImageViewType::TYPE_2D).format(img.format).components(vk::ComponentMapping { r, g, b, a }).subresource_range(range);
            // SAFETY: a view of a live image, destroyed below; nothing runs with it.
            let theirs = unsafe {
                let view = card.host.dev.raw.create_image_view(&ci, None).unwrap();
                let words = card.host.desc.image_of_view(view, false);
                card.host.dev.raw.destroy_image_view(view, None);
                words
            };
            let ours = mapped(plain, mapping(m));
            let select = |t: &[u8; 32]| lgx_vk::desc::dword(t, 3) & 0xFFF;
            assert_eq!(select(&ours), select(&theirs), "{m:?}");
            if ours != theirs {
                println!("{m:?}: other bits differ too: {ours:02x?} and the driver's {theirs:02x?}");
            }
        }
    }
}

#[cfg(test)]
mod kept_words {
    use super::*;
    use crate::tex::on_card::{Card, Texture, UNORDERED};

    /// The words kept with a view are the driver's, and the two uses of one view are not taken for each other.
    #[test]
    fn a_view_made_again_has_the_drivers_words() {
        let Some(card) = Card::get() else { return };
        let t = Texture::new(28, UNORDERED, [64, 64], 1);
        let img = t.image();
        let key = ViewKey { format: vk::Format::UNDEFINED, view_type: vk::ImageViewType::TYPE_2D, mip: 0, mips: 1, layer: 0, layers: 1, depth_only: true, stencil: false };
        for _ in 0..2 {
            for storage in [false, true] {
                let view = img.view(key).unwrap();
                assert_eq!(texture_slot(&img, key, storage), card.host.desc.image_of_view(view, storage), "storage {storage}");
            }
        }
        assert_eq!(img.words_kept(), 2);
    }
}

#[cfg(test)]
mod typed_views {
    use super::{buffer_element, bytes, typed_or_empty, words};
    use ash::vk::Format as F;
    use lgx_isa::typed::NO_RECORDS;

    /// A driver-shaped typed V#: `format` in GFX12 numbers, OOB_SELECT 1.
    fn texel(base: u32, stride: u32, format: u32) -> [u8; 16] {
        bytes([base, 0x45 | stride << 16, 64, 0xFAC | format << 12 | 1 << 28])
    }

    #[test]
    fn unsafe_views_are_empty() {
        let good = texel(0x1000, 4, 42);
        assert_eq!(typed_or_empty(good, 4), good);
        for (bad, bytes) in [(texel(0x1002, 4, 42), 4), (texel(0x1000, 4, 0), 4), (texel(0x1000, 4, 61), 16)] {
            assert_eq!(words(typed_or_empty(bad, bytes)), NO_RECORDS);
        }
    }

    /// GFX10 numbers its formats otherwise: 8_8_8_8, 32_32, 16_16_16_16 and 32_32_32_32 are 56 to 77.
    #[test]
    fn a_gfx10_cards_views_of_many_channels_stay() {
        for (format, bytes) in [(50, 4), (56, 4), (60, 4), (62, 8), (64, 8), (65, 8), (71, 8), (74, 12), (75, 16), (77, 16)] {
            let v = texel(0x1000, bytes, format);
            assert_eq!(typed_or_empty(v, bytes.into()), v, "{format}");
        }
    }

    #[test]
    fn image_formats_are_not_buffer_formats() {
        for f in [F::UNDEFINED, F::D32_SFLOAT, F::D32_SFLOAT_S8_UINT, F::R8G8B8A8_SRGB, F::E5B9G9R9_UFLOAT_PACK32, F::R5G6B5_UNORM_PACK16, F::BC1_RGBA_UNORM_BLOCK] {
            assert_eq!(buffer_element(f), None, "{f:?}");
        }
        assert_eq!(buffer_element(F::B10G11R11_UFLOAT_PACK32), Some(4));
        assert_eq!(buffer_element(F::R32G32B32_SFLOAT), Some(12));
    }
}
