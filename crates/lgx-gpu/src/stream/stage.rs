//! Landed read bytes to card copies: the regions a staged upload writes, the CPU detile that fills its staging slice,
//! and the regions of a card-to-card copy of kept levels. The console layout is detiled on the CPU
//! (`larp_formats::texture::Layout::detile`, the library `tex::image::stage` uses) into linear rows in a staging
//! slice, and the card copies them with `vkCmdCopyBufferToImage`. The work runs on the
//! thread that landed the read, never in the prologue.
//!
//! With `LGX_STREAM_UNTILE=1` ([`by_card`]) reads land in memory the card can read ([`super::spare`]), and the card
//! brings them into rows itself ([`crate::tex::untile`]): the CPU neither detiles nor copies them, and the upload holds
//! the read's memory until the card is past it. What the card's program cannot read goes the CPU's way as before.
//!
//! Everything but [`stage`] and [`StreamUpload`]'s slice is pure data and tested offline.

use std::sync::Arc;

use ash::vk;
use larp_formats::texture::{Dimension, Error, Layout};

use super::image::StreamImage;
use super::Premise;
use super::model::{CopyRange, Landed, Streamed};
use super::buffers::Memory;
use super::pieces;
use crate::tex::staging::Staging;
use crate::tex::untile;
use lgx_vk::untile::Piece;

/// Staging slice offsets of pieces are multiples of this (every element size up to 16 bytes divides it).
const PIECE_ALIGN: u64 = 16;

/// What a piece's regions need of the image: its first level's extent (the image holds levels `first..`), the
/// aspect, and whether it is a volume.
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    /// The image's level 0 (title level `first`).
    pub extent: vk::Extent3D,
    pub aspect: vk::ImageAspectFlags,
    pub three_d: bool,
    /// The title level the image's level 0 is.
    pub first: u32,
}

/// One piece in a staging slice: `rows` rows of `pitch` bytes at `at`, going to image level `mip`, layer `slice`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Item {
    pub level: u32,
    pub slice: u32,
    pub at: u64,
    pub pitch: u64,
    pub rows: u64,
    pub mip: u32,
    pub extent: vk::Extent3D,
}

/// Where each of `pieces` goes in one staging slice, and the slice's bytes. Pieces of levels before the image's
/// first are left out. Sizes follow the console layout (in elements: 4x4 blocks for compressed formats).
pub fn plan_items(layout: &Layout, shift: u32, shape: &Shape, pieces: &[(u32, u32)]) -> (Vec<Item>, u64) {
    let bytes = u64::from(layout.desc.element_bytes.max(1));
    let mut items = Vec::with_capacity(pieces.len());
    let mut total = 0u64;
    for &(level, slice) in pieces {
        let (Some(mip), Some(lm)) = (level.checked_sub(shape.first), level.checked_sub(shift)) else { continue };
        let Some(m) = layout.mips.get(lm as usize) else { continue };
        let dd = if shape.three_d { m.depth.max(1) } else { 1 };
        let pitch = u64::from(m.width.max(1)) * bytes;
        let rows = u64::from(m.height.max(1));
        let extent = vk::Extent3D {
            width: (shape.extent.width >> mip).max(1),
            height: (shape.extent.height >> mip).max(1),
            depth: if shape.three_d { (shape.extent.depth >> mip).max(1) } else { 1 },
        };
        items.push(Item { level, slice, at: total, pitch, rows, mip, extent });
        total = (total + pitch * rows * u64::from(dd)).next_multiple_of(PIECE_ALIGN);
    }
    (items, total)
}

/// The buffer-to-image regions of `items`, their data at `base` in the copy's buffer.
pub fn upload_regions(items: &[Item], shape: &Shape, base: u64) -> Vec<vk::BufferImageCopy> {
    items
        .iter()
        .map(|it| vk::BufferImageCopy {
            buffer_offset: base + it.at,
            buffer_row_length: 0,
            buffer_image_height: 0,
            image_subresource: vk::ImageSubresourceLayers { aspect_mask: shape.aspect, mip_level: it.mip, base_array_layer: it.slice, layer_count: 1 },
            image_offset: vk::Offset3D::default(),
            image_extent: it.extent,
        })
        .collect()
}

/// Detiles `items` out of `bytes`, which are the bytes `[offset, offset + bytes.len())` of the range's console
/// image, into `out` (`total` bytes of [`plan_items`]). A read from byte 0 is the image from its start; a read at an
/// offset is addressed from the start of each piece (`Layout::detile_at`: a piece begins on the layout's alignment),
/// so the bytes are read where they lie, with no copy.
pub fn detile_into(layout: &Layout, shift: u32, bytes: &[u8], offset: u64, items: &[Item], out: &mut [u8]) -> Result<(), Error> {
    for it in items {
        let lm = it.level - shift;
        let at = it.at as usize;
        let depth_pitch = (it.pitch * it.rows) as usize;
        // The whole image, or the prefix `bytes_from` names, goes by `detile` (every layout); a read that holds only
        // some pieces (one slice of an array from byte 0, or any read at an offset) by `detile_at`.
        if offset == 0 && bytes.len() as u64 >= layout.bytes_from(lm) {
            layout.detile(bytes, lm, it.slice, &mut out[at..], it.pitch as usize, depth_pitch)?;
        } else {
            let (start, _) = pieces::place(layout, lm, it.slice);
            let from = start.checked_sub(offset).ok_or(Error::TooSmall)? as usize;
            let part = bytes.get(from..).ok_or(Error::TooSmall)?;
            layout.detile_at(part, start, lm, it.slice, &mut out[at..], it.pitch as usize, depth_pitch)?;
        }
    }
    Ok(())
}

/// The regions of a card-to-card copy of the kept levels `range` (title levels) from an image whose level 0 is
/// title level `from_first` (and which has `from_mips` levels) into one from `into_first` (`into_mips`); `extent` is
/// `into`'s level 0. Levels either image does not hold are left out: the second result is false then.
pub fn copy_regions(range: &CopyRange, from: (u32, u32), into: (u32, u32), shape: &Shape) -> (Vec<vk::ImageCopy>, bool) {
    let mut whole = true;
    let regions = range
        .levels
        .clone()
        .filter_map(|level| {
            let (s, d) = (level.checked_sub(from.0), level.checked_sub(into.0));
            let (Some(s), Some(d)) = (s, d) else {
                whole = false;
                return None;
            };
            if s >= from.1 || d >= into.1 {
                whole = false;
                return None;
            }
            let sub = |mip| vk::ImageSubresourceLayers { aspect_mask: shape.aspect, mip_level: mip, base_array_layer: 0, layer_count: if shape.three_d { 1 } else { range.slices.max(1) } };
            Some(vk::ImageCopy {
                src_subresource: sub(s),
                src_offset: vk::Offset3D::default(),
                dst_subresource: sub(d),
                dst_offset: vk::Offset3D::default(),
                extent: vk::Extent3D {
                    width: (shape.extent.width >> d).max(1),
                    height: (shape.extent.height >> d).max(1),
                    depth: if shape.three_d { (shape.extent.depth >> d).max(1) } else { 1 },
                },
            })
        })
        .collect();
    (regions, whole)
}

/// What an upload op carries.
pub struct StreamUpload {
    pub from: From,
    /// Bytes staged, or read by the card.
    pub bytes: u64,
}

/// Where an upload's bytes come from.
pub enum From {
    /// Linear rows in staging memory, and the regions that copy them into the image.
    Rows { staging: Staging, regions: Vec<vk::BufferImageCopy> },
    /// The read's own memory, console order, and the pieces the card makes of it.
    Tiled { _memory: Memory, pieces: Vec<Piece> },
}

/// Whether the card untiles streamed textures where their reads landed (`LGX_STREAM_UNTILE`).
pub fn by_card() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on("LGX_STREAM_UNTILE") && crate::tex::untile::untiler().is_some())
}

/// What the card is to make of a landed read: its pieces, the (level, slice) pieces they are, and whether the read cut
/// one or brought levels before the image's first.
#[derive(Debug)]
pub struct Tiled {
    pub pieces: Vec<Piece>,
    pub done: Vec<(u32, u32)>,
    pub misplaced: bool,
}

/// [`cut`] for the card: the bytes `[offset, offset + len)` of a range's image lie at card address `at`. `None`: the
/// card's program cannot read this layout, and the CPU detiles it.
#[allow(clippy::too_many_arguments)]
pub fn cut_tiled(layout: &Layout, shift: u32, shape: &Shape, new: (u32, u32), offset: u64, len: u64, at: u64, image: vk::Image) -> Option<Tiled> {
    if layout.desc.samples > 1 {
        return None;
    }
    let first = shape.first.checked_sub(shift)?;
    let mut held = pieces::held(layout, shift, new, offset, len);
    let before = held.pieces.len();
    held.pieces.retain(|&(level, _)| level >= shape.first);
    let misplaced = held.misplaced || held.pieces.len() != before;
    let mips = untile::runs(held.pieces.iter().map(|&(level, slice)| (level - shift, slice)).collect());
    let pieces = untile::pieces_from(layout, at.checked_sub(offset)?, image, shape.extent, shape.aspect, &mips, first)?;
    Some(Tiled { pieces, done: held.pieces, misplaced })
}

impl StreamUpload {
    /// What the staging cap counts ([`super::recorder::STAGING_BUDGET`]).
    pub fn staged_bytes(&self) -> u64 {
        self.bytes
    }
}

/// What cutting a read of bytes into whole pieces and staging them gave.
pub struct Cut {
    /// The staged pieces, none if no piece was whole (nothing to upload).
    pub upload: Option<StreamUpload>,
    /// The (level, slice) pieces it holds.
    pub pieces: Vec<(u32, u32)>,
    /// A piece was cut by the read, or lay before the texture's first level.
    pub misplaced: bool,
}

/// Why a read could not be staged.
#[derive(Debug, PartialEq, Eq)]
pub enum CutError {
    /// The staging memory was refused.
    Staging,
    /// A piece did not detile.
    Detile,
}

/// Cuts the bytes `[offset, offset + bytes.len())` of a range's image into the whole pieces of levels `new.0..new.1`
/// at or above `first` (the texture's first level), and detiles them into a staging slice. `layout` is made from
/// title level `shift`.
pub fn cut(layout: &Layout, shift: u32, shape: &Shape, first: u32, new: (u32, u32), offset: u64, bytes: &[u8]) -> Result<Cut, CutError> {
    let mut held = pieces::held(layout, shift, new, offset, bytes.len() as u64);
    let before = held.pieces.len();
    held.pieces.retain(|&(level, _)| level >= first);
    let misplaced = held.misplaced || held.pieces.len() != before;
    if held.pieces.is_empty() {
        return Ok(Cut { upload: None, pieces: Vec::new(), misplaced });
    }
    let (items, total) = plan_items(layout, shift, shape, &held.pieces);
    let Some(staging) = (total > 0).then(|| Staging::new(total)).flatten() else { return Err(CutError::Staging) };
    // SAFETY: the staging slice maps `total` bytes of host memory that nothing else names until it is recorded.
    let out = unsafe { std::slice::from_raw_parts_mut(staging.ptr, total as usize) };
    if let Err(e) = detile_into(layout, shift, bytes, offset, &items, out) {
        crate::obj::once!(
            warn,
            "lgx stream: a landed read did not detile: {e:?} (read {} bytes at {offset:#x}; layout {:?} {}x{} {} levels {} slices, {} bytes, levels {}..{} of the change)",
            bytes.len(),
            layout.desc.dimension,
            layout.desc.width,
            layout.desc.height,
            layout.desc.mips,
            layout.slices,
            layout.size,
            new.0,
            new.1
        );
        return Err(CutError::Detile);
    }
    let regions = upload_regions(&items, shape, staging.offset);
    UPLOADS_STAGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    STAGED_BYTES.fetch_add(total, std::sync::atomic::Ordering::Relaxed);
    Ok(Cut { upload: Some(StreamUpload { from: From::Rows { staging, regions }, bytes: total }), pieces: held.pieces, misplaced })
}

/// Stages a landed read: cuts it into whole pieces by `layout` (a layout made from title level
/// `shift`), detiles them into a staging slice, and reports to the model, which queues the upload. The image is
/// placed here, if it is not yet (the first use). A texture with no card image, no piece, or no staging: the model
/// is told ([`Streamed::unstaged`], or [`Streamed::detiled`] with no upload).
pub fn stage(model: &Streamed<StreamImage, StreamUpload>, mut landed: Landed<StreamImage>, layout: &Arc<Layout>, shift: u32) {
    let Some(shape) = landed.texture.shape() else { return model.unstaged(landed) };
    let (handle, offset, new, len, first) = (landed.handle, landed.offset, landed.new, landed.bytes().len(), landed.texture.first());
    let tiled = landed.card().zip(landed.texture.card()).and_then(|(at, img)| cut_tiled(layout, shift, &shape, new, offset, len as u64, at, img.image));
    let cut = match tiled {
        Some(Tiled { pieces, done, misplaced }) => {
            let bytes: u64 = pieces.iter().map(|p| p.place.bytes()).sum();
            let memory = if pieces.is_empty() { None } else { landed.take_memory() };
            BY_CARD.fetch_add(u64::from(memory.is_some()), std::sync::atomic::Ordering::Relaxed);
            BY_CARD_BYTES.fetch_add(bytes, std::sync::atomic::Ordering::Relaxed);
            Ok(Cut { upload: memory.map(|_memory| StreamUpload { from: From::Tiled { _memory, pieces }, bytes }), pieces: done, misplaced })
        }
        None => cut(layout, shift, &shape, first, new, offset, landed.bytes()),
    };
    match cut {
        Err(_) => model.unstaged(landed),
        Ok(Cut { upload, pieces, misplaced }) => {
            if misplaced {
                model.premise(Premise::Place, || {
                    format!(
                        "handle {handle:#x}: a read of {len:#x} bytes at {offset:#x} holds levels {}..{} of its change in part, or levels before its texture's first ({first})",
                        new.0, new.1
                    )
                });
            }
            model.detiled(landed, pieces, upload);
        }
    }
}

/// Uploads the card untiles where the read landed, and their bytes as rows.
pub static BY_CARD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static BY_CARD_BYTES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Uploads staged, and their bytes.
pub static UPLOADS_STAGED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static STAGED_BYTES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether `layout` is a volume.
pub fn is_volume(layout: &Layout) -> bool {
    layout.desc.dimension == Dimension::Tex3d
}

#[cfg(test)]
mod tests {
    use super::super::pieces::place;
    use super::super::pieces::tests::layout;
    use super::*;
    use larp_formats::texture::Swizzle;

    fn shape(w: u32, h: u32, first: u32) -> Shape {
        Shape { extent: vk::Extent3D { width: w, height: h, depth: 1 }, aspect: vk::ImageAspectFlags::COLOR, three_d: false, first }
    }

    /// Regions of a 2D BC7 chain from `first`, several slices: offsets, row lengths and extents from the layout.
    #[test]
    fn regions_of_a_2d_bc_chain_from_first_with_several_slices() {
        // The title texture is 512x512 BC7 with 8 levels and 3 slices; the card image holds levels 2.. (128x128).
        let l = layout(512, 512, 3, 8, Swizzle::SW_64KB_S);
        let sh = shape(128, 128, 2);
        let pieces: Vec<(u32, u32)> = (2..8).flat_map(|v| (0..3).map(move |s| (v, s))).collect();
        let (items, total) = plan_items(&l, 0, &sh, &pieces);
        assert_eq!(items.len(), 18);
        // Level 2 is 128x128 texels = 32x32 blocks of 16 bytes.
        let it = items[0];
        assert_eq!((it.level, it.slice, it.mip), (2, 0, 0));
        assert_eq!((it.at, it.pitch, it.rows), (0, 32 * 16, 32));
        assert_eq!(it.extent, vk::Extent3D { width: 128, height: 128, depth: 1 });
        // The next piece follows, 16-aligned; slices of one level in order.
        assert_eq!(items[1].at, 32 * 16 * 32);
        assert_eq!((items[1].slice, items[2].slice), (1, 2));
        // Level 3: 64x64 texels, 16x16 blocks.
        let l3 = items[3];
        assert_eq!((l3.level, l3.mip, l3.pitch, l3.rows), (3, 1, 16 * 16, 16));
        assert_eq!(l3.extent, vk::Extent3D { width: 64, height: 64, depth: 1 });
        // A 1-texel level is one block (4x4 texels), but its copy extent is 1x1 texels.
        let last = items[17];
        assert_eq!((last.level, last.mip), (7, 5));
        assert_eq!((last.pitch, last.rows), (16, 1));
        assert_eq!(last.extent, vk::Extent3D { width: 4, height: 4, depth: 1 });
        assert!(items.windows(2).all(|w| w[1].at >= w[0].at + w[0].pitch * w[0].rows && w[1].at % 16 == 0));
        let regions = upload_regions(&items, &sh, 4096);
        assert_eq!(regions.len(), 18);
        assert_eq!(regions[0].buffer_offset, 4096);
        assert_eq!(regions[1].buffer_offset, 4096 + items[1].at);
        assert_eq!(regions[4].image_subresource.mip_level, 1);
        assert_eq!(regions[4].image_subresource.base_array_layer, 1);
        assert!(regions.iter().all(|r| r.buffer_row_length == 0 && r.image_subresource.layer_count == 1));
        assert!(total >= items[17].at + 16);
        // Pieces before the image's first level are left out.
        let (early, _) = plan_items(&l, 0, &sh, &[(0, 0), (1, 1), (2, 0)]);
        assert_eq!(early.len(), 1);
    }

    /// A layout made from level `shift` names title levels from it.
    #[test]
    fn a_shifted_layout_maps_title_levels_to_its_own() {
        let l = layout(128, 128, 1, 6, Swizzle::SW_64KB_S);
        let sh = shape(128, 128, 2);
        let (items, _) = plan_items(&l, 2, &sh, &[(2, 0), (3, 0)]);
        assert_eq!(items.iter().map(|i| (i.level, i.mip)).collect::<Vec<_>>(), [(2, 0), (3, 1)]);
        assert_eq!(items[0].pitch, 32 * 16, "layout level 0 is 128 texels: 32 blocks");
    }

    /// A part of the image at an offset detiles to what was tiled in .
    #[test]
    fn a_read_at_an_offset_detiles_to_the_rows_that_were_tiled() {
        let l = layout(256, 256, 3, 7, Swizzle::SW_64KB_S);
        let sh = shape(256, 256, 0);
        let (items, total) = plan_items(&l, 0, &sh, &[(0, 2), (1, 1)]);
        let mut tiled = vec![0u8; l.size as usize];
        let mut want = vec![0u8; total as usize];
        for (n, it) in items.iter().enumerate() {
            let rows = (it.pitch * it.rows) as usize;
            let linear: Vec<u8> = (0..rows).map(|i| (i * 7 + n * 13) as u8).collect();
            l.tile(&mut tiled, it.level, it.slice, &linear, it.pitch as usize, rows).expect("tiles");
            want[it.at as usize..it.at as usize + rows].copy_from_slice(&linear);
        }
        // The read that brings level 1 slice 1 alone, at its place.
        let (a, b) = place(&l, 1, 1);
        let it = items[1];
        let part = [Item { at: 0, ..it }];
        let mut out = vec![0u8; (it.pitch * it.rows) as usize];
        detile_into(&l, 0, &tiled[a as usize..b as usize], a, &part, &mut out).expect("detiles a part");
        assert_eq!(out, want[it.at as usize..it.at as usize + out.len()]);
        // The whole image from byte 0 gives both pieces.
        let mut all = vec![0u8; total as usize];
        detile_into(&l, 0, &tiled, 0, &items, &mut all).expect("detiles the whole");
        for it in &items {
            let n = (it.pitch * it.rows) as usize;
            assert_eq!(all[it.at as usize..it.at as usize + n], want[it.at as usize..it.at as usize + n]);
        }
        // Too few bytes at offset 0 is an error, not a read past them.
        assert_eq!(detile_into(&l, 0, &tiled[..64], 0, &items, &mut all), Err(Error::TooSmall));
    }

    /// The card's pieces of a read take the rows the CPU makes of it: for every mode it can read, a chain read whole,
    /// from a layout made from a later level, into an image that begins later still, and slices read alone.
    #[test]
    fn the_card_takes_the_rows_the_cpu_makes() {
        const AT: u64 = 0x10_0000_0000;
        let mut seen = 0;
        for swizzle in [Swizzle::LINEAR, Swizzle::SW_4KB_S, Swizzle::SW_64KB_S, Swizzle::SW_64KB_D] {
            let l = layout(512, 256, 3, 8, swizzle);
            let tiled: Vec<u8> = (0..l.size).map(|i| (i.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 56) as u8).collect();
            for (shift, first) in [(0, 0), (0, 2), (1, 1), (1, 3)] {
                let sh = shape(512 >> (first - shift), 256 >> (first - shift), first);
                let new = (first, 8 + shift);
                let slice = place(&l, first - shift, 1);
                for (offset, end) in [(0, l.size), slice] {
                    let part = &tiled[offset as usize..end as usize];
                    let t = cut_tiled(&l, shift, &sh, new, offset, end - offset, AT, vk::Image::null()).expect("a mode the card reads");
                    let mut cpu = pieces::held(&l, shift, new, offset, end - offset);
                    cpu.pieces.retain(|p| p.0 >= first);
                    assert_eq!(t.done, cpu.pieces);
                    for p in &t.pieces {
                        let (c, sub) = (p.place, p.copy.image_subresource);
                        let cell = 1u64 << (c.logs >> 17);
                        for z in 0..sub.layer_count {
                            let (items, total) = plan_items(&l, shift, &sh, &[(sub.mip_level + first, sub.base_array_layer + z)]);
                            let mut rows = vec![0; total as usize];
                            detile_into(&l, shift, part, offset, &items, &mut rows).expect("detiles");
                            assert_eq!((p.copy.image_extent.width, p.copy.image_extent.height), (items[0].extent.width, items[0].extent.height));
                            for (y, x) in (0..c.size[1]).flat_map(|y| (0..c.size[0]).map(move |x| (y, x))) {
                                let from = (c.source(x, y, z) - AT) as usize;
                                let to = (u64::from(y) * items[0].pitch + u64::from(x) * cell) as usize;
                                assert!(part[from..from + cell as usize] == rows[to..to + cell as usize], "{swizzle:?} {sub:?} {x},{y}");
                                seen += 1;
                            }
                        }
                    }
                }
            }
        }
        assert!(seen > 50_000, "{seen}");
        // An image that begins before the layout does is not the card's.
        assert!(cut_tiled(&layout(64, 64, 1, 4, Swizzle::SW_64KB_S), 2, &shape(64, 64, 1), (1, 4), 0, 1 << 16, AT, vk::Image::null()).is_none());
    }

    /// The "TooSmall" of the first boot run: an array's read from byte 0 that holds only the first slice's levels
    /// (`bytes_from` of an array is its whole size) is cut into pieces and detiles by them.
    #[test]
    fn a_read_from_byte_0_holding_one_slice_of_an_array_detiles_by_its_pieces() {
        let l = layout(256, 256, 4, 7, Swizzle::SW_64KB_S);
        let sh = shape(256, 256, 0);
        let (items, total) = plan_items(&l, 0, &sh, &[(0, 0), (3, 0)]);
        let mut tiled = vec![0u8; l.size as usize];
        let mut want = vec![0u8; total as usize];
        for (n, it) in items.iter().enumerate() {
            let rows = (it.pitch * it.rows) as usize;
            let linear: Vec<u8> = (0..rows).map(|i| (i * 5 + n * 11) as u8).collect();
            l.tile(&mut tiled, it.level, it.slice, &linear, it.pitch as usize, rows).expect("tiles");
            want[it.at as usize..it.at as usize + rows].copy_from_slice(&linear);
        }
        // The read: slice 0's chain, from byte 0 to the end of its level 0.
        let (_, end) = place(&l, 0, 0);
        assert!(end < l.size && end < l.bytes_from(0), "a part of the image, not all of it");
        let mut out = vec![0u8; total as usize];
        detile_into(&l, 0, &tiled[..end as usize], 0, &items, &mut out).expect("detiles the part from byte 0");
        assert_eq!(out, want);
    }

    #[test]
    fn a_copy_of_kept_levels_maps_title_levels_into_each_images_own() {
        let sh = shape(128, 128, 1);
        let range = CopyRange { levels: 3..6, slices: 4 };
        // from holds title levels 2..8 (first 2, 6 mips), into holds 1..8 (first 1, 7 mips); `into` level 0 is title level 1.
        let sh_into = Shape { extent: vk::Extent3D { width: 128, height: 128, depth: 1 }, ..sh };
        let (r, whole) = copy_regions(&range, (2, 6), (1, 7), &sh_into);
        assert!(whole);
        assert_eq!(r.len(), 3);
        assert_eq!((r[0].src_subresource.mip_level, r[0].dst_subresource.mip_level), (1, 2));
        assert_eq!((r[2].src_subresource.mip_level, r[2].dst_subresource.mip_level), (3, 4));
        assert_eq!(r[0].src_subresource.layer_count, 4);
        assert_eq!(r[0].extent, vk::Extent3D { width: 32, height: 32, depth: 1 }, "into's level 2: 128 >> 2");
        // A level the source never held is left out and the copy is not whole.
        let (r, whole) = copy_regions(&CopyRange { levels: 1..3, slices: 1 }, (2, 6), (1, 7), &sh_into);
        assert_eq!((r.len(), whole), (1, false));
        // A level past the source's chain too.
        let (r, whole) = copy_regions(&CopyRange { levels: 8..10, slices: 1 }, (2, 6), (1, 7), &sh_into);
        assert_eq!((r.len(), whole), (0, false));
    }
}
