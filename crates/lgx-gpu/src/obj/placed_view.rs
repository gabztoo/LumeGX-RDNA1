//! Placed views (device 0x230 SRV, 0x238 UAV): a view by resource description and title address (the address at byte
//! 0x28 of the view description), no resource object. Buffers: the card V# at the address. Textures: the card image
//! of the texture at that address, made there at the first view.

use windows::Win32::Graphics::Direct3D12::*;

use crate::desc::create::{buffer_view, NOTHING, srv_slot, uav_slot, v_slot};
use crate::obj::{This, once};

const ADDRESS_AT: usize = 0x28;

fn write(handle: u64, words: Option<[u8; 32]>) {
    crate::desc::create::write_slot(handle, words.unwrap_or(NOTHING), "placed view");
}

fn address<T>(d: *const T) -> u64 {
    // SAFETY: the title's view description is at least 0x30 bytes in this form.
    unsafe { d.cast::<u8>().add(ADDRESS_AT).cast::<u64>().read_unaligned() }
}

/// D3D12's default view component mapping (r, g, b, a): only views with it are read in place.
pub(crate) const DEFAULT_MAPPING: u32 = 0x1688;

/// Device 0x230 `(resource_desc, srv_desc, handle)`.
pub(crate) extern "system" fn create_srv(_: This, r: *const D3D12_RESOURCE_DESC, d: *const D3D12_SHADER_RESOURCE_VIEW_DESC, handle: u64) {
    // SAFETY: the title's descriptions, read during the call.
    let (res, view) = unsafe { (r.as_ref(), d.as_ref()) };
    // A view at a handle (bit 62 of the address word) is the stream's: the words of the handle's shown texture, or a
    // placeholder. Off unless LGX_STREAM.
    if let (Some(r), Some(x)) = (res, view)
        && crate::stream::enabled()
        && crate::stream::handles::is_handle(address(d))
    {
        if handle != 0 {
            crate::stream::views::publish_view(r, x, address(d), handle);
        }
        return;
    }
    let words = match (res, view) {
        (Some(r), Some(x)) if r.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER && x.ViewDimension == D3D12_SRV_DIMENSION_BUFFER => {
            // SAFETY: the buffer member of a buffer view.
            let b = unsafe { x.Anonymous.Buffer };
            let raw = b.Flags.contains(D3D12_BUFFER_SRV_FLAG_RAW);
            Some(v_slot(buffer_view(address(d), r.Width, b.FirstElement, b.NumElements, b.StructureByteStride, raw, x.Format, false)))
        }
        (Some(r), Some(x)) if r.Dimension != D3D12_RESOURCE_DIMENSION_BUFFER => {
            let w = (x.Shader4ComponentMapping == DEFAULT_MAPPING)
                .then(|| crate::tex::image::linear_in_place(address(d), r, x.Format.0 as u32, false))
                .flatten()
                .or_else(|| super::resource::image_for_view(address(d), r).map(|img| {
                    super::resource::view_written(handle);
                    srv_slot(&img, Some(x))
                }));
            if w.is_none() {
                once!(warn, "lgx: a placed SRV (device 0x230) with no card image: null slot");
            }
            w
        }
        _ => None,
    };
    write(handle, words);
}

/// Device 0x238 `(resource_desc, uav_desc, handle)`.
pub(crate) extern "system" fn create_uav(_: This, r: *const D3D12_RESOURCE_DESC, d: *const D3D12_UNORDERED_ACCESS_VIEW_DESC, handle: u64) {
    // SAFETY: the title's descriptions, read during the call.
    let words = match unsafe { (r.as_ref(), d.as_ref()) } {
        (Some(r), Some(x)) if r.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER && x.ViewDimension == D3D12_UAV_DIMENSION_BUFFER => {
            // SAFETY: the buffer member of a buffer view.
            let b = unsafe { x.Anonymous.Buffer };
            let raw = b.Flags.contains(D3D12_BUFFER_UAV_FLAG_RAW);
            Some(v_slot(buffer_view(address(d), r.Width, b.FirstElement, b.NumElements, b.StructureByteStride, raw, x.Format, true)))
        }
        (Some(r), Some(x)) if r.Dimension != D3D12_RESOURCE_DIMENSION_BUFFER => {
            let w = crate::tex::image::linear_in_place(address(d), r, x.Format.0 as u32, true)
                .or_else(|| super::resource::image_for_view(address(d), r).map(|img| {
                    super::resource::view_written(handle);
                    // (A title texture described just so: its own barriers name it.)
                    if img.held.load(std::sync::atomic::Ordering::Acquire) || img.desc != *r {
                        crate::rec::named::loose(&img);
                    }
                    uav_slot(&img, Some(x))
                }));
            if w.is_none() {
                once!(warn, "lgx: a placed UAV (device 0x238) with no card image: null slot");
            }
            w
        }
        _ => None,
    };
    write(handle, words);
}
