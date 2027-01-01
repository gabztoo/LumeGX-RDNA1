//! The lamps' level for the screen probes (part of the lighting set): the title's light list, taken where its
//! program writes it, bound to our pass (t13 or t15), and the pass's source with the shader part
//! (`screenprobes_lamps.hlsli`) put in. The records and colours of the lamps are taken
//! from the first program that binds them ([`super::LAMPS`]); the G-buffer's colour is the loop's break's ([`super::ALBEDO`]).
//!
//! The lamps count unshadowed. The title's lamp shadow masks were read here once: its mask programs run after the
//! probes in a frame, so what was read was the frame before's, and the title places other targets over the masks'
//! memory before the next frame's probes run. It read what those had left.

use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::{Held, Views, lamp_term, texture};
use crate::host::HostList;

/// `CS_PrescalarizeLightLoop`: its t1+4 is the light list, a tile of 8 x 8 pixels by [`LIST_WORDS`] words (a range,
/// then a bit a lamp record).
const LIST: &str = "11eeb27c";
const LIST_WORDS: u16 = 13;
/// Frames a list stays good for: a program a setting has turned off leaves its last words behind.
const FRESH: u64 = 2;

/// The shader's bits of the hygiene constant (`HY_LAMP_*`).
const HY_TERM: u32 = 1 << 16;
pub(super) const HY_ALBEDO: u32 = 1 << 17;
const HY_VOLUME: u32 = 1 << 19;

/// The last seen, and the frame it was seen in.
static LIST_SEEN: Mutex<Option<(Held, u64)>> = Mutex::new(None);

/// Whether the light list (its width and height) is of a view of `width` x `height` pixels: the title sizes it for
/// the frame it renders, at any render scale.
fn covers((w, h): (u32, u32), width: u32, height: u32) -> bool {
    w >= width / 8 && h >= height / 8
}

/// The program that binds the list, for the tests that stand for it.
#[cfg(test)]
pub(super) const fn tests_list() -> &'static str {
    LIST
}

/// Whether the views of a dispatch of `hash` are wanted.
pub(super) fn watched(hash: &str) -> bool {
    lamp_term() && touches(hash)
}
pub(super) fn touches(hash: &str) -> bool {
    hash.starts_with(LIST)
}

/// The light list a dispatch binds, kept weakly; true where `hash` is its program.
pub(super) fn noted(hash: &str, views: &Views) -> bool {
    if !hash.starts_with(LIST) {
        return false;
    }
    let found = texture(views, 1, 4).filter(|(_, t)| {
        // SAFETY: a live resource.
        let d = unsafe { t.texture.GetDesc() };
        matches!(d.Format, DXGI_FORMAT_R32_UINT | DXGI_FORMAT_R32_TYPELESS) && d.DepthOrArraySize >= LIST_WORDS
    });
    let mut kept = LIST_SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if kept.is_none() && found.is_some() {
        tracing::info!(hash, "screen probes: the lamps' light list found (the set's lamps' level)");
    }
    *kept = found.map(|(_, t)| (Held::of(&t), crate::frame::current()));
    true
}

/// What the level binds this frame.
pub(super) struct Inputs {
    pub(super) bits: u32,
    list: Arc<crate::resource::HostTexture>,
}

/// What a slot holds, if it was seen in one of the last [`FRESH`] frames.
fn fresh(slot: &Mutex<Option<(Held, u64)>>) -> Option<Arc<crate::resource::HostTexture>> {
    let kept = slot.lock().unwrap_or_else(|e| e.into_inner());
    kept.as_ref().filter(|(_, at)| crate::frame::current().saturating_sub(*at) <= FRESH)?.0.copy.upgrade()
}

/// Whether the light list's memory is shared with other textures (for the log).
pub(super) fn list_pooled() -> bool {
    fresh(&LIST_SEEN).is_some_and(|l| crate::poolheap::pooled(&l.texture))
}

/// The level's inputs for a view of `width` x `height`, if its light list was seen.
pub(super) fn inputs(width: u32, height: u32) -> Option<Inputs> {
    let list = fresh(&LIST_SEEN)?;
    // SAFETY: a live resource.
    let d = unsafe { list.texture.GetDesc() };
    let size = (d.Width as u32, d.Height);
    if !covers(size, width, height) {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(width, height, list = ?size, "screen probes: the lamps' light list is not of this view; without it")
        });
        return None;
    }
    let volume = d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D;
    let bits = HY_TERM | if volume { HY_VOLUME } else { 0 };
    Some(Inputs { bits, list })
}

fn view(dimension: D3D12_SRV_DIMENSION, layers: u32) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    let mut v = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R32_UINT,
        ViewDimension: dimension,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        ..Default::default()
    };
    v.Anonymous = match dimension {
        D3D12_SRV_DIMENSION_TEXTURE2DARRAY => D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2DArray: D3D12_TEX2D_ARRAY_SRV { MostDetailedMip: 0, MipLevels: 1, FirstArraySlice: 0, ArraySize: layers, PlaneSlice: 0, ResourceMinLODClamp: 0.0 },
        },
        D3D12_SRV_DIMENSION_TEXTURE3D => D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture3D: D3D12_TEX3D_SRV { MostDetailedMip: 0, MipLevels: 1, ResourceMinLODClamp: 0.0 },
        },
        _ => D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, PlaneSlice: 0, ResourceMinLODClamp: 0.0 },
        },
    };
    v
}

/// Null views in the table's slots 10..12 (t13 the list as an array, t14 nothing, t15 the list as a volume).
pub(super) fn null_views(device: &ID3D12Device, a: D3D12_CPU_DESCRIPTOR_HANDLE, b: D3D12_CPU_DESCRIPTOR_HANDLE, c: D3D12_CPU_DESCRIPTOR_HANDLE) {
    // SAFETY: slots of our heap; null views.
    unsafe {
        device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&view(D3D12_SRV_DIMENSION_TEXTURE2DARRAY, 1)), a);
        device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&view(D3D12_SRV_DIMENSION_TEXTURE2D, 1)), b);
        device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&view(D3D12_SRV_DIMENSION_TEXTURE3D, 1)), c);
    }
}

/// The view of the light list in its slot of the table, `a` or `c` (t13 or t15), and the texture held by the list.
pub(super) fn bind(
    list: &HostList,
    device: &ID3D12Device,
    i: &Inputs,
    a: D3D12_CPU_DESCRIPTOR_HANDLE,
    c: D3D12_CPU_DESCRIPTOR_HANDLE,
) {
    let copy = &i.list;
    crate::list::reads_kept(list, copy);
    // SAFETY: live resources the list keeps; slots of our heap.
    unsafe {
        let d = copy.texture.GetDesc();
        if i.bits & HY_VOLUME != 0 {
            device.CreateShaderResourceView(&copy.texture, Some(&view(D3D12_SRV_DIMENSION_TEXTURE3D, 1)), c);
        } else {
            device.CreateShaderResourceView(&copy.texture, Some(&view(D3D12_SRV_DIMENSION_TEXTURE2DARRAY, u32::from(d.DepthOrArraySize))), a);
        }
        list.keep(&copy.texture);
    }
}

/// The pass's source with the lamps' part in place of its include line (the runtime's compiler is given no
/// include handler).
pub(super) fn included(source: &str) -> String {
    source.replace("#include \"screenprobes_lamps.hlsli\"", include_str!("../screenprobes_lamps.hlsli"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lists_of_every_render_size_are_taken() {
        for (w, h) in [(432, 240), (736, 416), (848, 480), (1280, 720), (1920, 1072), (1920, 1080), (1920, 1088), (2560, 1440), (3840, 2160)] {
            let tiles: (u32, u32) = (u32::div_ceil(w, 8), u32::div_ceil(h, 8));
            assert!(covers(tiles, w, h), "{w} x {h}");
            // Left from a smaller render size: not this view's.
            assert!(!covers((tiles.0 / 2, tiles.1 / 2), w, h));
        }
    }

    /// The title's lamp shadow masks are written after our pass and their memory is another target's before the
    /// next frame's: no program of theirs is watched, and the pass has no view of them.
    #[test]
    fn the_shadow_masks_are_not_read() {
        for hash in ["5cf00dc39042edaf", "208e39fafbdf639d", "bc76c37f9fa3672b", "b53dd5baea7ac7da", "12b0005a30bc18a9", "47608b6c13152cd1", "2889c21328c69e58"] {
            assert!(!watched(hash) && !noted(hash, &[]), "{hash}");
        }
        assert!(!included("#include \"screenprobes_lamps.hlsli\"").contains("register(t14)"));
    }
}
