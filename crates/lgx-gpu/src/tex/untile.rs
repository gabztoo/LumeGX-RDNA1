//! Title textures from their console bytes to their card images by the card alone (`LGX_CARD_UNTILE`, off by default):
//! which can go so, and the pieces ([`lgx_vk::untile`]) each is cut into. The console reads a texture where it lies
//! when a list runs; so does this, in the prologue of the first submission after the title wrote it. Nothing is read by
//! a processor (card memory mapped for it is a thousand times slower to read than RAM), nothing is staged, and no
//! submission waits for another thread.
//!
//! **What may go so:** only memory that stays the card's for the run ([`TitleMemory::permanent`]). A texture may be
//! released between its write and the prologue, and its pages with it: other memory goes the processor's way
//! (`image::stage`), which survives that.
//!
//! **Packing.** Slices of one mip that follow each other are one dispatch and one copy region, all mips and textures
//! of a prologue share one pass, and rows are as short as they can be.
//!
//! [`TitleMemory::permanent`]: crate::mem::title::TitleMemory::permanent

use std::ops::Range;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use ash::vk;
use larp_formats::texture::{Dimension, Layout};
use lgx_vk::untile::{Piece, Place, SCRATCH, Untiler};

/// Textures, bytes and dispatches the card untiled.
pub static TEXTURES: AtomicU64 = AtomicU64::new(0);
pub static BYTES: AtomicU64 = AtomicU64::new(0);
pub static PIECES: AtomicU64 = AtomicU64::new(0);

pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    cfg!(test) || *ON.get_or_init(|| larp_core::switch::on("LGX_CARD_UNTILE"))
}

/// The program, made at its first use; none if the card refused it.
pub fn untiler() -> Option<&'static Untiler> {
    static U: OnceLock<Option<Untiler>> = OnceLock::new();
    U.get_or_init(|| {
        let made = Untiler::new(&crate::host::vk()?.dev);
        if let Err(e) = &made {
            tracing::warn!(error = %e, "lgx tex: no untiling on the card; textures go through the processor");
        }
        made.ok()
    })
    .as_ref()
}

/// Whether the card can read a texture of `layout`: its mode has no XOR and it is small enough to address.
pub fn reads(layout: &Layout) -> bool {
    place(layout, 0, 0, 0).is_some()
}

/// All of mip `mip` of the slices from `slice` on (a volume: the mip whole), of a texture at `va`; its `size[2]` is one
/// slice (or the volume's depth) and its rows are packed.
pub fn place(layout: &Layout, va: u64, mip: u32, slice: u32) -> Option<Place> {
    let m = layout.mips.get(mip as usize)?;
    let bits = layout.places()?;
    let element = layout.desc.element_bytes.trailing_zeros();
    // The elements of a cell lie together: x has the lowest address bits up to 4 bytes in every mode.
    let cell = element.max(2);
    let shift = cell - element;
    let tail = m.tail.map_or([0; 3], |t| [t.x, t.y, t.z]);
    let block = layout.block.map(|b| b.trailing_zeros());
    if (0..shift).any(|i| bits[0] >> (4 * i) & 15 != element + i) || tail[0] & ((1 << shift) - 1) != 0 || block[0] < shift {
        return None;
    }
    let cells = m.width.div_ceil(1 << shift);
    let row = cells << cell;
    Some(Place {
        src: va + layout.start(mip, slice)?,
        dst: 0,
        bits: [bits[0] >> (4 * shift), bits[1], bits[2]],
        logs: Place::logs([block[0] - shift, block[1], block[2]], layout.alignment.trailing_zeros(), cell),
        size: [cells, m.height, m.depth],
        pitch: m.pitch >> block[0],
        from: [tail[0] >> shift, tail[1], 0],
        tail_z: tail[2],
        slab: u32::try_from(layout.slab_bytes(mip)?).ok()?,
        row,
        plane: row.checked_mul(m.height)?,
    })
}

/// The pieces that bring `mips` (mip, slices) of the texture at `va` to `image`, whose mip 0 is `extent`: none above
/// [`SCRATCH`] bytes. `None`: one of them cannot go so.
pub fn pieces(layout: &Layout, va: u64, image: vk::Image, extent: vk::Extent3D, aspect: vk::ImageAspectFlags, mips: &[(u32, Range<u32>)]) -> Option<Vec<Piece>> {
    pieces_from(layout, va, image, extent, aspect, mips, 0)
}

/// [`pieces`] for an image whose mip 0 is the layout's mip `first`. `mips` are the layout's; none is before it.
pub fn pieces_from(layout: &Layout, va: u64, image: vk::Image, extent: vk::Extent3D, aspect: vk::ImageAspectFlags, mips: &[(u32, Range<u32>)], first: u32) -> Option<Vec<Piece>> {
    let volume = layout.desc.dimension == Dimension::Tex3d;
    let texels = layout.desc.block;
    let mut out = Vec::with_capacity(mips.len());
    for (mip, slices) in mips.iter().cloned() {
        let mut p = place(layout, va, mip, slices.start)?;
        let mip = mip.checked_sub(first)?;
        let depth = if volume { p.size[2] } else { slices.len() as u32 };
        let (row, plane, rows) = (u64::from(p.row), u64::from(p.plane), p.size[1]);
        // As many slices at once as fit, or else as many rows of one.
        let (many, high) = if plane <= SCRATCH { ((SCRATCH / plane) as u32, rows) } else { (1, (SCRATCH / row) as u32) };
        let y = p.from[1];
        let [w, h] = [extent.width, extent.height].map(|v| (v >> mip).max(1));
        let across = (p.row / layout.desc.element_bytes) * texels;
        for z in (0..depth).step_by(many as usize) {
            let n = many.min(depth - z);
            for top in (0..rows).step_by(high as usize) {
                let tall = high.min(rows - top);
                p.size = [p.size[0], tall, n];
                p.from = [p.from[0], y + top, z];
                p.plane = p.row * tall;
                let copy = vk::BufferImageCopy {
                    buffer_offset: 0,
                    buffer_row_length: across,
                    buffer_image_height: tall * texels,
                    image_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: aspect,
                        mip_level: mip,
                        base_array_layer: if volume { 0 } else { slices.start + z },
                        layer_count: if volume { 1 } else { n },
                    },
                    image_offset: vk::Offset3D { x: 0, y: (top * texels) as i32, z: if volume { z as i32 } else { 0 } },
                    image_extent: vk::Extent3D { width: w, height: (tall * texels).min(h.saturating_sub(top * texels)), depth: if volume { n } else { 1 } },
                };
                out.push(Piece { image, place: p, copy });
            }
        }
    }
    Some(out)
}

/// `(mip, slice)` subresources as mips with runs of slices.
pub fn runs(mut subs: Vec<(u32, u32)>) -> Vec<(u32, Range<u32>)> {
    subs.sort_unstable();
    let mut out: Vec<(u32, Range<u32>)> = Vec::new();
    for (mip, slice) in subs {
        match out.last_mut() {
            Some((m, r)) if *m == mip && r.end == slice => r.end += 1,
            _ => out.push((mip, slice..slice + 1)),
        }
    }
    out
}

/// Records `pieces` of `textures` textures, and counts them.
pub fn record(untiler: &Untiler, cb: vk::CommandBuffer, textures: u64, pieces: &mut [Piece]) {
    TEXTURES.fetch_add(textures, Ordering::Relaxed);
    PIECES.fetch_add(pieces.len() as u64, Ordering::Relaxed);
    BYTES.fetch_add(pieces.iter().map(|p| p.place.bytes()).sum(), Ordering::Relaxed);
    untiler.record(cb, pieces);
}

#[cfg(test)]
mod tests;
