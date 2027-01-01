//! The instances of a top level: 64 bytes each, laid out alike for the title and for the card, but for the bottom level's
//! address, which is the title's name for it.

/// Words 0 to 11 the 3x4 transform, 12 the id and the mask (top byte), 13 the hit group offset and the flags (top byte),
/// 14 and 15 the bottom level's address.
pub type Instance = [u32; 16];

/// `VkGeometryInstanceFlagBitsKHR` (as D3D12's): opaque whatever the geometry says, and its opposite.
const FORCE_OPAQUE: u32 = 4;
const FORCE_NO_OPAQUE: u32 = 8;

/// Why rays do not find an instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hidden {
    /// The title left it empty.
    Empty,
    /// No tree of ours has the name in it.
    Unknown,
    /// Its transform holds something that is no number, or puts it all in a plane.
    Transform,
}

impl Hidden {
    pub fn text(self) -> &'static str {
        match self {
            Hidden::Empty => "names no tree",
            Hidden::Unknown => "names a tree that is not here",
            Hidden::Transform => "a transform that is none",
        }
    }
}

/// `i` as the card takes it; `find` gives the address of the tree the title calls so. One that cannot be shown keeps its
/// place, as programs count instances, and gets mask 0 and no tree; why, then. A bad transform also becomes the
/// identity, so that the card computes nothing from it.
pub fn rewrite(i: &mut Instance, find: impl FnOnce(u64) -> Option<u64>) -> Option<Hidden> {
    let at = u64::from(i[14]) | u64::from(i[15]) << 32;
    let why = if at == 0 {
        Some(Hidden::Empty)
    } else if !usable(&std::array::from_fn(|k| f32::from_bits(i[k]))) {
        for (k, w) in i[..12].iter_mut().enumerate() {
            *w = if k % 5 == 0 { 1f32.to_bits() } else { 0 };
        }
        Some(Hidden::Transform)
    } else {
        None
    };
    let tree = if why.is_none() { find(at) } else { None };
    // (The title can set the top bits of the flags, which are none of the card's.)
    let mut flags = i[13] >> 24 & 0xF;
    if flags & FORCE_OPAQUE != 0 {
        flags &= !FORCE_NO_OPAQUE;
    }
    i[13] = i[13] & 0x00FF_FFFF | flags << 24;
    let to = tree.unwrap_or(0);
    (i[14], i[15]) = (to as u32, (to >> 32) as u32);
    if tree.is_some() {
        return None;
    }
    i[12] &= 0x00FF_FFFF;
    Some(why.unwrap_or(Hidden::Unknown))
}

/// Whether the 3x4 transform `t` (rows) has only numbers in it, and an inverse, which the card needs to turn the ray.
pub fn usable(t: &[f32; 12]) -> bool {
    let m = t.map(f64::from);
    let det = m[0] * (m[5] * m[10] - m[6] * m[9]) - m[1] * (m[4] * m[10] - m[6] * m[8]) + m[2] * (m[4] * m[9] - m[5] * m[8]);
    // (Of 32-bit numbers in 64 bits: no product here overflows, and only a true 0 or one next to it comes out as 0.)
    t.iter().all(|v| v.is_finite()) && det != 0.0
}

/// The title's `count` instances at `at`; empty ones where they cannot be read.
pub fn read(at: u64, count: u32) -> Vec<Instance> {
    let mut out = vec![[0; 16]; count as usize];
    if !super::read(at, &mut out) {
        crate::rec::skips::count("tree", "instances that cannot be read");
        out.fill([0; 16]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn title(flags: u32, of: u64) -> Instance {
        let f = f32::to_bits;
        [f(2.0), 0, 0, f(10.0), 0, f(3.0), 0, f(20.0), 0, 0, f(4.0), f(30.0), 0x00AB_CDEF | 0x7F << 24, 0x0012_3456 | flags << 24, of as u32, (of >> 32) as u32]
    }

    #[test]
    fn a_known_tree_takes_the_names_place_and_nothing_else_changes() {
        let mut i = title(0xC1, 0x45_0000_1100);
        let mut asked = 0;
        let seen = rewrite(&mut i, |at| {
            asked = at;
            Some(0x2_3456_7800)
        });
        assert_eq!((seen, asked), (None, 0x45_0000_1100));
        let mut want = title(0x01, 0x2_3456_7800);
        assert_eq!(i, want, "of the flags only the card's four are left");
        // Opaque and not opaque at once is not allowed on the card.
        want = title(0x4, 0x100);
        i = title(0xC, 0x45_0000_1100);
        rewrite(&mut i, |_| Some(0x100));
        assert_eq!(i, want);
    }

    #[test]
    fn what_cannot_be_shown_is_hidden_in_its_place() {
        let hidden = |mut i: Instance, found: Option<u64>| {
            let seen = rewrite(&mut i, |_| found);
            assert_eq!((i[12], i[14], i[15]), (0x00AB_CDEF, 0, 0), "mask 0, no tree, the id as it was");
            (seen, i)
        };
        let (seen, i) = hidden(title(0, 0x45_0000_1100), None);
        assert_eq!((seen, &i[..12]), (Some(Hidden::Unknown), &title(0, 0)[..12]));
        assert_eq!(hidden(title(0, 0), Some(0x100)).0, Some(Hidden::Empty), "nothing is looked for");
        let one = 1f32.to_bits();
        let identity = [one, 0, 0, 0, 0, one, 0, 0, 0, 0, one, 0];
        for (k, bad) in [(3, f32::NAN), (0, f32::INFINITY), (5, 0.0)] {
            let mut t = title(0, 0x45_0000_1100);
            t[k] = bad.to_bits();
            let (seen, i) = hidden(t, Some(0x100));
            assert_eq!((seen, &i[..12]), (Some(Hidden::Transform), &identity[..]));
        }
    }

    #[test]
    fn a_transform_needs_an_inverse() {
        assert!(usable(&[1e-12, 0.0, 0.0, 0.0, 0.0, 1e-12, 0.0, 0.0, 0.0, 0.0, 1e-12, 0.0]), "small is not flat");
        assert!(usable(&[0.0, -1.0, 0.0, 5.0, 1.0, 0.0, 0.0, 5.0, 0.0, 0.0, -1.0, 5.0]), "turned and mirrored");
        assert!(!usable(&[1.0, 2.0, 3.0, 0.0, 2.0, 4.0, 6.0, 0.0, 0.0, 0.0, 1.0, 0.0]), "two rows on one line");
    }
}
