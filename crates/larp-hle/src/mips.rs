//! The mip layer the title's mip residency (`apps/larp/src/mips.rs`) calls: `larp_gpu::mips` (the beta2 layer), or,
//! under lgx with `LGX_STREAM` on, lgx's streamed-texture facade (`lgx_gpu::stream::facade`).
//!
//! Every type of `larp_gpu::mips` is re-exported unchanged, so the caller compiles as it is. Each function the
//! caller uses is wrapped: [`routes`] decides (both switches on), the facade's plain types are made from the title's
//! (its 14-word description is a `D3D12_RESOURCE_DESC` byte for byte), and with either switch off the beta2 function
//! is called exactly as before. Wrappers are thin and do not allocate.
//!
//! The title's CPU readers ([`cpu_image`], [`level_image`], [`memory_start`]) are served by the stream from the card.

pub use larp_gpu::mips::*;

use lgx_gpu::stream::churn;
use lgx_gpu::stream::facade::facade;
use lgx_gpu::stream::model::{Kind as StreamKind, Range as StreamRange};
use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DESC;

/// Whether the facade serves the calls: lgx is the render layer and `LGX_STREAM` is on.
pub(crate) const fn routes(lgx: bool, stream: bool) -> bool {
    lgx && stream
}

#[inline]
fn on() -> bool {
    routes(crate::lgx::on(), lgx_gpu::stream::enabled())
}

/// The title's 14 description words as the description they are.
fn resource_desc(words: &[u32; 14]) -> D3D12_RESOURCE_DESC {
    const _: () = assert!(size_of::<D3D12_RESOURCE_DESC>() == 56);
    // SAFETY: 56 bytes in the host description's layout (the console's description is the same record: dimension,
    // alignment, width, height, depth or slices, levels, format, samples, layout, flags).
    unsafe { words.as_ptr().cast::<D3D12_RESOURCE_DESC>().read_unaligned() }
}

/// The levels and slices a description holds (an unset chain is the full one).
fn levels_and_slices(d: &D3D12_RESOURCE_DESC) -> (u32, u32) {
    const TEXTURE_3D: i32 = 4;
    let three_d = d.Dimension.0 == TEXTURE_3D;
    let depth = u32::from(d.DepthOrArraySize.max(1));
    let levels = match u32::from(d.MipLevels) {
        0 => 32 - u32::try_from(d.Width).unwrap_or(u32::MAX).max(d.Height).max(if three_d { depth } else { 1 }).max(1).leading_zeros(),
        n => n,
    };
    (levels, if three_d { 1 } else { depth })
}

fn stream_range(kind: StreamKind, texinfo: usize, class: u64, desc: &[u32; 14], first: u32, size: u64, shifted: bool) -> (StreamRange, D3D12_RESOURCE_DESC) {
    let resource = resource_desc(desc);
    let (levels, slices) = levels_and_slices(&resource);
    (StreamRange { kind, texinfo, class, desc: *desc, first, size, levels, slices, shifted }, resource)
}

/// Hands out a handle for `range`.
#[inline]
pub fn hand_out(range: &Range) -> u64 {
    if !on() {
        return larp_gpu::mips::hand_out(range);
    }
    let kind = match range.kind {
        Kind::Whole => StreamKind::Whole,
        Kind::InPlace => StreamKind::InPlace,
    };
    let (r, resource) = stream_range(kind, range.texinfo, range.class, &range.desc, range.first, range.size, range.shifted);
    // A file with no path hash names nothing.
    let content = range.content.filter(|c| c.path != 0).map(|c| lgx_gpu::stream::kept::Content { path: c.path, index: c.index });
    let handle = facade().hand_out_named(&r, &resource, content);
    let whole_bytes = if kind == StreamKind::Whole { range.size } else { 0 };
    churn::handed_out(content.map(|c| (c.path, c.index)), handle, range.first, whole_bytes);
    handle
}

#[inline]
pub fn set_levels(handle: u64, first: u32) {
    if on() {
        churn::levels_set(handle, first);
        facade().set_levels(handle, first)
    } else {
        larp_gpu::mips::set_levels(handle, first)
    }
}

#[inline]
pub fn wants_reads(handle: u64) -> bool {
    if on() { facade().wants_reads(handle) } else { larp_gpu::mips::wants_reads(handle) }
}

#[inline]
pub fn not_read(len: u64) {
    if on() {
        facade().not_read(len)
    } else {
        larp_gpu::mips::not_read(len)
    }
}

#[inline]
pub fn read_into(handle: u64, offset: u64, len: u64) -> *mut u8 {
    if on() { facade().read_into(handle, offset, len) } else { larp_gpu::mips::read_into(handle, offset, len) }
}

#[inline]
pub fn issued(handle: u64) {
    if on() {
        facade().issued(handle)
    } else {
        larp_gpu::mips::issued(handle)
    }
}

#[inline]
pub fn reads_pending(handle: u64) -> bool {
    if on() { facade().reads_pending(handle) } else { larp_gpu::mips::reads_pending(handle) }
}

#[inline]
pub fn release(handle: u64) {
    if on() {
        churn::released(handle);
        facade().release(handle)
    } else {
        larp_gpu::mips::release(handle)
    }
}

#[inline]
pub fn is_loaded(handle: u64) -> bool {
    if on() { facade().is_loaded(handle) } else { larp_gpu::mips::is_loaded(handle) }
}

#[inline]
pub fn field_names(handle: u64, names: bool) {
    if on() {
        facade().field_names(handle, names)
    } else {
        larp_gpu::mips::field_names(handle, names)
    }
}

/// A level image of the stream, as the title's readers take it.
fn image(i: lgx_gpu::stream::readback::LevelImage) -> CpuImage {
    CpuImage { bytes: i.bytes, width: i.width, height: i.height, depth: i.depth, row_bytes: i.row_bytes, rows: i.rows }
}

/// Level 0 of a handle handed out for CPU reads (under the stream, read back from the card and kept per handle).
#[inline]
pub fn cpu_image(handle: u64) -> Option<CpuImage> {
    if on() { facade().cpu_image(handle).map(image) } else { larp_gpu::mips::cpu_image(handle) }
}

/// Title level `level` of `handle`, every slice (under the stream, read back from the card).
#[inline]
pub fn level_image(handle: u64, level: u32) -> Option<CpuImage> {
    if on() { facade().level_image(handle, level).map(image) } else { larp_gpu::mips::level_image(handle, level) }
}

/// The first `len` bytes of a loaded handle's memory as the title placed them.
#[inline]
pub fn memory_start(handle: u64, len: usize) -> Option<Vec<u8>> {
    if on() { facade().memory_start(handle, len as u64) } else { larp_gpu::mips::memory_start(handle, len) }
}

/// A handle for loaded texture `l`.
#[inline]
pub fn hand_out_loaded(l: &Loaded) -> u64 {
    if !on() {
        return larp_gpu::mips::hand_out_loaded(l);
    }
    let (r, resource) = stream_range(StreamKind::Loaded, l.texture, 0, &l.desc, 0, l.size, false);
    // SAFETY: the loaded texture's bytes are whole in title memory at `l.memory`, `l.size` of them (the contract of
    // `Loaded`), and nothing writes them until the title's resource is created.
    let bytes = unsafe { std::slice::from_raw_parts(l.memory as *const u8, l.size as usize) };
    facade().hand_out_loaded(&r, &resource, l.memory as u64, bytes)
}

/// The view the title's view writers make of a handle's texture: `(resource description, view description, slot)`,
/// the view description being the device's placed SRV description with the address (a handle) at dword 10.
///
/// # Safety
/// `resource` points at 14 words, `desc` at 16, both readable.
#[inline]
pub unsafe extern "system" fn view(resource: *const [u32; 14], desc: *const [u32; 16], slot: u64) {
    if !on() {
        // SAFETY: the caller's contract.
        return unsafe { larp_gpu::mips::view(resource, desc, slot) };
    }
    // SAFETY: the caller's contract; the view description's first 40 bytes are the host's SRV description.
    let (resource, desc) = unsafe { (resource.read_unaligned(), desc.read_unaligned()) };
    let address = u64::from(desc[10]) | u64::from(desc[11]) << 32;
    // SAFETY: as above; `D3D12_SHADER_RESOURCE_VIEW_DESC` is 40 bytes, within the 64 of the words.
    let want = unsafe { desc.as_ptr().cast::<windows::Win32::Graphics::Direct3D12::D3D12_SHADER_RESOURCE_VIEW_DESC>().read_unaligned() };
    if slot != 0 {
        lgx_gpu::stream::views::publish_view(&resource_desc(&resource), &want, address, slot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The wrappers go to the facade only with lgx and `LGX_STREAM` both on.
    #[test]
    fn a_wrapper_routes_to_the_facade_only_when_both_switches_are_on() {
        assert!(routes(true, true));
        assert!(!routes(true, false), "lgx without the stream is the beta2 layer as before");
        assert!(!routes(false, true), "the stream is lgx's");
        assert!(!routes(false, false));
    }

    #[test]
    fn the_titles_words_are_a_description_and_give_levels_and_slices() {
        // dimension 3 (2D), alignment, width 256, height 128, 6 slices, 0 levels (unset), format 98.
        let mut words = [0u32; 14];
        words[0] = 3;
        words[4] = 256;
        words[6] = 128;
        words[7] = 6;
        words[8] = 98;
        words[9] = 1;
        let d = resource_desc(&words);
        assert_eq!((d.Dimension.0, d.Width, d.Height, d.DepthOrArraySize, d.MipLevels, d.Format.0), (3, 256, 128, 6, 0, 98));
        assert_eq!(d.SampleDesc.Count, 1);
        assert_eq!(levels_and_slices(&d), (9, 6), "an unset chain is the full one: 256 wide is 9 levels");
        words[7] = 6 | 5 << 16;
        assert_eq!(levels_and_slices(&resource_desc(&words)), (5, 6));
        words[0] = 4;
        assert_eq!(levels_and_slices(&resource_desc(&words)).1, 1, "a volume has one slice");
    }
}
