//! Copies: title memory is buffers at title addresses, so buffer copies and `CopyMemory` are
//! `vkCmdCopyBuffer` between the card views of the two ranges (split at the views' piece boundaries), behind a full
//! barrier for the console's in-order copies; with `LGX_NARROW_BARRIERS` behind what they have to wait for
//! ([`super::scope`]). Copies of textures are [`super::texcopy`]'s; without its switch they are
//! refused and counted.

use ash::vk;
use windows::Win32::Graphics::Direct3D12::D3D12_TEXTURE_COPY_LOCATION;

use super::pass::{card, card_buffer};
use super::scope::Place;
use super::state::ListState;
use crate::counters::{Counter, bump};
use crate::obj::list::state;
use crate::obj::{This, once, resource};

/// `D3D12_TEXTURE_COPY_LOCATION` as the title passes it: a title resource, the type (0 a subresource index, 1 a
/// placed footprint), then the index (low dword of `offset`) or the footprint.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Location {
    pub resource: This,
    pub ty: u32,
    pub _pad: u32,
    pub offset: u64,
    pub format: u32,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub row_pitch: u32,
    pub _pad2: u32,
}
const _: () = assert!(size_of::<Location>() == size_of::<D3D12_TEXTURE_COPY_LOCATION>());

/// `D3D12_BOX`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Box3 {
    pub left: u32,
    pub top: u32,
    pub front: u32,
    pub right: u32,
    pub bottom: u32,
    pub back: u32,
}

fn refuse(s: &mut ListState, why: &'static str) {
    s.stats.calls += 1;
    s.stats.copies_refused += 1;
    s.skip = why;
    super::skips::count("copy", why);
    once!(warn, "lgx: a copy is not recorded: {why}");
}

/// Records a copy of `bytes` from title address `src` to `dst`, `fenced` between barriers of its own; the regions made,
/// or why not.
fn copy_bytes(cb: vk::CommandBuffer, dst: u64, src: u64, bytes: u64, fenced: bool) -> Result<u64, &'static str> {
    let d = card().ok_or("no host device")?;
    if dst < src + bytes && src < dst + bytes {
        return Err("overlapping copy");
    }
    if crate::rec::trail::skipping("copies") {
        return Ok(0);
    }
    super::ledger::range("copy source", src, bytes);
    super::ledger::range("copy destination", dst, bytes);
    crate::mem::apart::card_writes(dst, bytes);
    if fenced {
        lgx_vk::submit::barrier(d, cb, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_WRITE, vk::PipelineStageFlags2::ALL_TRANSFER, vk::AccessFlags2::TRANSFER_READ | vk::AccessFlags2::TRANSFER_WRITE);
    }
    let mut done = 0;
    let mut regions = 0;
    while done < bytes {
        let (db, doff, droom) = card_buffer(dst + done).ok_or("a copy destination the card has no view of")?;
        let (sb, soff, sroom) = card_buffer(src + done).ok_or("a copy source the card has no view of")?;
        let n = (bytes - done).min(droom).min(sroom);
        // SAFETY: a command buffer recorded by this thread; both ranges are inside their buffers.
        unsafe { d.cmd_copy_buffer(cb, sb, db, &[vk::BufferCopy { src_offset: soff, dst_offset: doff, size: n }]) };
        crate::rec::trail::note_copy(cb, src + done, dst + done, n);
        done += n;
        regions += 1;
    }
    if fenced {
        lgx_vk::submit::barrier(d, cb, vk::PipelineStageFlags2::ALL_TRANSFER, vk::AccessFlags2::TRANSFER_WRITE, vk::PipelineStageFlags2::ALL_COMMANDS | vk::PipelineStageFlags2::HOST, vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE);
    }
    Ok(regions)
}

pub(super) fn copy(s: &mut ListState, dst: u64, src: u64, bytes: u64) {
    if bytes == 0 {
        s.stats.calls += 1;
        return;
    }
    let narrow = s.drawing.narrow;
    let cb = if narrow { s.outside_to_copy(&[Place::bytes(src, bytes, false), Place::bytes(dst, bytes, true)], true) } else { s.outside() };
    let Some(cb) = cb else { return refuse(s, "no command buffer") };
    s.close_records();
    match copy_bytes(cb, dst, src, bytes, !narrow) {
        Ok(n) => {
            s.stats.calls += 1;
            s.stats.copies += 1;
            s.stats.host_calls += n;
            s.work = true;
            bump(Counter::HostCalls);
        }
        Err(why) => refuse(s, why),
    }
}

/// `+0x78` (older slot 15) `CopyBufferRegion(dst, dst_offset, src, src_offset, bytes)`.
pub(crate) extern "system" fn copy_buffer_region(this: This, dst: This, dst_offset: u64, src: This, src_offset: u64, bytes: u64) {
    let s = state(this);
    let (Some((dva, dw)), Some((sva, sw))) = (resource::buffer(dst), resource::buffer(src)) else {
        return refuse(s, "a buffer copy with a resource that is not a buffer of ours");
    };
    if dst_offset.checked_add(bytes).is_none_or(|e| e > dw) || src_offset.checked_add(bytes).is_none_or(|e| e > sw) {
        return refuse(s, "a buffer copy past its buffer");
    }
    copy(s, dva + dst_offset, sva + src_offset, bytes);
}

/// `+0x1f0` (older slot 60, 0x1e0) `CopyMemory(dst, src, bytes, flags)`: title addresses.
pub(crate) extern "system" fn copy_memory(this: This, dst: u64, src: u64, bytes: u64, flags: u32) {
    if flags != 0 {
        once!(info, flags, "lgx: CopyMemory with flags (the title passes 0); copied as a plain copy");
    }
    copy(state(this), dst, src, bytes);
}

/// `+0x80` (older slot 16) `CopyTextureRegion(dst, x, y, z, src, box)`.
pub(crate) extern "system" fn copy_texture_region(this: This, dst: *const Location, x: u32, y: u32, z: u32, src: *const Location, bx: *const Box3) {
    // SAFETY: the title's two locations and its box, or null.
    let (dst, src, bx) = unsafe { (dst.as_ref(), src.as_ref(), bx.as_ref()) };
    let (Some(dst), Some(src)) = (dst, src) else { return refuse(state(this), "a texture copy without a location") };
    textures(state(this), |s| super::texcopy::region(s, dst, [x, y, z], src, bx));
}

/// Records a copy of textures with `f`, where they are switched on.
fn textures(s: &mut ListState, f: impl FnOnce(&mut ListState) -> Result<(), &'static str>) {
    let copied = if !super::texcopy::on() {
        Err("a texture copy (LGX_COPY_TEXTURES is off)")
    } else if crate::rec::trail::skipping("copies") {
        Err("LGX_SKIP copies")
    } else {
        f(s)
    };
    if let Err(why) = copied {
        bump(Counter::TextureCopiesRefused);
        refuse(s, why);
    }
}

/// Records a copy of `[mip, slice]` of `texture` into the `room` bytes of title memory at `va`, its rows `pitch` bytes apart,
/// for the CPU to read once the list has run. The rows copied; none if it is refused (said).
pub(crate) fn texture_to_rows(this: This, texture: This, part: [u32; 2], va: u64, room: u64, pitch: u32) -> Option<u32> {
    let mut rows = None;
    textures(state(this), |s| super::texcopy::to_rows(s, texture, part, va, room, pitch).map(|n| rows = Some(n)));
    rows
}

/// `+0x2a8` (older slot 83, 0x298) `CopyTextureRegionX(dst, x, y, z, src, box, flags)`.
#[allow(clippy::too_many_arguments)]
pub(crate) extern "system" fn copy_texture_region_x(this: This, dst: *const Location, x: u32, y: u32, z: u32, src: *const Location, bx: *const Box3, _flags: u32) {
    copy_texture_region(this, dst, x, y, z, src, bx);
}

fn whole(this: This, dst: This, src: This) {
    let s = state(this);
    let (Some((dva, dw)), Some((sva, sw))) = (resource::buffer(dst), resource::buffer(src)) else {
        return textures(s, |s| super::texcopy::whole(s, dst, src));
    };
    if dw != sw {
        once!(info, dw, sw, "lgx: CopyResource between buffers of two sizes; the shorter length is copied");
    }
    copy(s, dva, sva, dw.min(sw));
}

/// `+0x88` (older slot 17) `CopyResource(dst, src)`.
pub(crate) extern "system" fn copy_resource(this: This, dst: This, src: This) {
    whole(this, dst, src);
}

/// `+0x2b0` (older slot 84, 0x2a0) `CopyResourceX(dst, src, flags)`; `dst == src` (flags 16) is the console's
/// operation in place: nothing to record.
pub(crate) extern "system" fn copy_resource_x(this: This, dst: This, src: This, flags: u32) {
    if dst == src {
        let s = state(this);
        s.stats.calls += 1;
        s.stats.copies_in_place += 1;
        return;
    }
    if flags != 0 {
        once!(info, flags, "lgx: CopyResourceX with flags between two resources; copied as a plain copy");
    }
    whole(this, dst, src);
}
