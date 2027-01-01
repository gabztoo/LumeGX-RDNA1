//! Depth textures that programs write (`larp-gpu`'s model, its colour twins): the title writes the material classes, the
//! cached shadows and an upscaled depth by compute into depth textures (flags depth and unordered access both), and
//! the card stores to no depth format. Each plane of such a texture has a colour image beside it, its twin, of the same
//! size, mips, slices and texel bits: R16 for 16-bit depth, R32 for 32-bit, R8 for stencil. The title's unordered
//! access views are the twins' ([`Twins::of_view`]); every other view, target and clear is the depth image's.
//!
//! **When each side is copied:** at the title's own layout changes. Its unordered access to a texture lies between a
//! barrier into the UNORDERED_ACCESS layout and one out of it (every such texture of a captured frame), and no other
//! use of the texture is allowed in between. So into that layout the depth image's planes are copied to the twins (a
//! program may read through its view, or write part of the texture), and out of it the twins are copied back, ahead
//! of whatever the barrier lets loose. Copied at each dispatch instead, the same would be done many times over; and
//! copied only at reads, each of the draw, view and clear paths would have to know of the twins. From or to UNDEFINED
//! nothing is held, and nothing is copied.
//!
//! The copies are image copies between a depth plane and a colour image of the same bits (VK_KHR_maintenance8). Into a
//! depth image that is kept compressed they are draws ([`super::depth_draw`]).

use std::ops::Range;
use std::sync::Arc;

use ash::vk;
use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DESC, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::image::CardImage;
use crate::counters::{Counter, bump};
use crate::obj::once;

const R32_FLOAT: i32 = 41;
const R16_UNORM: i32 = 56;
const R8_UINT: i32 = 62;

pub struct Twins {
    pub depth: Arc<CardImage>,
    pub stencil: Option<Arc<CardImage>>,
}

/// The part of a texture a barrier names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub mips: Range<u32>,
    pub layers: Range<u32>,
    pub planes: Range<u32>,
}

impl Part {
    /// Subresource `index` of `img` (`u32::MAX`: all of it).
    pub fn of_index(img: &CardImage, index: u32) -> Part {
        let planes = if img.aspect().contains(vk::ImageAspectFlags::STENCIL) { 2 } else { 1 };
        if index == u32::MAX {
            return Part { mips: 0..img.mips, layers: 0..img.layers, planes: 0..planes };
        }
        let one = |v: u32| v..v + 1;
        Part { mips: one(index % img.mips), layers: one(index / img.mips % img.layers), planes: one(index / (img.mips * img.layers)) }
    }

    /// A `D3D12_BARRIER_SUBRESOURCE_RANGE` of `img`: first mip (with no mips: a subresource index), mips, first slice,
    /// slices, first plane, planes.
    pub fn of_range(img: &CardImage, r: [u32; 6]) -> Part {
        if r[1] == 0 {
            return Self::of_index(img, r[0]);
        }
        let to = |first: u32, n: u32, all: u32| first.min(all)..first.saturating_add(n.max(1)).min(all);
        Part { mips: to(r[0], r[1], img.mips), layers: to(r[2], r[3], img.layers), planes: to(r[4], r[5], 2) }
    }
}

impl Twins {
    /// The twins of a depth texture `desc` of card format `format`. None (said once): its unordered access views stay
    /// empty.
    pub fn new(desc: &D3D12_RESOURCE_DESC, format: vk::Format) -> Option<Twins> {
        let copies = crate::host::vk().is_some_and(|h| h.dev.caps.plane_copies);
        if !copies || desc.SampleDesc.Count > 1 {
            once!(warn, samples = desc.SampleDesc.Count, copies, "lgx tex: a depth texture programs write has no twin: the card cannot copy to it");
            return None;
        }
        let make = |f: i32| {
            let d = D3D12_RESOURCE_DESC { Format: DXGI_FORMAT(f), Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, ..*desc };
            CardImage::new(&d).map_err(|e| once!(warn, error = %e, "lgx tex: a depth texture programs write has no twin")).ok()
        };
        let narrow = matches!(format, vk::Format::D16_UNORM | vk::Format::D16_UNORM_S8_UINT);
        let depth = make(if narrow { R16_UNORM } else { R32_FLOAT })?;
        let stencil = if lgx_vk::pipeline::has_stencil(format) { Some(make(R8_UINT)?) } else { None };
        Some(Twins { depth, stencil })
    }

    /// The twin an unordered access view of `format` (DXGI) and `plane` is of, and the format to view it in
    /// (UNDEFINED: its own): the stencil's for plane 1 or an 8-bit format, else the depth's, in the view's format
    /// where that has the twin's texel size and in the twin's own for none, typeless and depth formats.
    pub fn of_view(&self, format: u32, plane: u32) -> (&Arc<CardImage>, vk::Format) {
        use vk::Format as F;
        if let Some(s) = self.stencil.as_ref().filter(|_| plane == 1 || matches!(format, 22 | 47 | 120 | 60..=64)) {
            return (s, F::UNDEFINED);
        }
        let given = super::image::vk_format(format);
        let same = match self.depth.format {
            F::R16_UNORM => matches!(given, F::R16_UINT | F::R16_SINT | F::R16_SNORM) || format == 54,
            _ => matches!(given, F::R32_UINT | F::R32_SINT),
        };
        (&self.depth, if same { given } else { F::UNDEFINED })
    }

    /// Records the copies of `part` of `img`, whose twins these are: into the twins, or back. The caller has a barrier
    /// before them and one after. True: they were draws, and the command buffer's drawing state is gone.
    pub fn copy(&self, cb: vk::CommandBuffer, img: &CardImage, part: &Part, into: bool) -> bool {
        let Some(host) = crate::host::vk() else { return false };
        if !into && img.kept {
            self.draw(cb, img, part);
            bump(Counter::TwinsOut);
            crate::rec::trail::note_other(cb, "twin drawn to depth (image)", ash::vk::Handle::as_raw(img.image), 0);
            return true;
        }
        for (plane, aspect, twin) in [(0, vk::ImageAspectFlags::DEPTH, Some(&self.depth)), (1, vk::ImageAspectFlags::STENCIL, self.stencil.as_ref())] {
            let Some(twin) = twin.filter(|_| part.planes.contains(&plane) && !part.layers.is_empty()) else { continue };
            let regions: Vec<_> = part
                .mips
                .clone()
                .map(|mip| {
                    let of = |aspect_mask| vk::ImageSubresourceLayers { aspect_mask, mip_level: mip, base_array_layer: part.layers.start, layer_count: part.layers.len() as u32 };
                    let (depth, colour) = (of(aspect), of(vk::ImageAspectFlags::COLOR));
                    let extent = vk::Extent3D { width: (img.extent.width >> mip).max(1), height: (img.extent.height >> mip).max(1), depth: 1 };
                    let (src, dst) = if into { (depth, colour) } else { (colour, depth) };
                    vk::ImageCopy { src_subresource: src, dst_subresource: dst, extent, ..Default::default() }
                })
                .collect();
            if regions.is_empty() {
                continue;
            }
            let (src, dst) = if into { (img.image, twin.image) } else { (twin.image, img.image) };
            // SAFETY: a recording command buffer, outside a pass; both images are live, in GENERAL and of one shape.
            unsafe { host.dev.raw.cmd_copy_image(cb, src, vk::ImageLayout::GENERAL, dst, vk::ImageLayout::GENERAL, &regions) };
        }
        bump(if into { Counter::TwinsIn } else { Counter::TwinsOut });
        crate::rec::trail::note_other(cb, if into { "depth to twin (image)" } else { "twin to depth (image)" }, ash::vk::Handle::as_raw(img.image), 0);
        false
    }

    /// The copies back into a depth image that is not to be copied into.
    fn draw(&self, cb: vk::CommandBuffer, img: &CardImage, part: &Part) {
        use super::depth_draw::{From, Piece, record, source};
        for (mip, layer) in part.mips.clone().flat_map(|m| part.layers.clone().map(move |l| (m, l))) {
            let size = [img.extent.width, img.extent.height].map(|v| (v >> mip).max(1));
            let mut pieces = Vec::with_capacity(2);
            for (stencil, twin) in [(false, Some(&self.depth)), (true, self.stencil.as_ref())] {
                let Some(twin) = twin.filter(|_| part.planes.contains(&u32::from(stencil))) else { continue };
                match source(twin, mip, layer, img.format, stencil) {
                    Some(view) => pieces.push(Piece { stencil, at: [0; 2], size, from: From::Image(view, [0; 2]) }),
                    None => once!(warn, format = ?twin.format, "lgx tex: a twin that cannot be read; its depth texture stays as it was"),
                }
            }
            if !pieces.is_empty() && !record(cb, img, mip, layer, &pieces) {
                once!(warn, format = ?img.format, "lgx tex: a twin was not drawn into its depth texture, which stays as it was");
            }
        }
    }
}
