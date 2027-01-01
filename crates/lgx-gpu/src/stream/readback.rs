//! Reading a streamed texture's levels back for the title's CPU readers (`try_level`, `cached_level0`, `row_prefix`).
//!
//! A reader asks a handle for a level of the texture it shows. The facade waits for the show to be on the card
//! (flushing the ops now if they are still queued), then copies the level out of the image into a host-visible buffer
//! (`vkCmdCopyImageToBuffer`, images are GENERAL for life) and returns it as tight linear rows (of blocks for a
//! compressed format), the layout the title's plain images have. No detiling is needed: the copy addresses the image
//! linearly.
//!
//! **Pure part** ([`plain_layout`]): what a level of a texture of console layout `layout`, holding title levels from
//! `first`, reads back as. Offline-tested on BC chains.
//!
//! **Card part** ([`copy_level`]): one persistent one-shot recorder (a pool, a command buffer, a fence) behind a
//! mutex, submitted on the card's graphics queue like every queue of the host (so in order after the prologue that
//! made the texture), waited with the fence. lgx has no shared one-shot helper; this is the first. The mapped
//! `HostBuffer` it reads is made and dropped per read.
//!
//! **Locks:** a reader must hold no prologue, no `Recorded` and no queue lock: the flush takes a queue's lock itself
//! and a read waits for the card. lgx has no registry of who holds a queue's lock, so there is no equivalent assert;
//! the callers are the title's reader threads (`apps/larp` `mips.rs`).

use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use ash::vk;
use larp_formats::texture::{Dimension, Layout};

use super::image::StreamImage;

/// Levels read back, their bytes, reads that waited for a show being recorded, reads that flushed the queued ops,
/// and reads refused (by reason).
pub static READS: AtomicU64 = AtomicU64::new(0);
pub static READ_BYTES: AtomicU64 = AtomicU64::new(0);
pub static READ_WAITS: AtomicU64 = AtomicU64::new(0);
pub static READS_FLUSHED: AtomicU64 = AtomicU64::new(0);
/// Level 0 reads served from the per-handle cache.
pub static CACHE_HITS: AtomicU64 = AtomicU64::new(0);
pub static REFUSED: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// Why a level was not read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadError {
    /// No such live handle, or it shows nothing.
    NotShown { handle: u64 },
    /// The texture's show is not on the card (the ops could not be sent now).
    Unsent,
    /// A level the texture does not hold (below its first, or past its last).
    NotHeld { level: u32, first: u32, levels: u32 },
    NoSlice { slice: u32, slices: u32 },
    /// A format with no plain image (depth or stencil, multisampled, no element size).
    Format(&'static str),
    Card(String),
}

impl ReadError {
    fn index(&self) -> usize {
        match self {
            ReadError::NotShown { .. } => 0,
            ReadError::Unsent => 1,
            ReadError::NotHeld { .. } => 2,
            ReadError::NoSlice { .. } => 3,
            ReadError::Format(_) => 4,
            ReadError::Card(_) => 5,
        }
    }

    /// Counted once per refusal.
    pub fn counted(self) -> Self {
        REFUSED[self.index()].fetch_add(1, Relaxed);
        self
    }
}

/// What a level reads back as: tight rows, slices (or a volume's depth) one after the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlainLayout {
    /// The texture's own level (title level less its first).
    pub mip: u32,
    pub slice: u32,
    /// Texels of the level.
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub element_bytes: u32,
    /// Texels per block side (1: not compressed).
    pub block: u32,
    /// Bytes of a row (of blocks), rows of a slice, bytes of a slice, bytes in all (a volume's slices are depth).
    pub row_pitch: u64,
    pub rows: u32,
    pub slice_pitch: u64,
    pub size: u64,
    /// Array slices the texture has (1 for a volume).
    pub slices: u32,
}

/// A level read back.
#[derive(Clone, Debug)]
pub struct Plain {
    pub layout: PlainLayout,
    pub bytes: Vec<u8>,
}

/// Every slice of a level, one after the other (the form `larp_gpu::mips::CpuImage` has).
#[derive(Clone, Debug)]
pub struct LevelImage {
    pub bytes: std::sync::Arc<[u8]>,
    pub width: u32,
    pub height: u32,
    /// A volume's depth, or the slices.
    pub depth: u32,
    pub row_bytes: u32,
    pub rows: u32,
}

/// The plain layout of title level `level` slice `slice` of a texture of console `layout` (whose level 0 is title
/// level `shift`) holding title levels from `first`. Refuses a multisampled layout and one with no element size; a
/// level the texture does not hold; a slice it does not have.
pub fn plain_layout(layout: &Layout, shift: u32, first: u32, level: u32, slice: u32) -> Result<PlainLayout, ReadError> {
    let total = layout.desc.mips.min(layout.mips.len() as u32).max(1);
    if layout.desc.samples > 1 {
        return Err(ReadError::Format("multisampled"));
    }
    let element_bytes = layout.desc.element_bytes;
    let block = layout.desc.block.max(1);
    if element_bytes == 0 {
        return Err(ReadError::Format("no element size"));
    }
    // The image's levels are the title's from `first`; a title level below it is not held.
    // The layout's level 0 is title level `shift`, the image's `first`.
    let Some(at) = level.checked_sub(shift).filter(|&a| a < total && level >= first) else {
        return Err(ReadError::NotHeld { level, first, levels: total.saturating_sub(first.saturating_sub(shift)) });
    };
    let mip = level - first;
    let volume = layout.desc.dimension == Dimension::Tex3d;
    let slices = if volume { 1 } else { layout.slices.max(1) };
    if slice >= slices {
        return Err(ReadError::NoSlice { slice, slices });
    }
    // The layout's mips count elements (blocks); the image's level is the texels of the title's level.
    let m = &layout.mips[at as usize];
    let width = (layout.desc.width >> at).max(1);
    let height = (layout.desc.height >> at).max(1);
    let depth = if volume { m.depth.max(1) } else { 1 };
    let row_pitch = u64::from(m.width.max(1)) * u64::from(element_bytes);
    let rows = m.height.max(1);
    let slice_pitch = row_pitch * u64::from(rows);
    Ok(PlainLayout { mip, slice, width, height, depth, element_bytes, block, row_pitch, rows, slice_pitch, size: slice_pitch * u64::from(depth), slices })
}

/// Joins the slices of a level (each a [`Plain`] of the same level) into one image.
pub fn join(planes: Vec<Plain>) -> Option<LevelImage> {
    let first = planes.first()?.layout;
    let mut bytes = Vec::with_capacity(planes.iter().map(|p| p.bytes.len()).sum());
    for p in &planes {
        bytes.extend_from_slice(&p.bytes);
    }
    Some(LevelImage {
        bytes: bytes.into(),
        width: first.width,
        height: first.height,
        depth: if first.depth > 1 { first.depth } else { planes.len() as u32 },
        row_bytes: first.row_pitch as u32,
        rows: first.rows,
    })
}

// ---------------------------------------------------------------------------------------------------------------
// The card.

struct Reader {
    cb: vk::CommandBuffer,
    fence: vk::Fence,
}

fn reader(host: &crate::host::Host) -> Option<&'static Mutex<Reader>> {
    static R: OnceLock<Option<Mutex<Reader>>> = OnceLock::new();
    R.get_or_init(|| new_reader(host).map(Mutex::new)).as_ref()
}

fn new_reader(host: &crate::host::Host) -> Option<Reader> {
    let d = &host.dev.raw;
    // SAFETY: plain creation on a live device; kept for the run.
    unsafe {
        let pool = d
            .create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(host.dev.gfx.family).flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER), None)
            .ok()?;
        let cb = d.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(pool).command_buffer_count(1)).ok()?[0];
        let fence = d.create_fence(&vk::FenceCreateInfo::default(), None).ok()?;
        Some(Reader { cb, fence })
    }
}

/// Copies the subresource `l` of `texture`'s image into host memory.
pub fn copy_level(texture: &StreamImage, l: &PlainLayout) -> Result<Vec<u8>, ReadError> {
    let card = |e: &dyn std::fmt::Display| ReadError::Card(e.to_string());
    let img = texture.card().ok_or(ReadError::Card("the card refused the texture's image".into()))?;
    let host = crate::host::vk().ok_or(ReadError::Card("no card".into()))?;
    let reader = reader(host).ok_or(ReadError::Card("no recorder for reads".into()))?;
    let buffer = lgx_vk::device::HostBuffer::new(&host.dev, l.size.max(4), vk::BufferUsageFlags::TRANSFER_DST, false).map_err(|e| card(&e))?;
    let region = vk::BufferImageCopy {
        buffer_offset: 0,
        buffer_row_length: 0,
        buffer_image_height: 0,
        image_subresource: vk::ImageSubresourceLayers { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: l.mip, base_array_layer: l.slice, layer_count: 1 },
        image_offset: vk::Offset3D::default(),
        image_extent: vk::Extent3D { width: l.width, height: l.height, depth: l.depth },
    };
    let d = &host.dev.raw;
    let mut r = reader.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: the recorder is ours under its lock; the image is live (the caller holds its texture) and GENERAL once a
    // submission gave it a layout (the show is submitted); the buffer is ours; the fence is waited before the next use.
    let done = unsafe {
        let _ = d.reset_fences(&[r.fence]);
        let _ = d.reset_command_buffer(r.cb, vk::CommandBufferResetFlags::empty());
        d.begin_command_buffer(r.cb, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT)).map_err(|e| card(&e))?;
        // Every write before it (the uploads and copies of earlier prologues, on the same queue) to the copy.
        lgx_vk::submit::barrier(d, r.cb, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_WRITE, vk::PipelineStageFlags2::COPY, vk::AccessFlags2::TRANSFER_READ);
        d.cmd_copy_image_to_buffer(r.cb, img.image, vk::ImageLayout::GENERAL, buffer.buffer, &[region]);
        lgx_vk::submit::barrier(d, r.cb, vk::PipelineStageFlags2::COPY, vk::AccessFlags2::TRANSFER_WRITE, vk::PipelineStageFlags2::HOST, vk::AccessFlags2::HOST_READ);
        d.end_command_buffer(r.cb).map_err(|e| card(&e))?;
        let cbs = [vk::CommandBufferSubmitInfo::default().command_buffer(r.cb)];
        let submit = vk::SubmitInfo2::default().command_buffer_infos(&cbs);
        {
            crate::sub::sender::all_sent();
            let q = host.dev.gfx.raw.lock().unwrap_or_else(|e| e.into_inner());
            d.queue_submit2(*q, &[submit], r.fence).map_err(|e| card(&e))?;
        }
        d.wait_for_fences(&[r.fence], true, 10_000_000_000).map_err(|e| card(&e))
    };
    if done.is_err() {
        // The card may still make the copy: the recorder, its fence and the buffer are left to it, and later reads get
        // others.
        std::mem::forget(buffer);
        *r = new_reader(host).ok_or(ReadError::Card("no recorder for reads".into()))?;
        return done.map(|()| Vec::new());
    }
    drop(r);
    READS.fetch_add(1, Relaxed);
    READ_BYTES.fetch_add(l.size, Relaxed);
    // SAFETY: the mapped, host-coherent buffer of at least `l.size` bytes, written by the copy the fence waited for.
    Ok(unsafe { std::slice::from_raw_parts(buffer.ptr, l.size as usize) }.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::pieces::tests::layout;
    use larp_formats::texture::Swizzle;

    #[test]
    fn a_bc_chain_from_a_first_level_reads_back_as_tight_rows_of_blocks() {
        // 64x64 BC7 (16-byte blocks of 4x4), 4 slices, 7 levels, the texture holding title levels 2.. (its level 0 is 2).
        let l = layout(64, 64, 4, 7, Swizzle::SW_64KB_S);
        let p = plain_layout(&l, 0, 2, 2, 0).expect("the texture's level 0 (title level 2: 16x16 texels)");
        assert_eq!((p.mip, p.slice, p.width, p.height, p.depth), (0, 0, 16, 16, 1));
        assert_eq!((p.row_pitch, p.rows, p.slice_pitch, p.size), (4 * 16, 4, 4 * 4 * 16, 4 * 4 * 16));
        assert_eq!((p.element_bytes, p.block, p.slices), (16, 4, 4));
        // Title level 4 is the texture's level 2: 4x4 texels, one block.
        let p = plain_layout(&l, 0, 2, 4, 3).expect("a smaller level, the last slice");
        assert_eq!((p.mip, p.width, p.height, p.row_pitch, p.rows, p.size), (2, 4, 4, 16, 1, 16));
        // A level under the 4x4 block still takes one block.
        let p = plain_layout(&l, 0, 0, 6, 0).expect("the 1x1 level");
        assert_eq!((p.width, p.height, p.row_pitch, p.rows, p.size), (1, 1, 16, 1, 16));
        assert_eq!(plain_layout(&l, 0, 0, 0, 0).unwrap().size, 16 * 16 * 16);
    }

    #[test]
    fn levels_below_the_first_or_past_the_last_and_slices_past_the_last_are_not_held() {
        let l = layout(64, 64, 2, 7, Swizzle::SW_64KB_S);
        assert_eq!(plain_layout(&l, 0, 3, 2, 0), Err(ReadError::NotHeld { level: 2, first: 3, levels: 4 }));
        assert_eq!(plain_layout(&l, 0, 3, 10, 0), Err(ReadError::NotHeld { level: 10, first: 3, levels: 4 }));
        assert_eq!(plain_layout(&l, 0, 0, 0, 2), Err(ReadError::NoSlice { slice: 2, slices: 2 }));
        let before = REFUSED[2].load(Relaxed);
        let _ = plain_layout(&l, 0, 3, 2, 0).unwrap_err().counted();
        assert_eq!(REFUSED[2].load(Relaxed), before + 1);
    }

    #[test]
    fn the_slices_of_a_level_join_in_order_into_one_image() {
        let l = layout(64, 64, 3, 7, Swizzle::SW_64KB_S);
        let planes: Vec<Plain> = (0..3)
            .map(|s| {
                let layout = plain_layout(&l, 0, 0, 1, s).unwrap();
                Plain { layout, bytes: vec![s as u8; layout.size as usize] }
            })
            .collect();
        let slice_bytes = planes[0].bytes.len();
        let img = join(planes).expect("an image");
        assert_eq!((img.width, img.height, img.depth, img.row_bytes, img.rows), (32, 32, 3, 8 * 16, 8));
        assert_eq!(img.bytes.len(), 3 * slice_bytes);
        assert_eq!((img.bytes[0], img.bytes[slice_bytes], img.bytes[2 * slice_bytes]), (0, 1, 2));
        assert!(join(Vec::new()).is_none());
    }
}
