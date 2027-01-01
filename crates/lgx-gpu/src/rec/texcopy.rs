//! Texture copies (`LGX_COPY_TEXTURES`): whole textures, parts of them, and parts to and from rows of texels in title
//! memory. The images are card images in the GENERAL layout, the rows are the title's buffers where they lie. A
//! captured frame of the title has eleven copies of whole textures (three of the G-buffer, for the weathering drawn
//! over it, and eight of the shallow water's) and three from rows (the hair's tables).

use std::sync::{Arc, OnceLock};

use ash::vk;

use super::copy::{Box3, Location};
use super::pass::{scoped, work};
use super::scope::Place;
use super::state::ListState;
use crate::counters::{Counter, bump};
use crate::host::Host;
use crate::obj::{This, resource};
use crate::tex::CardImage;
use crate::tex::depth_draw::{self, From, Piece};
use crate::tex::image::is_depth;
use crate::tex::twins::Part;

pub const COPY_TEXTURES: &str = "LGX_COPY_TEXTURES";

pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(COPY_TEXTURES))
}

type Copied = Result<(), &'static str>;

/// One mip, slice and plane of a card image.
struct Sub {
    img: Arc<CardImage>,
    mip: u32,
    layer: u32,
    aspect: vk::ImageAspectFlags,
    /// Bytes of its element (texel or 4x4 block), and the texels along one's side.
    element: u32,
    block: u32,
}

/// Rows of texels in title memory.
struct Rows {
    va: u64,
    /// Bytes from `va` to the end of the title's buffer.
    room: u64,
    size: [u32; 3],
    pitch: u32,
    /// Bytes of a texel, where they are a texture's own rows ([`in_place`]).
    element: Option<u32>,
}

enum Side {
    Image(Sub),
    Rows(Rows),
}

fn image_of(this: This) -> Result<Arc<CardImage>, &'static str> {
    let img = resource::image(this).ok_or("a copy of a texture without a card image")?;
    if img.is_read_in_place() {
        return Err("a copy of a texture that is read where it lies in title memory");
    }
    Ok(img)
}

/// The aspect of plane `plane` of `img`, and its element.
fn plane(img: &CardImage, plane: u32) -> Result<(vk::ImageAspectFlags, u32, u32), &'static str> {
    use vk::ImageAspectFlags as A;
    if is_depth(img.format) {
        let narrow = matches!(img.format, vk::Format::D16_UNORM | vk::Format::D16_UNORM_S8_UINT);
        return match plane {
            0 => Ok((A::DEPTH, if narrow { 2 } else { 4 }, 1)),
            1 if img.aspect().contains(A::STENCIL) => Ok((A::STENCIL, 1, 1)),
            _ => Err("a copy of a plane the texture does not have"),
        };
    }
    let (element, block) = crate::tex::image::element(&img.desc).ok_or("a copy of a texture of a format without an element size")?;
    Ok((A::COLOR, element, block))
}

impl Sub {
    fn of(img: Arc<CardImage>, index: u32) -> Result<Sub, &'static str> {
        let p = Part::of_index(&img, index);
        let (aspect, element, block) = plane(&img, p.planes.start)?;
        Ok(Sub { mip: p.mips.start, layer: p.layers.start, img, aspect, element, block })
    }

    fn size(&self) -> [u32; 3] {
        let e = self.img.extent;
        [e.width, e.height, e.depth].map(|v| (v >> self.mip).max(1))
    }

    fn layers(&self) -> vk::ImageSubresourceLayers {
        vk::ImageSubresourceLayers { aspect_mask: self.aspect, mip_level: self.mip, base_array_layer: self.layer, layer_count: 1 }
    }
}

/// The rows of a linear texture whose views read it where it lies in title memory: what is copied has to land there.
fn in_place(this: This) -> Option<Rows> {
    let img = resource::image(this).filter(|i| i.is_read_in_place())?;
    let va = crate::tex::image::address_of(this)?;
    let console = crate::tex::image::console_layout(&img.desc)?;
    let l = &console.planes.first()?.layout;
    Some(Rows { va, room: console.size, size: [img.extent.width, img.extent.height, 1], pitch: l.mips.first()?.pitch * l.desc.element_bytes, element: Some(l.desc.element_bytes) })
}

impl Side {
    fn of(l: &Location) -> Result<Side, &'static str> {
        if l.ty == 0 {
            if let Some(rows) = in_place(l.resource) {
                return Ok(Side::Rows(rows));
            }
            return Ok(Side::Image(Sub::of(image_of(l.resource)?, l.offset as u32)?));
        }
        let (va, len) = resource::buffer(l.resource).ok_or("a copy with rows that are in no buffer of ours")?;
        let room = len.checked_sub(l.offset).ok_or("a copy with rows past their buffer")?;
        Ok(Side::Rows(Rows { va: va + l.offset, room, size: [l.width, l.height, l.depth.max(1)], pitch: l.row_pitch, element: crate::tex::image::texel_bytes(l.format) }))
    }

    fn size(&self) -> [u32; 3] {
        match self {
            Side::Image(s) => s.size(),
            Side::Rows(r) => r.size,
        }
    }
}

fn offset(at: [u32; 3]) -> vk::Offset3D {
    vk::Offset3D { x: at[0] as i32, y: at[1] as i32, z: at[2] as i32 }
}

fn extent([width, height, depth]: [u32; 3]) -> vk::Extent3D {
    vk::Extent3D { width, height, depth }
}

/// What of `size` texels from `from` in a side of `whole` texels there is, or `None` for nothing.
fn inside(size: [u32; 3], from: [u32; 3], whole: [u32; 3]) -> Option<[u32; 3]> {
    let n: [u32; 3] = std::array::from_fn(|i| size[i].min(whole[i].saturating_sub(from[i])));
    n.iter().all(|&v| v > 0).then_some(n)
}

/// What of `n` texels of a side of `blocks.0` texels a block fits from `at` on in a side of `blocks.1` and `whole` texels.
fn fitting(n: [u32; 3], blocks: (u32, u32), at: [u32; 3], whole: [u32; 3]) -> Option<[u32; 3]> {
    if blocks.0 == blocks.1 {
        return inside(n, at, whole);
    }
    let block = |i: usize| if i < 2 { blocks } else { (1, 1) };
    let n: [u32; 3] = std::array::from_fn(|i| n[i].min(whole[i].saturating_sub(at[i]).div_ceil(block(i).1) * block(i).0));
    n.iter().all(|&v| v > 0).then_some(n)
}

/// Orders the copies recorded so far before this one. Other work on the textures is kept apart by the title's barriers
/// into and out of the copy layouts; without scoped barriers everything is, here too. (With narrow barriers a copy waits
/// only for those that share a place with it: [`super::scope`].)
fn order(host: &Host, cb: vk::CommandBuffer) {
    use vk::{AccessFlags2 as A, PipelineStageFlags2 as S};
    if scoped() {
        lgx_vk::submit::barrier(&host.dev.raw, cb, S::ALL_TRANSFER, A::TRANSFER_WRITE, S::ALL_TRANSFER, A::TRANSFER_READ | A::TRANSFER_WRITE);
    } else {
        crate::tex::image::full_barrier(&host.dev.raw, cb);
    }
}

/// Where a copy that touches `places` is recorded: outside a pass, in order after the copies before.
fn begin(s: &mut ListState, places: [Place; 2]) -> Result<(&'static Host, vk::CommandBuffer), &'static str> {
    let host = crate::host::vk().ok_or("no host device")?;
    let narrow = s.drawing.narrow;
    let cb = if narrow { s.outside_to_copy(&places, false) } else { s.outside_for(work::COPIES) };
    let cb = cb.ok_or("no command buffer")?;
    s.close_records();
    if !narrow {
        order(host, cb);
    }
    Ok((host, cb))
}

fn done(s: &mut ListState, host: &Host, cb: vk::CommandBuffer, what: &'static str, src: u64, dst: u64) {
    if !scoped() && !s.drawing.narrow {
        order(host, cb);
    }
    crate::rec::trail::note_other(cb, what, src, dst);
    s.stats.calls += 1;
    s.stats.copies += 1;
    s.stats.host_calls += 1;
    s.work = true;
}

/// Draws the pieces for each mip and slice into `to`, which cannot be copied into. (The title copies into no
/// depth texture in any captured frame: the first is said, all are counted, and each waits for everything.)
fn drawn(s: &mut ListState, to: &CardImage, parts: &[(u32, u32, Vec<Piece>)], src: u64) -> Copied {
    let host = crate::host::vk().ok_or("no host device")?;
    crate::obj::once!(info, format = ?to.format, width = to.extent.width, height = to.extent.height, flags = to.desc.Flags.0, "lgx: a copy into a depth texture that is kept compressed; such copies are drawn");
    let cb = s.outside().ok_or("no command buffer")?;
    s.close_records();
    let d = &host.dev.raw;
    crate::tex::image::full_barrier(d, cb);
    let done = parts.iter().all(|(mip, layer, pieces)| depth_draw::record(cb, to, *mip, *layer, pieces));
    crate::tex::image::full_barrier(d, cb);
    s.all_in_order();
    s.drew_outside();
    crate::rec::trail::note_other(cb, "copy drawn into a depth texture (source, image)", src, ash::vk::Handle::as_raw(to.image));
    bump(Counter::DepthCopiesDrawn);
    s.stats.calls += 1;
    s.stats.copies += 1;
    s.stats.host_barriers += 2;
    s.stats.host_calls += 3;
    s.work = true;
    if done { Ok(()) } else { Err("a copy into a depth texture that could not be drawn") }
}

const UNREAD: &str = "a copy into a depth texture from one that cannot be read as such";

/// `CopyResource` of a texture: every mip, slice and plane.
pub(super) fn whole(s: &mut ListState, dst: This, src: This) -> Copied {
    let (to, from) = (image_of(dst)?, image_of(src)?);
    if to.ty != from.ty || to.extent != from.extent || to.layers != from.layers || to.desc.SampleDesc.Count != from.desc.SampleDesc.Count {
        return Err("a copy between textures of different shapes");
    }
    super::starts::used(s, Some(&from), "copied from");
    super::starts::used(s, Some(&to), "copied to");
    let mut regions = Vec::new();
    for p in 0..2 {
        let (Ok(a), Ok(b)) = (plane(&from, p), plane(&to, p)) else { continue };
        // (A colour image has one plane, whichever is asked for.)
        if p == 1 && (a.0 != vk::ImageAspectFlags::STENCIL || b.0 != a.0) {
            continue;
        }
        if (a.1, a.2) != (b.1, b.2) {
            return Err("a copy between textures of different texel sizes");
        }
        for mip in 0..to.mips.min(from.mips) {
            let of = |aspect_mask| vk::ImageSubresourceLayers { aspect_mask, mip_level: mip, base_array_layer: 0, layer_count: to.layers };
            let e = to.extent;
            regions.push(vk::ImageCopy { src_subresource: of(a.0), dst_subresource: of(b.0), extent: extent([e.width, e.height, e.depth].map(|v| (v >> mip).max(1))), ..Default::default() });
        }
    }
    if regions.is_empty() {
        return Err("a copy of a texture with no plane the other has");
    }
    if to.kept {
        let mut parts = Vec::new();
        for (mip, layer) in (0..to.mips.min(from.mips)).flat_map(|m| (0..to.layers).map(move |l| (m, l))) {
            let mut pieces = Vec::new();
            for r in regions.iter().filter(|r| r.dst_subresource.mip_level == mip) {
                let stencil = r.dst_subresource.aspect_mask == vk::ImageAspectFlags::STENCIL;
                let view = depth_draw::source(&from, mip, layer, to.format, stencil).ok_or(UNREAD)?;
                pieces.push(Piece { stencil, at: [0; 2], size: [r.extent.width, r.extent.height], from: From::Image(view, [0; 2]) });
            }
            parts.push((mip, layer, pieces));
        }
        drawn(s, &to, &parts, ash::vk::Handle::as_raw(from.image))?;
        if let (Some(host), Some(cb)) = (crate::host::vk(), s.recording()) {
            super::home::copied(&host.dev.raw, cb, dst);
        }
        return Ok(());
    }
    let (host, cb) = begin(s, [Place::image(from.image, from.aspect(), false), Place::image(to.image, to.aspect(), true)])?;
    // SAFETY: a recording command buffer outside a pass; two live images in GENERAL, of one shape and texel size.
    unsafe { host.dev.raw.cmd_copy_image(cb, from.image, vk::ImageLayout::GENERAL, to.image, vk::ImageLayout::GENERAL, &regions) };
    done(s, host, cb, "copy texture (images)", ash::vk::Handle::as_raw(from.image), ash::vk::Handle::as_raw(to.image));
    super::home::copied(&host.dev.raw, cb, dst);
    Ok(())
}

/// `CopyTextureRegion`: `bx` of `src`, or all of it, to `at` in `dst`.
pub(super) fn region(s: &mut ListState, dst: &Location, at: [u32; 3], src: &Location, bx: Option<&Box3>) -> Copied {
    let (to, from) = (Side::of(dst)?, Side::of(src)?);
    let (start, size) = match bx {
        Some(b) => ([b.left, b.top, b.front], [b.right.saturating_sub(b.left), b.bottom.saturating_sub(b.top), b.back.saturating_sub(b.front)]),
        None => ([0; 3], from.size()),
    };
    // (Of a small mip of blocks the title's rows hold whole blocks, the image the texels it has. Between texels and
    // blocks, which is how the title fills the textures it compresses on the card, one is as many as the other.)
    let blocks = match (&to, &from) {
        (Side::Image(t), Side::Image(f)) => (f.block, t.block),
        _ => (1, 1),
    };
    let Some(size) = inside(size, start, from.size()).and_then(|n| fitting(n, blocks, at, to.size())) else {
        s.stats.calls += 1;
        return Ok(());
    };
    let into_image = matches!(to, Side::Image(_));
    for (side, how) in [(&from, "copied from"), (&to, "copied to")] {
        if let Side::Image(i) = side {
            super::starts::used(s, Some(&i.img), how);
        }
    }
    match (&to, &from) {
        (Side::Image(t), Side::Image(f)) => {
            if t.element != f.element {
                crate::obj::once!(warn, from = f.img.desc.Format.0, to = t.img.desc.Format.0, "lgx: a copy between textures of different texel sizes");
                return Err("a copy between textures of different texel sizes");
            }
            if t.img.kept {
                let stencil = t.aspect == vk::ImageAspectFlags::STENCIL;
                // (Planes of one image are read as they are; the other plane of a depth image has no such texels.)
                let same = !is_depth(f.img.format) || f.aspect == t.aspect;
                let view = same.then(|| depth_draw::source(&f.img, f.mip, f.layer, t.img.format, stencil)).flatten().ok_or(UNREAD)?;
                let piece = Piece { stencil, at: [at[0], at[1]], size: [size[0], size[1]], from: From::Image(view, [start[0], start[1]]) };
                drawn(s, &t.img, &[(t.mip, t.layer, vec![piece])], ash::vk::Handle::as_raw(f.img.image))?;
                if let (Some(host), Some(cb)) = (crate::host::vk(), s.recording()) {
                    super::home::copied(&host.dev.raw, cb, dst.resource);
                }
                return Ok(());
            }
            let region = vk::ImageCopy { src_subresource: f.layers(), src_offset: offset(start), dst_subresource: t.layers(), dst_offset: offset(at), extent: extent(size) };
            let (host, cb) = begin(s, [Place::image(f.img.image, f.img.aspect(), false), Place::image(t.img.image, t.img.aspect(), true)])?;
            // SAFETY: as in `whole`; the region is inside both.
            unsafe { host.dev.raw.cmd_copy_image(cb, f.img.image, vk::ImageLayout::GENERAL, t.img.image, vk::ImageLayout::GENERAL, &[region]) };
            done(s, host, cb, "copy texture part (images)", ash::vk::Handle::as_raw(f.img.image), ash::vk::Handle::as_raw(t.img.image));
        }
        (Side::Image(t), Side::Rows(r)) => with_rows(s, t, at, r, start, size, true)?,
        (Side::Rows(r), Side::Image(f)) => with_rows(s, f, start, r, at, size, false)?,
        (Side::Rows(t), Side::Rows(f)) => between_rows(s, t, at, f, start, size)?,
    }
    if into_image && let (Some(host), Some(cb)) = (crate::host::vk(), s.recording()) {
        super::home::copied(&host.dev.raw, cb, dst.resource);
    }
    Ok(())
}

/// Copies `[mip, slice]` of `texture` into the `room` bytes of title memory at `va`, its rows `pitch` bytes apart, for the CPU
/// to read; the rows copied.
pub(super) fn to_rows(s: &mut ListState, texture: This, [mip, layer]: [u32; 2], va: u64, room: u64, pitch: u32) -> Result<u32, &'static str> {
    let img = image_of(texture)?;
    if mip >= img.mips || layer >= img.layers {
        return Err("a copy of a part the texture does not have");
    }
    let (aspect, element, block) = plane(&img, 0)?;
    let sub = Sub { mip, layer, img, aspect, element, block };
    super::starts::used(s, Some(&sub.img), "copied from");
    // (The title's barriers here are those of a copy of memory: what drew the texture is waited for by ours.)
    let (host, cb) = (crate::host::vk().ok_or("no host device")?, s.outside().ok_or("no command buffer")?);
    s.close_records();
    crate::tex::image::full_barrier(&host.dev.raw, cb);
    s.all_in_order();
    let size = sub.size();
    with_rows(s, &sub, [0; 3], &Rows { va, room, size, pitch, element: None }, [0; 3], size, false)?;
    let (host, cb) = (crate::host::vk().ok_or("no host device")?, s.recording().ok_or("no command buffer")?);
    use vk::{AccessFlags2 as A, PipelineStageFlags2 as S};
    lgx_vk::submit::barrier(&host.dev.raw, cb, S::ALL_TRANSFER, A::TRANSFER_WRITE, S::HOST, A::HOST_READ);
    Ok(size[1].div_ceil(block))
}

/// Bytes from the first of the rows to the texel `from`, and from there to the end of the last row copied.
fn span(r: &Rows, element: u32, block: u32, from: [u32; 3], size: [u32; 3]) -> (u64, u64) {
    let (row, rows) = (u64::from(r.pitch), u64::from(r.size[1].div_ceil(block)));
    let slice = row * rows;
    let at = u64::from(from[2]) * slice + u64::from(from[1] / block) * row + u64::from(from[0] / block) * u64::from(element);
    let len = u64::from(size[2] - 1) * slice + u64::from(size[1].div_ceil(block) - 1) * row + u64::from(size[0].div_ceil(block)) * u64::from(element);
    (at, len)
}

/// Copies `size` texels between `at` in image part `sub` and `from` in rows `r`.
fn with_rows(s: &mut ListState, sub: &Sub, at: [u32; 3], r: &Rows, from: [u32; 3], size: [u32; 3], into_image: bool) -> Copied {
    if r.pitch == 0 || r.pitch % sub.element != 0 {
        return Err("a copy with rows that are no whole number of texels apart");
    }
    let (skip, len) = span(r, sub.element, sub.block, from, size);
    if skip + len > r.room {
        return Err("a copy with rows past their buffer");
    }
    let host = crate::host::vk().ok_or("no host device")?;
    let (buffer, offset_in, room) = host.memory.buffer_at(r.va + skip).ok_or("a copy with rows the card has no view of")?;
    if room < len {
        return Err("a copy with rows across two of the card's views");
    }
    // (Depth and stencil copies want four bytes whatever the texel.)
    let align = if sub.aspect == vk::ImageAspectFlags::COLOR { u64::from(sub.element) } else { 4 };
    if offset_in % align != 0 {
        return Err("a copy with rows not aligned to their texel");
    }
    if into_image && sub.img.kept {
        let stencil = sub.aspect == vk::ImageAspectFlags::STENCIL;
        let piece = Piece { stencil, at: [at[0], at[1]], size: [size[0], size[1]], from: From::Rows(r.va + skip, r.pitch) };
        return drawn(s, &sub.img, &[(sub.mip, sub.layer, vec![piece])], r.va + skip);
    }
    let region = vk::BufferImageCopy {
        buffer_offset: offset_in,
        buffer_row_length: r.pitch / sub.element * sub.block,
        buffer_image_height: r.size[1].next_multiple_of(sub.block),
        image_subresource: sub.layers(),
        image_offset: offset(at),
        image_extent: extent(size),
    };
    let image = sub.img.image;
    let (host, cb) = begin(s, [Place::image(image, sub.img.aspect(), into_image), Place::bytes(r.va + skip, len, !into_image)])?;
    // SAFETY: a recording command buffer outside a pass; the image is live and in GENERAL, the region inside it and
    // inside the buffer.
    unsafe {
        if into_image {
            host.dev.raw.cmd_copy_buffer_to_image(cb, buffer, image, vk::ImageLayout::GENERAL, &[region]);
        } else {
            host.dev.raw.cmd_copy_image_to_buffer(cb, image, vk::ImageLayout::GENERAL, buffer, &[region]);
        }
    }
    done(s, host, cb, if into_image { "copy rows to texture (address, image)" } else { "copy texture to rows (address, image)" }, r.va + skip, ash::vk::Handle::as_raw(image));
    Ok(())
}

/// Copies `size` texels from `start` in rows `from` to `at` in rows `to`: into a texture read where it lies, or out of one.
fn between_rows(s: &mut ListState, to: &Rows, at: [u32; 3], from: &Rows, start: [u32; 3], size: [u32; 3]) -> Copied {
    let element = match (to.element, from.element) {
        (Some(a), Some(b)) if a == b => a,
        _ => return Err("a copy between rows of different texel sizes"),
    };
    let ((t, t_len), (f, f_len)) = (span(to, element, 1, at, size), span(from, element, 1, start, size));
    if t + t_len > to.room || f + f_len > from.room {
        return Err("a copy with rows past their buffer");
    }
    let host = crate::host::vk().ok_or("no host device")?;
    let place = |va: u64, len: u64| host.memory.buffer_at(va).ok_or("a copy with rows the card has no view of").and_then(|b| if b.2 < len { Err("a copy with rows across two of the card's views") } else { Ok(b) });
    let ((dst, d_at, _), (src, s_at, _)) = (place(to.va + t, t_len)?, place(from.va + f, f_len)?);
    let row = |r: &Rows, z: u32, y: u32| u64::from(r.pitch) * (u64::from(z) * u64::from(r.size[1]) + u64::from(y));
    let regions: Vec<_> = (0..size[2])
        .flat_map(|z| (0..size[1]).map(move |y| (z, y)))
        .map(|(z, y)| vk::BufferCopy { src_offset: s_at + row(from, z, y), dst_offset: d_at + row(to, z, y), size: u64::from(size[0]) * u64::from(element) })
        .collect();
    let (host, cb) = begin(s, [Place::bytes(from.va + f, f_len, false), Place::bytes(to.va + t, t_len, true)])?;
    // SAFETY: a recording command buffer outside a pass; every row is inside its buffer, and the title's two sides are apart.
    unsafe { host.dev.raw.cmd_copy_buffer(cb, src, dst, &regions) };
    done(s, host, cb, "copy rows to a texture in place (addresses)", from.va + f, to.va + t);
    Ok(())
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D12::*;

    use super::*;
    use crate::tex::on_card::{Card, Texture};

    #[test]
    fn rows_reach_where_their_texels_are() {
        let r = Rows { va: 0, room: 0, size: [64, 8, 2], pitch: 256, element: None };
        assert_eq!(span(&r, 4, 1, [0; 3], [64, 8, 1]), (0, 7 * 256 + 256));
        assert_eq!(span(&r, 4, 1, [3, 2, 1], [4, 2, 1]), (2048 + 512 + 12, 256 + 16));
        // blocks of 4x4 texels: two rows of them a slice
        assert_eq!(span(&r, 16, 4, [4, 4, 0], [8, 3, 2]), (256 + 16, 512 + 32));
        assert_eq!(inside([8, 8, 1], [0; 3], [2, 2, 1]), Some([2, 2, 1]), "a small mip of blocks");
        assert_eq!(inside([8, 8, 1], [2, 0, 0], [2, 2, 1]), None);
        // 16 by 8 texels fill 64 by 32 texels of blocks; of a mip of 6 by 6 they fill two blocks each way
        assert_eq!(fitting([16, 8, 1], (1, 4), [0; 3], [64, 32, 1]), Some([16, 8, 1]));
        assert_eq!(fitting([16, 8, 1], (1, 4), [0; 3], [6, 6, 1]), Some([2, 2, 1]));
        assert_eq!(fitting([64, 32, 1], (4, 1), [8, 0, 0], [16, 8, 1]), Some([32, 32, 1]));
    }

    fn at_index(t: &Texture, index: u64) -> Location {
        Location { resource: t.this, ty: 0, _pad: 0, offset: index, format: 0, width: 0, height: 0, depth: 0, row_pitch: 0, _pad2: 0 }
    }

    /// Rows into a texture, that texture whole into a second, a part of that into a third's slice, and that back into
    /// rows: every texel is where it should be, and what no copy names is as it was. Colour and depth.
    #[test]
    fn texels_go_from_rows_through_textures_and_back() {
        let Some(card) = Card::get() else { return };
        const W: u32 = 32;
        const PITCH: u32 = 256;
        const ALL: u64 = 1 << 20;
        crate::mem::title().reserve_g().unwrap();
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: ALL,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let mut buffer: This = std::ptr::null();
        assert_eq!(resource::create_committed(std::ptr::null(), &heap, 0, &desc, 0, std::ptr::null(), &crate::obj::IID_UNKNOWN, &mut buffer), 0);
        let (base, _) = resource::buffer(buffer).unwrap();
        crate::mem::title().flush_remaps();
        let word = |x: u32, y: u32| 0x3F00_0000 | y << 12 | x << 4;
        let back = u64::from(PITCH * W) * 4;
        // (a colour texture; a depth texture, whose bits a copy keeps too)
        for (made, flags) in [(41, 1), (39, 2)] {
            // SAFETY: committed title memory of this test.
            let words = unsafe { std::slice::from_raw_parts_mut(base as *mut u32, ALL as usize / 4) };
            words.fill(0x3E00_0000);
            for (y, x) in (0..W).flat_map(|y| (0..W).map(move |x| (y, x))) {
                words[(y * PITCH / 4 + x) as usize] = word(x, y);
            }
            let (a, b, c) = (Texture::new(made, flags, [W, W], 1), Texture::new(made, flags, [W, W], 1), Texture::new(made, flags, [W, W], 3));
            let rows = |offset: u64| Location { resource: buffer, ty: 1, _pad: 0, offset, format: 41, width: W, height: W, depth: 1, row_pitch: PITCH, _pad2: 0 };
            card.run(|cb| {
                let mut s = ListState::new(0);
                s.record_into(Some(cb));
                region(&mut s, &at_index(&a, 0), [0; 3], &rows(0), None).unwrap();
                for k in 0..3 {
                    region(&mut s, &at_index(&c, k), [0; 3], &rows(back), None).unwrap();
                }
                whole(&mut s, b.this, a.this).unwrap();
                let bx = Box3 { left: 8, top: 4, front: 0, right: 16, bottom: 20, back: 1 };
                region(&mut s, &at_index(&c, 1), [2, 10, 0], &at_index(&b, 0), Some(&bx)).unwrap();
                for k in 0..3 {
                    region(&mut s, &rows(back * (2 + k)), [0; 3], &at_index(&c, k), None).unwrap();
                }
                // Rows to rows of another pitch, as into a texture read where it lies.
                let (from, to) = (Rows { va: base, room: back, size: [W, W, 1], pitch: PITCH, element: Some(4) }, Rows { va: base + 6 * back, room: back, size: [W, W, 1], pitch: 2 * PITCH, element: Some(4) });
                between_rows(&mut s, &to, [4, 1, 0], &from, [8, 2, 0], [3, 5, 1]).unwrap();
                assert_eq!((s.stats.copies, s.stats.copies_refused), (10, 0));
                order(card.host, cb);
                crate::tex::image::full_barrier(&card.host.dev.raw, cb);
            });
            for (y, x) in (0..8).flat_map(|y| (0..W).map(move |x| (y, x))) {
                let got = words[(6 * back / 4) as usize + (y * 2 * PITCH / 4 + x) as usize];
                let moved = (4..7).contains(&x) && (1..6).contains(&y);
                assert_eq!(got, if moved { word(x + 4, y + 1) } else { 0x3E00_0000 }, "format {made}, rows ({x}, {y})");
            }
            for (k, y, x) in (0..3u32).flat_map(|k| (0..W).flat_map(move |y| (0..W).map(move |x| (k, y, x)))) {
                let got = words[((back * (2 + u64::from(k))) / 4) as usize + (y * PITCH / 4 + x) as usize];
                let moved = k == 1 && (2..10).contains(&x) && (10..26).contains(&y);
                assert_eq!(got, if moved { word(x + 6, y - 6) } else { 0x3E00_0000 }, "format {made}, slice {k}, ({x}, {y})");
            }
        }
    }

    /// What the card wrote into a texture reaches title memory for the CPU, in rows as far apart as asked; of a target of
    /// alpha alone that is the alpha.
    #[test]
    fn a_picture_comes_back_in_rows() {
        let Some(card) = Card::get() else { return };
        const W: u32 = 32;
        const PITCH: u32 = 512;
        let room = u64::from(PITCH * W);
        let desc = D3D12_RESOURCE_DESC { Dimension: D3D12_RESOURCE_DIMENSION_BUFFER, Width: 2 * room, Height: 1, DepthOrArraySize: 1, MipLevels: 1, Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ..Default::default() };
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let mut buffer: This = std::ptr::null();
        assert_eq!(resource::create_committed(std::ptr::null(), &heap, 0, &desc, 0, std::ptr::null(), &crate::obj::IID_UNKNOWN, &mut buffer), 0);
        let (base, _) = resource::buffer(buffer).unwrap();
        crate::mem::title().flush_remaps();
        // SAFETY: committed title memory of this test.
        let bytes = unsafe { std::slice::from_raw_parts_mut(base as *mut u8, 2 * room as usize) };
        bytes.fill(9);
        let (colour, alpha) = (Texture::new(28, 1, [W, W], 1), Texture::new(65, 1, [W, W], 1));
        let slot = [0u8; 256];
        let handle = (slot.as_ptr() as usize).next_multiple_of(128) as u64;
        card.run(|cb| {
            let mut s = ListState::new(0);
            s.record_into(Some(cb));
            for (k, t) in [&colour, &alpha].into_iter().enumerate() {
                crate::desc::views::create_rtv(std::ptr::null(), t.this, std::ptr::null(), handle);
                assert!(crate::desc::views::target(handle as usize).unwrap().clear_colour(cb, [0.0, 1.0, 0.0, 0.2]));
                assert_eq!(to_rows(&mut s, t.this, [0, 0], base + k as u64 * room, room, PITCH), Ok(W));
            }
            assert!(to_rows(&mut s, colour.this, [1, 0], base, room, PITCH).is_err(), "no such mip");
            assert!(to_rows(&mut s, colour.this, [0, 0], base, room / 2, PITCH).is_err(), "past its block");
        });
        for (x, y) in (0..W as usize).flat_map(|y| (0..W as usize).map(move |x| (x, y))) {
            let row = y * PITCH as usize;
            assert_eq!(bytes[row + 4 * x..][..4], [0, 255, 0, 51], "colour ({x}, {y})");
            assert_eq!(bytes[room as usize + row + x], 51, "alpha ({x}, {y})");
        }
        assert_eq!(bytes[4 * W as usize], 9, "between the rows nothing is written");
    }

    /// Texels of 16 bytes into a texture of 4x4 blocks and back out: the same bits.
    #[test]
    fn blocks_are_filled_from_texels() {
        let Some(card) = Card::get() else { return };
        const W: u32 = 16;
        const UINT4: i32 = 3;
        let (a, blocks, b) = (Texture::new(UINT4, 4, [W, W], 1), Texture::new(98, 0, [4 * W, 4 * W], 1), Texture::new(UINT4, 4, [W, W], 1));
        let none = lgx_vk::HostBuffer::new(&card.host.dev, 64, vk::BufferUsageFlags::STORAGE_BUFFER, false).unwrap();
        let src = "#version 460\nlayout(local_size_x = 1) in;\nlayout(set = 0, binding = 1) uniform writeonly uimage2DArray u;\nvoid main() { ivec2 at = ivec2(gl_GlobalInvocationID.xy); imageStore(u, ivec3(at, 0), uvec4(at, 7, at.x * at.y)); }\n";
        let view = a.unordered_view(UINT4, 0, 0);
        card.run(|cb| {
            card.compute(cb, src, vk::ImageView::null(), view, &none, [W, W]);
            crate::tex::image::full_barrier(&card.host.dev.raw, cb);
            let mut s = ListState::new(0);
            s.record_into(Some(cb));
            region(&mut s, &at_index(&blocks, 0), [0; 3], &at_index(&a, 0), None).unwrap();
            region(&mut s, &at_index(&b, 0), [0; 3], &at_index(&blocks, 0), None).unwrap();
            assert_eq!(s.stats.copies, 2);
            crate::tex::image::full_barrier(&card.host.dev.raw, cb);
        });
        let got = card.texels(b.shader_view(UINT4), true, [W, W]);
        for (y, x) in (0..W).flat_map(|y| (0..W).map(move |x| (y, x))) {
            assert_eq!(got[(y * W + x) as usize], [x, y, 7, x * y], "({x}, {y})");
        }
    }
}
