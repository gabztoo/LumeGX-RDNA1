//! The (level, slice) pieces of a texture a landed read holds whole, by the console layout: where each level of each
//! slice lies in the range's image, and which of them lie inside the bytes a read brought. Pure; tested against
//! `larp_formats::texture` layouts.

use larp_formats::texture::{Dimension, Layout};

/// Where `layout` puts level `level` of slice `slice`: `[start, end)` of the range's image. A level in the mip tail
/// takes the tail's block.
pub fn place(layout: &Layout, level: u32, slice: u32) -> (u64, u64) {
    let m = &layout.mips[level as usize];
    let start = u64::from(slice) * layout.slice_size + m.offset;
    let extent = match m.tail {
        Some(_) => layout.alignment,
        None => u64::from(m.pitch) * u64::from(m.rows) * u64::from(layout.desc.element_bytes),
    };
    (start, start + extent)
}

/// The whole pieces a read holds, and whether it cut one.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub pieces: Vec<(u32, u32)>,
    pub misplaced: bool,
}

/// The pieces of levels `new.0..new.1` that the bytes `[offset, offset + len)` of the range's image hold whole.
/// `shift` is the title level the layout's level 0 is (a layout made from level `shift`). A buffer of the whole image
/// holds every level of it, whatever its kind. A part of the image is cut by the levels' places, which needs the
/// layout's slices one after the other, each with every level of it: not a volume, thick, or of several samples.
pub fn held(layout: &Layout, shift: u32, new: (u32, u32), offset: u64, len: u64) -> Held {
    let mut held = Held::default();
    let three_d = layout.desc.dimension == Dimension::Tex3d;
    let end = offset.saturating_add(len);
    let whole = offset == 0 && len >= layout.size;
    if !whole && (layout.thick || three_d || layout.desc.samples != 1) {
        held.misplaced = true;
        return held;
    }
    let slices = if three_d { 1 } else { layout.slices };
    let levels = new.0.max(shift)..new.1.min(layout.desc.mips + shift);
    if whole {
        held.pieces.reserve_exact(levels.len() * slices as usize);
    }
    for level in levels {
        for slice in 0..slices {
            if whole {
                held.pieces.push((level, slice));
                continue;
            }
            let (a, b) = place(layout, level - shift, slice);
            if a >= offset && b <= end {
                held.pieces.push((level, slice));
            } else if a < end && b > offset {
                held.misplaced = true;
            }
        }
    }
    held.misplaced |= held.pieces.is_empty();
    held
}

/// Slices of one level that follow each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub level: u32,
    pub slice: u32,
    pub count: u32,
}

/// `pieces` joined into runs of consecutive slices of a level, in (level, slice) order.
pub fn runs(pieces: &[(u32, u32)]) -> Vec<Run> {
    let sorted = if pieces.is_sorted() {
        std::borrow::Cow::Borrowed(pieces)
    } else {
        let mut v = pieces.to_vec();
        v.sort_unstable();
        std::borrow::Cow::Owned(v)
    };
    let mut out = Vec::with_capacity(sorted.len().min(16));
    let mut at = 0;
    while let Some(&(level, slice)) = sorted.get(at) {
        at += 1;
        let mut last = slice;
        while let Some(&(l, s)) = sorted.get(at) {
            if l != level || s - last > 1 {
                break;
            }
            last = s;
            at += 1;
        }
        out.push(Run { level, slice, count: last - slice + 1 });
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use larp_formats::texture::{Desc, Swizzle};

    /// A BC7 (16-byte elements, 4x4 blocks) layout.
    pub(crate) fn layout(width: u32, height: u32, slices: u32, mips: u32, swizzle: Swizzle) -> Layout {
        let desc = Desc { dimension: Dimension::Tex2d, width, height, depth: slices, mips, element_bytes: 16, block: 4, samples: 1, swizzle };
        Layout::new(&desc).expect("a BC7 layout")
    }

    #[test]
    fn a_level_in_the_tail_takes_the_tail_block_and_the_others_their_rows() {
        let l = layout(1024, 1024, 1, 11, Swizzle::SW_64KB_S);
        let (a, b) = place(&l, 0, 0);
        assert_eq!(b - a, 256 * 256 * 16, "level 0: 256x256 blocks of 16 bytes");
        let tail = l.first_tail_mip;
        assert!(tail < 11, "a 64 KiB layout of 1024x1024 BC7 has a tail");
        for level in tail..11 {
            assert_eq!(place(&l, level, 0), place(&l, tail, 0), "level {level}");
            assert_eq!(place(&l, level, 0).1 - place(&l, level, 0).0, l.alignment);
        }
    }

    #[test]
    fn a_whole_buffer_holds_every_level_brought_and_none_other() {
        let l = layout(256, 256, 3, 7, Swizzle::SW_64KB_S);
        let h = held(&l, 0, (2, 9), 0, l.size);
        let want: Vec<(u32, u32)> = (2..7).flat_map(|v| (0..3).map(move |s| (v, s))).collect();
        assert_eq!(h, Held { pieces: want, misplaced: false });
    }

    #[test]
    fn a_part_holds_the_levels_inside_it_and_says_one_it_cuts() {
        let l = layout(2048, 2048, 1, 12, Swizzle::SW_64KB_S);
        let small = l.bytes_from(4);
        let h = held(&l, 0, (4, 12), 0, small);
        assert_eq!(h.pieces, (4..12).map(|v| (v, 0)).collect::<Vec<_>>());
        assert!(!h.misplaced);
        let (a, b) = place(&l, 3, 0);
        assert_eq!(held(&l, 0, (0, 4), a, b - a), Held { pieces: vec![(3, 0)], misplaced: false });
        assert_eq!(held(&l, 0, (0, 4), a, b - a - 1), Held { pieces: vec![], misplaced: true });
        assert_eq!(held(&l, 0, (0, 3), 0, small), Held { pieces: vec![], misplaced: true });
    }

    #[test]
    fn a_shifted_layout_names_title_levels_from_its_shift() {
        let full = layout(1024, 1024, 1, 11, Swizzle::SW_64KB_S);
        let shifted = layout(256, 256, 1, 9, Swizzle::SW_64KB_S);
        let h = held(&shifted, 2, (2, 11), 0, shifted.size);
        assert_eq!(h.pieces, (2..11).map(|v| (v, 0)).collect::<Vec<_>>());
        let (a, b) = place(&shifted, 3, 0);
        assert_eq!(held(&shifted, 2, (5, 6), a, b - a).pieces, [(5, 0)]);
        assert_eq!(place(&shifted, 3, 0).1 - place(&shifted, 3, 0).0, place(&full, 5, 0).1 - place(&full, 5, 0).0);
    }

    #[test]
    fn a_part_of_a_volume_is_never_cut() {
        let desc = Desc { dimension: Dimension::Tex3d, width: 64, height: 64, depth: 16, mips: 4, element_bytes: 4, block: 1, samples: 1, swizzle: Swizzle::SW_64KB_S };
        let l = Layout::new(&desc).expect("a volume layout");
        assert_eq!(held(&l, 0, (0, 4), 0, l.size).pieces, (0..4).map(|v| (v, 0)).collect::<Vec<_>>());
        assert_eq!(held(&l, 0, (0, 4), 0, l.size - 1), Held { pieces: vec![], misplaced: true });
    }

    #[test]
    fn pieces_join_into_runs_of_slices_that_follow_each_other() {
        let r = runs(&[(3, 2), (1, 0), (3, 0), (3, 1), (1, 1), (3, 4), (1, 1)]);
        let run = |level, slice, count| Run { level, slice, count };
        assert_eq!(r, [run(1, 0, 2), run(3, 0, 3), run(3, 4, 1)]);
        assert!(runs(&[]).is_empty());
    }
}
