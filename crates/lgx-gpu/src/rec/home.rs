//! Textures the card writes and the title's CPU reads (`LGX_CPU_READS`): the exposure's two texels, the trail map's
//! grids. On the console they lie in plain rows at the title's address, and the title locks them for reading a frame
//! after the card wrote them, with no fence. Here the card writes an image, so what it wrote is copied to that
//! address when the title's barrier takes the texture out of a state the card writes in, and the title reads where it
//! always did.
//!
//! Which textures those are the title says itself: it locks them for reading.
//!
//! The water's textures it reads without a lock, by an address it asks for once ([`view`], `LGX_WATER_READS`): heights
//! and the answers to where the water is, for what swims and floats. Each has a small buffer of its own in RAM, rows at
//! the console's pitch, which the card fills and the title reads in place. Their own addresses would not do, as the card
//! has memory of its own there. They are copied when a barrier takes them out of a written state, and at the end of a
//! list that leaves them in one ([`at_end`]): some are written and never moved on.

use std::sync::{Arc, OnceLock};

use ash::vk;

use crate::obj::{This, resource};
use crate::rec::state::ListState;
use crate::tex::CardImage;

pub const CPU_READS: &str = "LGX_CPU_READS";

pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(CPU_READS))
}

pub const WATER_READS: &str = "LGX_WATER_READS";

/// Whether the title's CPU is given what the card wrote of the water.
pub fn water_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on_or(WATER_READS, true))
}

/// What the title's CPU reads of a texture it has an address of: level 0, rows at the console's pitch.
pub struct View {
    rows: lgx_vk::device::HostBuffer,
    /// Texels from row to row.
    pitch: u32,
}

/// Bytes from row to row, texels from row to row and bytes in all of level 0 of `desc` as the title reads it.
fn plain(desc: &windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DESC) -> Option<(u64, u32, u64)> {
    let (bytes, block) = crate::tex::image::element(desc)?;
    let row = (desc.Width * u64::from(bytes)).next_multiple_of(256);
    if block != 1 || row % u64::from(bytes) != 0 || desc.SampleDesc.Count > 1 {
        return None;
    }
    let depth = if desc.Dimension.0 == 4 { u64::from(desc.DepthOrArraySize).max(1) } else { 1 };
    Some((row, (row / u64::from(bytes)) as u32, row * u64::from(desc.Height) * depth))
}

/// The address at which the title's CPU reads what the card writes into texture `this`: the same for the texture's life,
/// zeros until the first copy. None where there can be no such copy.
pub fn view(this: This) -> Option<usize> {
    let (img, desc) = (resource::image_as_made(this)?, resource::desc(this)?);
    if let Some(v) = img.cpu_view.get() {
        return Some(v.rows.ptr as usize);
    }
    let (_, pitch, len) = plain(&desc)?;
    // (A copy's rows are texels of the card's format.)
    let same = crate::tex::look::texel(img.format).is_some_and(|(bytes, _)| Some(bytes) == crate::tex::image::element(&desc).map(|e| u64::from(e.0)));
    if img.aspect() != vk::ImageAspectFlags::COLOR || !same {
        return None;
    }
    let host = crate::host::vk()?;
    let mut rows = lgx_vk::device::HostBuffer::cached(&host.dev, len, vk::BufferUsageFlags::empty()).ok()?;
    rows.bytes_mut().fill(0);
    // (Two that ask at once: one buffer stays.)
    let v = img.cpu_view.get_or_init(|| View { rows, pitch });
    Some(v.rows.ptr as usize)
}

/// Notes that the barrier being recorded leaves `resource` in a state the card writes in, or takes it out of them.
pub(super) fn note(s: &mut ListState, resource: This, written: bool) {
    let Some(img) = resource::image_as_made(resource).filter(|i| i.cpu_view.get().is_some()) else { return };
    s.cpu_due.retain(|i| !Arc::ptr_eq(i, &img));
    if written {
        s.cpu_due.push(img);
    }
}

/// The list ends: what it leaves in a written state is copied for the title to read.
pub(crate) fn at_end(s: &mut ListState) {
    if s.cpu_due.is_empty() {
        return;
    }
    let due: Vec<Read> = std::mem::take(&mut s.cpu_due).into_iter().filter(CardImage::ready).map(|i| (i, 0)).collect();
    let (Some(cb), Some(d)) = (s.outside_for(0), super::pass::card()) else { return };
    crate::tex::image::full_barrier(d, cb);
    record(d, cb, &due);
    s.work = true;
}

/// The states (`D3D12_RESOURCE_STATES`) the card writes a texture in: target, unordered, depth, copy, resolve.
pub(super) const STATES: u32 = 0x4 | 0x8 | 0x10 | 0x400 | 0x1000;

/// The same of a barrier's layout (`D3D12_BARRIER_LAYOUT`) and access (`D3D12_BARRIER_ACCESS`) before it.
pub(super) fn written(layout: u32, access: u32) -> bool {
    matches!(layout, 2 | 3 | 4 | 8 | 10 | 20 | 23 | 26 | 29) || access & (0x8 | 0x10 | 0x20 | 0x400 | 0x1000) != 0
}

/// Whether the `Map` of texture `this` with out pointer `out` is the title's lock for reading. Its lock (0x145121690)
/// passes itself as `out`: +0x30 is its texture, whose +0x20 is `this`, and +0x3C how it locks (1: to read).
pub fn is_read_lock(this: This, out: usize) -> bool {
    let address = |[lo, hi]: [u32; 2]| u64::from(lo) | u64::from(hi) << 32;
    let Some([lo, hi, _, mode]) = (out != 0).then(|| crate::mem::peek::<4>(out as u64 + 0x30)).flatten() else { return false };
    let texture = address([lo, hi]);
    mode as u8 == 1 && texture != 0 && crate::mem::peek(texture.wrapping_add(0x20)).is_some_and(|of| address(of) == this as u64)
}

/// A texture the title's CPU reads, and its address in title memory (0: none, or not read there).
pub(super) type Read = (Arc<CardImage>, u64);

/// `resource`, if it is one.
pub(super) fn of(resource: This) -> Option<Read> {
    let made = resource::image_as_made(resource)?;
    let locked = on() && made.is_read_by_cpu();
    if !locked && made.cpu_view.get().is_none() {
        return None;
    }
    let va = if locked { resource::texture_in_title_memory(resource).map_or(0, |t| t.0) } else { 0 };
    Some((resource::image(resource)?, va))
}

/// Where the rows of `img` at `va` go: the card's buffer there, and the copy.
fn rows(img: &CardImage, va: u64) -> Result<(vk::Buffer, vk::BufferImageCopy), &'static str> {
    if img.mips != 1 || img.layers != 1 || img.extent.depth != 1 || img.aspect() != vk::ImageAspectFlags::COLOR {
        return Err("not one colour level");
    }
    let console = crate::tex::image::console_layout(&img.desc).ok_or("no console layout")?;
    let l = &console.planes.first().ok_or("no plane")?.layout;
    // (A single texel is first in its memory in any layout.)
    if l.desc.block != 1 || (l.block[1] != 1 && (img.extent.width, img.extent.height) != (1, 1)) {
        return Err("tiled on the console");
    }
    let element = l.desc.element_bytes;
    let pitch = l.mips.first().ok_or("no level")?.pitch;
    let len = u64::from(img.extent.height - 1) * u64::from(pitch) * u64::from(element) + u64::from(img.extent.width) * u64::from(element);
    let host = crate::host::vk().ok_or("no host device")?;
    let mut pages = va / lgx_vk::mem::PAGE..=(va + len.max(1) - 1) / lgx_vk::mem::PAGE;
    if crate::mem::fed(va) || crate::mem::title().resolve(va) == Some(Some(lgx_vk::mem::Placement::Vram)) || pages.any(|p| host.memory.on_card(p * lgx_vk::mem::PAGE)) {
        return Err("its address is in card memory");
    }
    let (buffer, offset, room) = host.memory.buffer_at(va).ok_or("no memory on the card at its address")?;
    if room < len || offset % u64::from(element) != 0 {
        return Err("no room at its address");
    }
    let of = vk::ImageSubresourceLayers { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0, base_array_layer: 0, layer_count: 1 };
    Ok((buffer, vk::BufferImageCopy { buffer_offset: offset, buffer_row_length: pitch.max(img.extent.width), buffer_image_height: 0, image_subresource: of, image_offset: vk::Offset3D::default(), image_extent: img.extent }))
}

/// Copies `reads` to where the title reads them. The writes to them come before `cb`'s last barrier.
pub(super) fn record(d: &ash::Device, cb: vk::CommandBuffer, reads: &[Read]) {
    use vk::{AccessFlags2 as A, PipelineStageFlags2 as S};
    for (img, va) in reads {
        if let Some(v) = img.cpu_view.get() {
            let of = vk::ImageSubresourceLayers { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0, base_array_layer: 0, layer_count: 1 };
            let region = vk::BufferImageCopy { buffer_offset: 0, buffer_row_length: v.pitch, buffer_image_height: 0, image_subresource: of, image_offset: vk::Offset3D::default(), image_extent: img.extent };
            // SAFETY: as below; the buffer holds level 0 whole and goes with the image, once the card is past it.
            unsafe { d.cmd_copy_image_to_buffer(cb, img.image, vk::ImageLayout::GENERAL, v.rows.buffer, &[region]) };
        }
        if *va == 0 {
            continue;
        }
        match rows(img, *va) {
            // SAFETY: a recording command buffer outside a pass; the image is live and in GENERAL, the rows in the buffer.
            Ok((buffer, region)) => unsafe { d.cmd_copy_image_to_buffer(cb, img.image, vk::ImageLayout::GENERAL, buffer, &[region]) },
            Err(why) => super::skips::count("a texture the CPU reads", why),
        }
    }
    // (Copies to come wait too: these are none the list knows of.)
    lgx_vk::submit::barrier(d, cb, S::ALL_TRANSFER, A::TRANSFER_WRITE, S::HOST | S::ALL_TRANSFER, A::HOST_READ | A::TRANSFER_READ | A::TRANSFER_WRITE);
}

/// A copy into `resource` was recorded: the title may read it with no barrier in between.
pub(super) fn copied(d: &ash::Device, cb: vk::CommandBuffer, resource: This) {
    if let Some(read) = of(resource) {
        crate::tex::image::full_barrier(d, cb);
        record(d, cb, &[read]);
    }
}

pub const TREES_TO_RAM: &str = "LGX_TREES_TO_RAM";

/// Whether trees the card unpacks go back to RAM too.
pub fn trees_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on_or(TREES_TO_RAM, true))
}

/// Records copies of `ranges`, which the work recorded so far writes, to the title's RAM at the same addresses.
///
/// A shipped tree is unpacked in place by the card, and its header then says so. The title and its builder read that
/// header with the CPU before they unpack a tree, and a second time over ruins it. A streamed chunk in card memory
/// ([`crate::mem::moved`]) has other bytes in RAM than the card's, so there the header would say packed for good; and a
/// later copy from RAM would bring the packed tree back. (Where the card reads RAM itself nothing changes.)
pub fn to_ram(list: usize, ranges: &[std::ops::Range<u64>]) {
    let this = list as This;
    if !ranges.is_empty() && crate::obj::list::is_list(this) {
        bring(crate::obj::list::state(this), ranges);
    }
}

pub(crate) fn bring(s: &mut super::state::ListState, ranges: &[std::ops::Range<u64>]) {
    use vk::{AccessFlags2 as A, PipelineStageFlags2 as S};
    let Some(memory) = crate::host::vk().map(|h| &h.memory) else { return };
    s.close_records();
    let (Some(cb), Some(d)) = (s.outside_for(super::pass::work::COPIES), super::pass::card()) else { return };
    lgx_vk::submit::barrier(d, cb, S::ALL_COMMANDS, A::MEMORY_WRITE, S::ALL_TRANSFER, A::TRANSFER_READ | A::TRANSFER_WRITE);
    for r in ranges {
        let mut at = r.start;
        while at < r.end {
            let (Some((from, src_offset, left)), Some((to, dst_offset, room))) = (memory.buffer_at(at), memory.title_source(at)) else {
                super::skips::count("tree", "no RAM to bring it back to");
                break;
            };
            // (By pages: where the card reads the RAM itself there is nothing to bring, and both sides are one memory.)
            let size = (r.end - at).min(left).min(room).min(lgx_vk::mem::PAGE - at % lgx_vk::mem::PAGE);
            if memory.reads_ram(at) != Some(true) {
                // SAFETY: a recording command buffer outside a pass; both ranges are inside their buffers.
                unsafe { d.cmd_copy_buffer(cb, from, to, &[vk::BufferCopy { src_offset, dst_offset, size }]) };
            }
            at += size;
        }
    }
    lgx_vk::submit::barrier(d, cb, S::ALL_TRANSFER, A::TRANSFER_WRITE, S::ALL_COMMANDS | S::HOST, A::MEMORY_READ | A::MEMORY_WRITE | A::HOST_READ);
    s.work = true;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rec::barrier::{Group, Texture as Barrier, record_groups};
    use crate::rec::state::ListState;
    use windows::Win32::Graphics::Direct3D12::*;

    /// A water texture the title has the address of: zeros first, then what the card wrote, after a barrier out of the
    /// written state as after the end of a list that leaves it in one; and the same address when asked again.
    #[test]
    fn the_cpu_reads_the_water_where_it_was_told() {
        let Some(card) = crate::tex::on_card::Card::get() else { return };
        let title = crate::mem::title();
        title.reserve_g().unwrap();
        const FLOAT4: i32 = 2;
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 20,
            Height: 3,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT(FLOAT4),
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let va = title.reserve_served(1 << 16, crate::mem::Class::Cached, 1 << 32, (1 << 40) - 1, 0).unwrap();
        title.flush_remaps();
        let mut this: This = std::ptr::null();
        assert_eq!(resource::create_at_address(std::ptr::null(), va, &desc, 0, std::ptr::null(), &crate::obj::IID_UNKNOWN, &mut this), 0);
        let img = resource::image(this).unwrap();
        let address = view(this).unwrap();
        assert_eq!(view(this), Some(address));
        // SAFETY: the view's rows, 512 bytes apart.
        let at = |x: usize, y: usize| unsafe { ((address + y * 512 + x * 16) as *const [f32; 4]).read_volatile() };
        assert_eq!(at(19, 2), [0.0; 4]);
        for (before, after, value) in [(1u32, 8u32, 4.5f32), (8, 6, -2.25)] {
            card.run(|cb| {
                let mut s = ListState::new(0);
                s.record_into(Some(cb));
                let barrier = |s: &mut ListState| {
                    let b = Barrier { layout_before: before, layout_after: after, resource: this as usize, ..Default::default() };
                    record_groups(s, &[Group { ty: 1, count: 1, barriers: (&raw const b).cast() }]);
                };
                if after == 8 {
                    barrier(&mut s);
                }
                let range = [vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, level_count: 1, layer_count: 1, ..Default::default() }];
                // SAFETY: a recording command buffer; the image is in GENERAL.
                unsafe { card.host.dev.raw.cmd_clear_color_image(cb, img.image, vk::ImageLayout::GENERAL, &vk::ClearColorValue { float32: [0.5, value, 1.0, 2.0] }, &range) };
                if after != 8 {
                    barrier(&mut s);
                }
                assert_eq!(s.cpu_due.len(), usize::from(after == 8));
                at_end(&mut s);
                assert!(s.cpu_due.is_empty());
            });
            for (y, x) in (0..3).flat_map(|y| (0..20).map(move |x| (y, x))) {
                assert_eq!(at(x, y), [0.5, value, 1.0, 2.0], "({x}, {y}) after layout {after}");
            }
        }
    }

    /// The rows the title's readers step by: 256 bytes or a multiple, as on the console.
    #[test]
    fn the_waters_rows_are_the_consoles() {
        let of = |format, w, h| {
            plain(&D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: w,
                Height: h,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT(format),
                SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            })
        };
        assert_eq!(of(10, 64, 64), Some((512, 64, 512 * 64)), "four half floats, 64 by 64");
        assert_eq!(of(2, 20, 3), Some((512, 32, 1536)), "a row that is padded");
        assert_eq!(of(98, 64, 64), None, "blocks");
    }

    /// What the card clears a target to is at the target's address once a barrier took it out of the target layout, and
    /// not before the title locked it for reading.
    #[test]
    fn the_cpu_reads_what_the_card_wrote() {
        let Some(card) = crate::tex::on_card::Card::get() else { return };
        let title = crate::mem::title();
        title.reserve_g().unwrap();
        const FLOAT4: i32 = 2;
        for (w, h) in [(1u64, 1u32), (20, 3)] {
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: w,
                Height: h,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT(FLOAT4),
                SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                ..Default::default()
            };
            let va = title.reserve_served(1 << 16, crate::mem::Class::Cached, 1 << 32, (1 << 40) - 1, 0).unwrap();
            title.flush_remaps();
            let mut this: This = std::ptr::null();
            assert_eq!(resource::create_at_address(std::ptr::null(), va, &desc, 0, std::ptr::null(), &crate::obj::IID_UNKNOWN, &mut this), 0);
            let img = resource::image(this).unwrap();
            // The title's lock and texture.
            let texture = [0usize, 0, 0, 0, this as usize];
            let mut lock = [0usize; 8];
            lock[6] = texture.as_ptr() as usize;
            lock[7] = 2 << 32;
            assert!(!is_read_lock(this, lock.as_ptr() as usize), "a lock to write");
            lock[7] = 1 << 32;
            assert!(is_read_lock(this, lock.as_ptr() as usize));
            assert!(!is_read_lock(std::ptr::null(), lock.as_ptr() as usize), "another texture's");
            let pitch = crate::tex::image::console_layout(&desc).unwrap().planes[0].layout.mips[0].pitch as usize * 16;
            // SAFETY: committed title memory of this test.
            let at = |x: u64, y: u32| unsafe { ((va as usize + y as usize * pitch + x as usize * 16) as *const [f32; 4]).read_volatile() };
            for (read, value) in [(false, 5.0f32), (true, -10.875)] {
                if read {
                    img.set_read_by_cpu();
                }
                card.run(|cb| {
                    let mut s = ListState::new(0);
                    s.record_into(Some(cb));
                    let range = [vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, level_count: 1, layer_count: 1, ..Default::default() }];
                    // SAFETY: a recording command buffer; the image is in GENERAL.
                    unsafe { card.host.dev.raw.cmd_clear_color_image(cb, img.image, vk::ImageLayout::GENERAL, &vk::ClearColorValue { float32: [0.5, value, 1.0, 2.0] }, &range) };
                    let b = Barrier { layout_before: 2, layout_after: 6, resource: this as usize, ..Default::default() };
                    let group = Group { ty: 1, count: 1, barriers: (&raw const b).cast() };
                    if read && !on() {
                        // (without the switch the barrier finds nothing: what it would do)
                        crate::tex::image::full_barrier(&card.host.dev.raw, cb);
                        record(&card.host.dev.raw, cb, &[(img.clone(), resource::texture_in_title_memory(this).unwrap().0)]);
                    }
                    record_groups(&mut s, &[group]);
                });
                for (y, x) in (0..h).flat_map(|y| (0..w).map(move |x| (y, x))) {
                    assert_eq!(at(x, y), if read { [0.5, value, 1.0, 2.0] } else { [0.0; 4] }, "({x}, {y}) of {w} by {h}");
                }
            }
        }
    }
}
