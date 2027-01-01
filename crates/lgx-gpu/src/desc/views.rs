//! Render-target and depth views: a title RTV/DSV slot (128 bytes) holds the layer's record: the title
//! resource and the view it names (format, mip, slice). At a draw or clear the record gives the card image view
//! ([`target`]).

use ash::vk;
use windows::Win32::Graphics::Direct3D12::*;

use crate::obj::{This, resource};
use crate::rec::pass::{Pass, View, begin, card};
use crate::tex::image::{CardImage, ViewKey, full_barrier, is_depth, vk_format};

/// Record tags: `lRTV`, `lDSV`.
pub const RTV_TAG: u32 = u32::from_le_bytes(*b"lRTV");
pub const DSV_TAG: u32 = u32::from_le_bytes(*b"lDSV");

/// What a title RTV/DSV slot holds.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Record {
    pub tag: u32,
    /// The view's format as the title gave it (0: none given, the resource's own).
    pub format: u32,
    /// The title resource (identity).
    pub resource: u64,
    pub mip: u32,
    pub slice: u32,
    pub slices: u32,
    pub _pad: u32,
}
const _: () = assert!(size_of::<Record>() <= crate::obj::device::STRIDES[2] as usize);

/// A target ready to render into: the image and the view.
pub struct Target {
    pub image: std::sync::Arc<CardImage>,
    pub view: View,
    pub format: vk::Format,
    pub extent: vk::Extent2D,
    /// Slices of the view.
    pub layers: u32,
}

/// A colour clear's value in the words of a view of `format`: integers are converted, as D3D does.
fn clear_value(format: vk::Format, c: [f32; 4]) -> vk::ClearColorValue {
    let name = format!("{format:?}");
    if name.contains("UINT") {
        vk::ClearColorValue { uint32: c.map(|x| x as u32) }
    } else if name.contains("SINT") {
        vk::ClearColorValue { int32: c.map(|x| x as i32) }
    } else {
        vk::ClearColorValue { float32: c }
    }
}

/// A clear of what a target view names: its mip and slices, through its format.
#[derive(Clone, Copy)]
pub struct Clear {
    pub view: View,
    pub extent: vk::Extent2D,
    pub layers: u32,
    pub value: vk::ClearValue,
    /// The planes it clears (it may be none), and those the image has.
    pub planes: vk::ImageAspectFlags,
    pub of: vk::ImageAspectFlags,
}

impl Target {
    /// The clear of a colour target to `c`.
    pub fn colour_clear(&self, c: [f32; 4]) -> Option<Clear> {
        if is_depth(self.image.format) || self.image.desc.Flags.0 & D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET.0 == 0 {
            return None;
        }
        Some(self.clear(vk::ClearValue { color: clear_value(self.format, c) }, vk::ImageAspectFlags::COLOR, vk::ImageAspectFlags::COLOR))
    }

    /// The clear of depth (`flags` bit 0) and stencil (bit 1).
    pub fn depth_clear(&self, flags: u32, depth: f32, stencil: u8) -> Option<Clear> {
        use vk::ImageAspectFlags as A;
        if !is_depth(self.image.format) {
            return None;
        }
        let asked = |bit, plane| if flags & bit != 0 { plane } else { A::empty() };
        let of = self.image.aspect();
        let value = vk::ClearValue { depth_stencil: vk::ClearDepthStencilValue { depth, stencil: u32::from(stencil) } };
        Some(self.clear(value, (asked(1, A::DEPTH) | asked(2, A::STENCIL)) & of, of))
    }

    fn clear(&self, value: vk::ClearValue, planes: vk::ImageAspectFlags, of: vk::ImageAspectFlags) -> Clear {
        Clear { view: self.view, extent: self.extent, layers: self.layers, value, planes, of }
    }

    /// Records a clear of all of the colour target, in order with the work before and after it.
    pub fn clear_colour(&self, cb: vk::CommandBuffer, c: [f32; 4]) -> bool {
        self.colour_clear(c).is_some_and(|c| c.record(cb, None))
    }

    /// The same of depth (`flags` bit 0) and stencil (bit 1).
    pub fn clear_depth(&self, cb: vk::CommandBuffer, flags: u32, depth: f32, stencil: u8) -> bool {
        self.depth_clear(flags, depth, stencil).is_some_and(|c| c.record(cb, None))
    }
}

impl Clear {
    /// A pass of its view alone.
    pub(crate) fn pass(&self) -> Pass {
        let mut pass = Pass { extent: self.extent, layers: self.layers, ..Default::default() };
        if self.of.contains(vk::ImageAspectFlags::COLOR) {
            (pass.colour[0], pass.colours) = (self.view, 1);
        } else {
            (pass.depth, pass.stencil) = (self.view, self.of.contains(vk::ImageAspectFlags::STENCIL));
        }
        pass
    }

    /// Records it in a pass of its own, in no order with other work: of the whole view as the pass loads it, or of
    /// `parts` alone, the rest being kept.
    pub(crate) fn alone(&self, d: &ash::Device, cb: vk::CommandBuffer, parts: Option<&[vk::ClearRect]>) {
        begin(d, cb, &self.pass(), if parts.is_none() { std::slice::from_ref(self) } else { &[] });
        // SAFETY: a recording command buffer in the pass just begun; the parts are inside the view.
        unsafe {
            if let Some(parts) = parts {
                d.cmd_clear_attachments(cb, &[vk::ClearAttachment { aspect_mask: self.planes, color_attachment: 0, clear_value: self.value }], parts);
            }
            d.cmd_end_rendering(cb);
        }
        let what = if self.of.contains(vk::ImageAspectFlags::COLOR) { "clear colour (image)" } else { "clear depth (image)" };
        crate::rec::trail::note_other(cb, what, ash::vk::Handle::as_raw(self.view.image), 0);
    }

    /// Records it, whole or of `parts`, in order with the work before and after it. Outside a pass.
    pub fn record(&self, cb: vk::CommandBuffer, parts: Option<&[vk::ClearRect]>) -> bool {
        if self.planes.is_empty() || parts.is_some_and(<[_]>::is_empty) {
            return true;
        }
        let Some(d) = card() else { return false };
        // The title's barriers put a target into its layout before it is cleared, and take it out before it is read: what
        // is left to order is the clear among the draws on the same target.
        let order = || match crate::rec::pass::scoped() {
            true => crate::rec::pass::attachments_in_order(d, cb, &[(self.view.image, self.of)]),
            false => full_barrier(d, cb),
        };
        order();
        self.alone(d, cb, parts);
        order();
        true
    }
}

fn record(handle: usize) -> Option<Record> {
    if handle == 0 {
        return None;
    }
    // SAFETY: a title RTV/DSV handle is the address of a slot of one of its descriptor heaps (128 bytes).
    let r = unsafe { (handle as *const Record).read_unaligned() };
    (r.tag == RTV_TAG || r.tag == DSV_TAG).then_some(r)
}

/// The card target behind title RTV/DSV handle `handle`, if it has one.
pub fn target(handle: usize) -> Option<Target> {
    let r = record(handle)?;
    let image = resource::image(r.resource as usize as This)?;
    // A depth image has one view format, its own, whichever of its family the title names.
    let depth = is_depth(image.format);
    if depth != (r.tag == DSV_TAG) {
        crate::obj::once!(warn, format = image.desc.Format.0, flags = image.desc.Flags.0, view = r.format, "lgx: a target view of the other kind than its image (depth, colour); no target");
        return None;
    }
    // (So has one of alpha alone.)
    let format = if r.format == 0 || depth || image.format == crate::tex::image::CARD_A8 { image.format } else { vk_format(r.format) };
    let format = if format == vk::Format::UNDEFINED { image.format } else { format };
    let view_type = if image.ty == vk::ImageType::TYPE_3D || r.slices > 1 { vk::ImageViewType::TYPE_2D_ARRAY } else { vk::ImageViewType::TYPE_2D };
    let view = image.view(ViewKey { format, view_type, mip: r.mip, mips: 1, layer: r.slice, layers: r.slices.max(1), depth_only: false, stencil: false })?;
    let extent = vk::Extent2D { width: (image.extent.width >> r.mip).max(1), height: (image.extent.height >> r.mip).max(1) };
    let all = image.slices(view_type, r.mip.min(image.mips - 1));
    let layers = r.slices.clamp(1, all - r.slice.min(all - 1));
    let view = View { raw: view, image: image.image };
    Some(Target { image, view, format, extent, layers })
}

fn write(tag: u32, resource: This, desc: *const u8, handle: u64) {
    if handle == 0 {
        return;
    }
    let (format, mip, slice, slices) = view_target(tag == DSV_TAG, desc);
    let r = Record { tag, format, resource: resource as u64, mip, slice, slices, _pad: 0 };
    // SAFETY: the title's slot address (a slot of 128 bytes).
    unsafe { (handle as *mut Record).write_unaligned(r) };
}

/// (format, mip, first slice, slices) a target view names; none given, the resource's own format and mip 0.
fn view_target(depth: bool, desc: *const u8) -> (u32, u32, u32, u32) {
    if desc.is_null() {
        return (0, 0, 0, 1);
    }
    // SAFETY: a non-null description is the title's view description of its kind, read during the call; each arm
    // reads the union member its dimension names.
    unsafe {
        if depth {
            let d = &*desc.cast::<D3D12_DEPTH_STENCIL_VIEW_DESC>();
            let (mip, slice, n) = match d.ViewDimension {
                D3D12_DSV_DIMENSION_TEXTURE2D => (d.Anonymous.Texture2D.MipSlice, 0, 1),
                D3D12_DSV_DIMENSION_TEXTURE2DARRAY => {
                    let a = d.Anonymous.Texture2DArray;
                    (a.MipSlice, a.FirstArraySlice, a.ArraySize)
                }
                D3D12_DSV_DIMENSION_TEXTURE2DMSARRAY => (0, d.Anonymous.Texture2DMSArray.FirstArraySlice, d.Anonymous.Texture2DMSArray.ArraySize),
                _ => (0, 0, 1),
            };
            return (d.Format.0 as u32, mip, slice, n);
        }
        let d = &*desc.cast::<D3D12_RENDER_TARGET_VIEW_DESC>();
        let (mip, slice, n) = match d.ViewDimension {
            D3D12_RTV_DIMENSION_TEXTURE2D => (d.Anonymous.Texture2D.MipSlice, 0, 1),
            D3D12_RTV_DIMENSION_TEXTURE2DARRAY => {
                let a = d.Anonymous.Texture2DArray;
                (a.MipSlice, a.FirstArraySlice, a.ArraySize)
            }
            D3D12_RTV_DIMENSION_TEXTURE2DMSARRAY => (0, d.Anonymous.Texture2DMSArray.FirstArraySlice, d.Anonymous.Texture2DMSArray.ArraySize),
            D3D12_RTV_DIMENSION_TEXTURE3D => {
                let a = d.Anonymous.Texture3D;
                (a.MipSlice, a.FirstWSlice, a.WSize)
            }
            _ => (0, 0, 1),
        };
        (d.Format.0 as u32, mip, slice, n)
    }
}

/// Device `CreateRenderTargetView(resource, desc, handle)` (0xa0).
pub(crate) extern "system" fn create_rtv(_: This, resource: This, desc: *const D3D12_RENDER_TARGET_VIEW_DESC, handle: u64) {
    write(RTV_TAG, resource, desc.cast(), handle);
}

/// Device `CreateDepthStencilView(resource, desc, handle)` (0xa8).
pub(crate) extern "system" fn create_dsv(_: This, resource: This, desc: *const D3D12_DEPTH_STENCIL_VIEW_DESC, handle: u64) {
    write(DSV_TAG, resource, desc.cast(), handle);
}
