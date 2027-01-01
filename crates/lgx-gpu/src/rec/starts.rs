//! Lives of the textures that share memory in the title's render-target pool ([`crate::mem::target_pool`]).
//!
//! The title starts a texture's life with a barrier from the layout UNDEFINED, and has taken every other one that has a
//! page in common with it to UNDEFINED before (0x144DBF3C0), often in the same call. With DISCARD it wants no contents;
//! without, it clears the texture itself right after. At a start the card
//! 1. waits for everything before, by the barrier of the call (whoever had the memory may be in any earlier list),
//! 2. takes the texture from UNDEFINED to GENERAL, which sets up its compression anew: what is in memory was another's,
//! 3. writes zeros where something may read texels that nothing wrote in this life.
//!
//! Depth is zeroed by a pass that clears as it loads: depth images need not be made for copies into them.

use std::sync::Arc;

use ash::vk;
use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DESC;

use super::barrier::{DISCARD, LAYOUT_UNDEFINED, Texture, unordered};
use super::pass::View;
use super::state::ListState;
use crate::desc::views::{Clear, target};
use crate::mem::target_pool::check::{self, Event};
use crate::obj::This;
use crate::tex::CardImage;
use crate::tex::image::{ViewKey, is_depth};
use crate::tex::twins::Part;

/// A life that starts.
pub(super) struct Start {
    img: Arc<CardImage>,
    part: Part,
    zero: bool,
}

/// What a title barrier is to a texture that shares memory.
pub(super) enum Life {
    Starts(Start),
    Ends(Arc<CardImage>),
    GoesOn(Arc<CardImage>),
}

impl Life {
    /// For the checker, where it is on.
    pub(super) fn event(&self) -> Option<Event> {
        check::on().then(|| match self {
            Life::Starts(s) => Event::Start(check::id(&s.img)),
            Life::Ends(img) => Event::End(check::id(img)),
            Life::GoesOn(img) => Event::Use(check::id(img), "in a barrier"),
        })
    }
}

/// Layouts something writes in: a target, unordered access, depth, a copy or a resolve into it, and the direct queue's
/// of these.
fn written(layout: u32) -> bool {
    matches!(layout, 2 | 3 | 4 | 8 | 10 | 20 | 23)
}

/// Whether programs that write such a texture leave texels out that others then read: pictures of some size with
/// several channels. The D3D12 layer zeroes the same (reflections and the like show another texture's picture without).
fn programs_leave_gaps(d: &D3D12_RESOURCE_DESC) -> bool {
    d.Dimension.0 == 3 && d.Width >= 256 && d.Height >= 128 && matches!(d.Format.0, 1 | 2 | 9 | 10 | 11 | 23 | 24 | 26 | 27 | 28 | 29 | 87 | 90 | 91)
}

/// Whether the life `t` starts for `img` has to start with zeros. What the title clears itself comes without DISCARD.
fn zeroes(t: &Texture, img: &CardImage) -> bool {
    t.flags & DISCARD != 0 && (is_depth(img.format) || img.discard_zeroes() || !written(t.layout_after) || unordered(t.layout_after) && programs_leave_gaps(&img.desc))
}

/// What barrier `t` is, if to a texture that shares memory. The texture has its memory from here on.
pub(super) fn of(t: &Texture) -> Option<Life> {
    if !crate::mem::target_pool::shared() {
        return None;
    }
    let img = crate::obj::resource::image(t.resource as This).filter(|i| i.shares_memory())?;
    Some(match (t.layout_before, t.layout_after) {
        (_, LAYOUT_UNDEFINED) => Life::Ends(img),
        (LAYOUT_UNDEFINED, _) => {
            let part = Part::of_range(&img, t.range);
            let zero = zeroes(t, &img);
            Life::Starts(Start { img, part, zero })
        }
        _ => Life::GoesOn(img),
    })
}

/// The aspects of `img` in `planes`.
fn aspects(img: &CardImage, planes: &std::ops::Range<u32>) -> vk::ImageAspectFlags {
    use vk::ImageAspectFlags as A;
    if !is_depth(img.format) {
        return if planes.contains(&0) { A::COLOR } else { A::empty() };
    }
    let of = |plane, aspect| if planes.contains(&plane) { aspect } else { A::empty() };
    (of(0, A::DEPTH) | of(1, A::STENCIL)) & img.aspect()
}

/// What the starts take out of UNDEFINED: each part once, with the planes all of its barriers name. Depth and stencil go
/// together or not at all, as one of them may be alive.
fn parts(starts: &[Start]) -> Vec<(vk::Image, vk::ImageSubresourceRange)> {
    let mut all: Vec<(&Start, vk::ImageAspectFlags)> = Vec::new();
    for s in starts.iter().filter(|s| !s.part.mips.is_empty() && !s.part.layers.is_empty()) {
        let planes = aspects(&s.img, &s.part.planes);
        match all.iter_mut().find(|(o, _)| Arc::ptr_eq(&o.img, &s.img) && (&o.part.mips, &o.part.layers) == (&s.part.mips, &s.part.layers)) {
            Some((_, has)) => *has |= planes,
            None => all.push((s, planes)),
        }
    }
    all.retain(|(s, planes)| {
        let whole = *planes == s.img.aspect();
        if !whole {
            crate::obj::once!(warn, format = s.img.desc.Format.0, ?planes, "lgx: one plane of a texture in shared memory starts a life alone");
        }
        whole
    });
    all.into_iter().map(|(s, planes)| (s.img.image, range(&s.part, planes))).collect()
}

/// The images that start, if all of each does: a barrier can name such an image as a whole. `None`: a part of one may
/// still be in no layout.
pub(super) fn whole(starts: &[Start]) -> Option<Vec<(vk::Image, vk::ImageAspectFlags)>> {
    let parts = parts(starts);
    let one = |s: &Start| {
        let all = Part { mips: 0..s.img.mips, layers: 0..s.img.layers, planes: s.part.planes.clone() };
        let named = (s.img.image, range(&all, s.img.aspect()));
        parts.iter().any(|(image, r)| *image == named.0 && same(r, &named.1)).then_some((s.img.image, s.img.aspect()))
    };
    starts.iter().map(one).collect()
}

fn same(a: &vk::ImageSubresourceRange, b: &vk::ImageSubresourceRange) -> bool {
    let of = |r: &vk::ImageSubresourceRange| (r.aspect_mask, r.base_mip_level, r.level_count, r.base_array_layer, r.layer_count);
    of(a) == of(b)
}

fn range(part: &Part, aspect_mask: vk::ImageAspectFlags) -> vk::ImageSubresourceRange {
    vk::ImageSubresourceRange {
        aspect_mask,
        base_mip_level: part.mips.start,
        level_count: part.mips.len() as u32,
        base_array_layer: part.layers.start,
        layer_count: part.layers.len() as u32,
    }
}

/// Records the starts outside a pass, behind a barrier for everything before. The caller has one after.
pub(super) fn record(d: &ash::Device, cb: vk::CommandBuffer, starts: &[Start]) {
    if starts.is_empty() {
        return;
    }
    lgx_vk::submit::parts_anew(d, cb, &parts(starts));
    for s in starts.iter().filter(|s| s.zero && !s.part.layers.is_empty()) {
        if is_depth(s.img.format) {
            zero_depth(d, cb, s);
        } else {
            s.img.discard(cb, &s.part);
        }
    }
}

/// Zeros the depth and stencil that start, a pass for each mip.
fn zero_depth(d: &ash::Device, cb: vk::CommandBuffer, s: &Start) {
    let (img, planes) = (&s.img, aspects(&s.img, &s.part.planes));
    if planes.is_empty() {
        return;
    }
    let layers = s.part.layers.len() as u32;
    let view_type = if layers > 1 { vk::ImageViewType::TYPE_2D_ARRAY } else { vk::ImageViewType::TYPE_2D };
    for mip in s.part.mips.clone() {
        let key = ViewKey { format: img.format, view_type, mip, mips: 1, layer: s.part.layers.start, layers, depth_only: false, stencil: false };
        let Some(raw) = img.view(key) else { continue };
        let extent = vk::Extent2D { width: (img.extent.width >> mip).max(1), height: (img.extent.height >> mip).max(1) };
        let value = vk::ClearValue { depth_stencil: vk::ClearDepthStencilValue::default() };
        Clear { view: View { raw, image: img.image }, extent, layers, value, planes, of: img.aspect() }.alone(d, cb, None);
    }
}

/// Notes for the checker what the list does with `img`.
pub(super) fn used(s: &mut ListState, img: Option<&CardImage>, how: &'static str) {
    let Some(img) = img.filter(|i| check::on() && i.shares_memory()) else { return };
    let e = Event::Use(check::id(img), how);
    // (Every draw says its targets: once from one barrier to the next.)
    if !s.lives.iter().rev().take_while(|e| matches!(e, Event::Use(..))).any(|o| *o == e) {
        s.lives.push(e);
    }
}

/// The same of the list's targets.
pub(super) fn targets(s: &mut ListState) {
    if !check::on() {
        return;
    }
    let (rts, n, dsv) = (s.rts, usize::from(s.n_rt), s.dsv);
    for h in rts.into_iter().take(n).chain([dsv]) {
        let t = target(h);
        used(s, t.as_ref().map(|t| &*t.image), "drawn to");
    }
}

/// The checker's events of one barrier call. The targets are looked up again after it.
pub(super) fn tell(s: &mut ListState, mut events: Vec<Event>) {
    if check::on() {
        events.sort_by_key(Event::turn);
        s.lives.extend(events);
        s.bound = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_starts_with_zeros() {
        use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::DXGI_FORMAT};
        let of = |format, width, height| D3D12_RESOURCE_DESC { Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D, Format: DXGI_FORMAT(format), Width: width, Height: height, ..Default::default() };
        assert!(programs_leave_gaps(&of(26, 960, 540)));
        assert!(!programs_leave_gaps(&of(26, 128, 128)) && !programs_leave_gaps(&of(42, 960, 540)));
        assert!([2, 3, 4, 8, 10, 20, 23].into_iter().all(written) && ![1, 5, 6, 7].into_iter().any(written));
    }
}
