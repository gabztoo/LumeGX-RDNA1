//! What the title asks its builder for, read out of its descriptions: plain numbers in, plain numbers out, nothing of
//! the card. The layouts are the builder library's (read in the title's code that fills them; the console's formats
//! as `larp-gpu/src/rt.rs` has them from the library's own programs).

use ash::vk;

/// Words of a batched build: +0 the tree's address, +8 the [`Inputs`], +32 the source of an update, +40 scratch memory,
/// +48 how many sizes are asked for, +56 where that list is.
pub const BUILD: usize = 20;
/// Words of a rehydration: D3D12's build description, so the same up to the scratch memory.
pub const REHYDRATE: usize = 12;
/// Words of one geometry.
pub const GEOMETRY: usize = 14;
/// Words of one asked size: its address, its kind.
pub const ASK: usize = 4;
/// `D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_COMPACTED_SIZE`.
pub const ASK_COMPACTED: u32 = 0;

/// Geometries in one tree, and descriptions in one call, at most: a count over it is no count.
pub const MOST_GEOMETRIES: u32 = 1 << 16;
pub const MOST_BUILDS: u32 = 4096;
/// Instances in one top level at most (the card's own limit is 2^24).
pub const MOST_INSTANCES: u32 = 1 << 20;

/// Why a tree is not built. The title is told nothing; rays do not find it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    Unreadable,
    /// An array of pointers to descriptions: the title does not use it.
    Layout,
    Count,
    /// Boxes with a program of the title's to hit them.
    Procedural,
    VertexFormat,
    IndexFormat,
    Alignment,
    /// Vertices or indices the card has no memory for, or that are not loaded yet.
    Missing,
    /// It takes the decoder, and there is none.
    NoDecoder,
    TooLarge,
    /// The trees' memory is full, or the list's.
    Memory,
}

impl Refused {
    pub fn text(self) -> &'static str {
        match self {
            Refused::Unreadable => "a description that cannot be read",
            Refused::Layout => "an array of pointers",
            Refused::Count => "a count that is none",
            Refused::Procedural => "procedural boxes",
            Refused::VertexFormat => "a vertex format trees are not built from",
            Refused::IndexFormat => "an index format trees are not built from",
            Refused::Alignment => "a misaligned address or stride",
            Refused::Missing => "vertices or indices that are not there",
            Refused::NoDecoder => "packed geometry, and the decoder is not compiled",
            Refused::TooLarge => "too large for the work memory",
            Refused::Memory => "no memory for the tree",
        }
    }
}

fn qword(w: &[u32], at: usize) -> u64 {
    u64::from(w[at]) | u64::from(w[at + 1]) << 32
}

/// The part of a description that says what the tree is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Inputs {
    pub top: bool,
    pub flags: u32,
    /// Instances, or geometries.
    pub count: u32,
    /// Where they are.
    pub from: u64,
}

/// D3D12's flag of a build that changes the tree at its source.
pub const UPDATE: u32 = 0x20;

/// The address a description builds at, and its inputs.
pub fn inputs(w: &[u32]) -> (u64, Result<Inputs, Refused>) {
    let (kind, flags, count, layout) = (w[2], w[3], w[4], w[5]);
    let i = Inputs { top: kind == 0, flags, count, from: qword(w, 6) };
    let most = if i.top { MOST_INSTANCES } else { MOST_GEOMETRIES };
    let read = if count > most {
        Err(Refused::Count)
    } else if layout != 0 && count > 0 {
        Err(Refused::Layout)
    } else {
        Ok(i)
    };
    (qword(w, 0), read)
}

/// How many sizes a batched build asks for, and where the list is.
pub fn asks(w: &[u32; BUILD]) -> (u32, u64) {
    (w[12], qword(w, 14))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vertices {
    /// The card reads them as they are.
    Plain(vk::Format),
    /// Positions of 8 bytes, scaled by a head in front of them: decoded to three floats first.
    Quantised,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Indices {
    None,
    Plain(vk::IndexType),
    /// The console's packed triangles: decoded to 16-bit indices first. `swap`: their first and last corner change
    /// places.
    Packed { swap: bool },
}

/// One geometry: triangles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Triangles {
    pub flags: vk::GeometryFlagsKHR,
    /// The title's 3x4 matrix, or 0.
    pub transform: u64,
    pub vertices: Vertices,
    pub vertex_at: u64,
    pub vertex_count: u32,
    pub stride: u32,
    pub indices: Indices,
    pub index_at: u64,
    /// Triangles.
    pub count: u32,
}

/// Bytes in front of quantised vertices: their head.
pub const HEAD: u64 = 32;

/// The card's format for a DXGI one, and the bytes of a component (its addresses' alignment).
fn vertex_format(dxgi: u32) -> Option<(Vertices, u32)> {
    use vk::Format as F;
    let plain = |f, part| (Vertices::Plain(f), part);
    Some(match dxgi {
        6 => plain(F::R32G32B32_SFLOAT, 4),
        10 => plain(F::R16G16B16A16_SFLOAT, 2),
        11 => plain(F::R16G16B16A16_UNORM, 2),
        13 => plain(F::R16G16B16A16_SNORM, 2),
        16 => (Vertices::Quantised, 4),
        24 => plain(F::A2B10G10R10_UNORM_PACK32, 4),
        28 => plain(F::R8G8B8A8_UNORM, 1),
        31 => plain(F::R8G8B8A8_SNORM, 1),
        34 => plain(F::R16G16_SFLOAT, 2),
        35 => plain(F::R16G16_UNORM, 2),
        37 => plain(F::R16G16_SNORM, 2),
        49 => plain(F::R8G8_UNORM, 1),
        51 => plain(F::R8G8_SNORM, 1),
        _ => return None,
    })
}

/// Every card format a tree may be built from here.
pub fn vertex_formats() -> impl Iterator<Item = vk::Format> {
    (0..64).filter_map(vertex_format).filter_map(|(v, _)| match v {
        Vertices::Plain(f) => Some(f),
        Vertices::Quantised => None,
    })
}

/// The geometry in `w`: +0 its kind (0 triangles), +4 flags, +8 the matrix, +16 index and vertex format, +24 index and
/// vertex count, +32 the indices, +40 the vertices, +48 the stride (15 bits; the next one swaps corners).
pub fn triangles(w: &[u32; GEOMETRY]) -> Result<Triangles, Refused> {
    if w[0] != 0 {
        return Err(Refused::Procedural);
    }
    let (vertices, part) = vertex_format(w[5]).ok_or(Refused::VertexFormat)?;
    let (index_count, vertex_count) = (w[6], w[7]);
    let (index_at, vertex_at) = (qword(w, 8), qword(w, 10));
    let stride = w[12] & 0x7FFF;
    let (indices, index_part) = match w[4] {
        0 => (Indices::None, 1),
        57 => (Indices::Plain(vk::IndexType::UINT16), 2),
        42 => (Indices::Plain(vk::IndexType::UINT32), 4),
        53 => (Indices::Packed { swap: w[12] & 0x8000 != 0 }, 4),
        _ => return Err(Refused::IndexFormat),
    };
    if stride % part != 0 || vertex_at % u64::from(part) != 0 || index_at % index_part != 0 {
        return Err(Refused::Alignment);
    }
    let count = if indices == Indices::None { vertex_count } else { index_count } / 3;
    Ok(Triangles {
        // (Opaque, and one call at most for a hit that is not: the same two bits.)
        flags: vk::GeometryFlagsKHR::from_raw(w[1] & 3),
        transform: qword(w, 2),
        vertices,
        vertex_at,
        vertex_count,
        stride,
        indices,
        index_at,
        // (No triangle has corners where there are none.)
        count: if vertex_count == 0 { 0 } else { count },
    })
}

impl Triangles {
    /// The title's memory its vertices are in: where, and how much.
    pub fn vertex_range(&self) -> (u64, u64) {
        let head = if self.vertices == Vertices::Quantised { HEAD } else { 0 };
        let bytes = match self.vertices {
            Vertices::Plain(f) => crate::desc::create::buffer_element(f).unwrap_or(4),
            Vertices::Quantised => 8,
        };
        let steps = u64::from(self.vertex_count.saturating_sub(1)) * u64::from(self.stride);
        (self.vertex_at.wrapping_sub(head), head + steps + bytes)
    }

    /// The bytes of its indices, where the card reads them as they are.
    pub fn index_bytes(&self) -> u64 {
        match self.indices {
            Indices::Plain(vk::IndexType::UINT32) => 12 * u64::from(self.count),
            Indices::Plain(_) => 6 * u64::from(self.count),
            _ => 0,
        }
    }
}

/// How the card is to build a tree the title asks for with `flags`. Every build is a whole one, into a tree of its own,
/// so nothing is kept for an update; and one the title updates (each frame, mostly) is built for a fast build, as are those
/// it asks that for.
pub fn build_flags(flags: u32) -> vk::BuildAccelerationStructureFlagsKHR {
    use vk::BuildAccelerationStructureFlagsKHR as F;
    let asked = F::from_raw(flags) & (F::PREFER_FAST_TRACE | F::PREFER_FAST_BUILD);
    let speed = if flags & UPDATE != 0 || asked == F::PREFER_FAST_BUILD { F::PREFER_FAST_BUILD } else { F::PREFER_FAST_TRACE };
    speed | F::from_raw(flags) & F::LOW_MEMORY
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(kind: u32, count: u32, layout: u32) -> [u32; BUILD] {
        let mut w = [0; BUILD];
        w[..8].copy_from_slice(&[0x1100, 0x45, kind, 0x26, count, layout, 0x2200, 0x46]);
        (w[12], w[14], w[15]) = (1, 0x3300, 0x47);
        w
    }

    #[test]
    fn a_build_is_read_as_the_title_fills_it() {
        let w = build(1, 3, 0);
        assert_eq!(inputs(&w), (0x45_0000_1100, Ok(Inputs { top: false, flags: 0x26, count: 3, from: 0x46_0000_2200 })));
        assert_eq!(asks(&w), (1, 0x47_0000_3300));
        assert!(inputs(&build(0, 3, 0)).1.unwrap().top);
        assert_eq!(inputs(&build(1, 3, 1)).1, Err(Refused::Layout));
        assert!(inputs(&build(0, 0, 1)).1.is_ok(), "a layout of nothing");
        assert_eq!(inputs(&build(1, u32::MAX, 0)).1, Err(Refused::Count));
        assert_eq!(inputs(&build(1, u32::MAX, 0)).0, 0x45_0000_1100, "whose name is refused is known");
    }

    fn geometry(index: u32, vertex: u32, stride: u32) -> [u32; GEOMETRY] {
        [0, 1, 0x40, 0x45, index, vertex, 31, 20, 0x100, 0x45, 0x200, 0x46, stride, 0]
    }

    #[test]
    fn a_geometry_the_card_reads_in_place() {
        let t = triangles(&geometry(57, 6, 24)).unwrap();
        let want = Triangles {
            flags: vk::GeometryFlagsKHR::OPAQUE,
            transform: 0x45_0000_0040,
            vertices: Vertices::Plain(vk::Format::R32G32B32_SFLOAT),
            vertex_at: 0x46_0000_0200,
            vertex_count: 20,
            stride: 24,
            indices: Indices::Plain(vk::IndexType::UINT16),
            index_at: 0x45_0000_0100,
            count: 10,
        };
        assert_eq!(t, want);
        assert_eq!(t.vertex_range(), (0x46_0000_0200, 19 * 24 + 12), "the last vertex ends with its position");
        assert_eq!(t.index_bytes(), 60);
        assert_eq!(triangles(&geometry(42, 6, 24)).unwrap().index_bytes(), 120);
        let none = triangles(&geometry(0, 10, 8)).unwrap();
        assert_eq!((none.count, none.index_bytes(), none.vertex_range().1), (6, 0, 19 * 8 + 8));
    }

    #[test]
    fn a_geometry_to_decode() {
        let t = triangles(&geometry(53, 16, 0x8000 | 8)).unwrap();
        assert_eq!((t.vertices, t.indices, t.stride, t.count), (Vertices::Quantised, Indices::Packed { swap: true }, 8, 10));
        assert_eq!(t.vertex_range(), (0x46_0000_0200 - 32, 32 + 19 * 8 + 8), "with the head in front");
        assert_eq!(triangles(&geometry(53, 16, 8)).unwrap().indices, Indices::Packed { swap: false });
    }

    #[test]
    fn what_the_card_would_not_read_is_refused() {
        let why = |w: [u32; GEOMETRY]| triangles(&w).unwrap_err();
        let mut boxes = geometry(0, 6, 12);
        boxes[0] = 1;
        assert_eq!(why(boxes), Refused::Procedural);
        assert_eq!(why(geometry(0, 2, 16)), Refused::VertexFormat);
        assert_eq!(why(geometry(41, 6, 12)), Refused::IndexFormat);
        assert_eq!(why(geometry(0, 6, 14)), Refused::Alignment);
        let mut at = geometry(42, 10, 8);
        at[8] = 0x102;
        assert_eq!(why(at), Refused::Alignment, "32-bit indices on 2 bytes");
        at[4] = 57;
        assert!(triangles(&at).is_ok(), "16-bit ones may lie there");
        let mut empty = geometry(57, 6, 12);
        empty[7] = 0;
        assert_eq!(triangles(&empty).unwrap().count, 0);
    }

    #[test]
    fn builds_keep_nothing_for_updates() {
        use vk::BuildAccelerationStructureFlagsKHR as F;
        assert_eq!(build_flags(0x7), F::PREFER_FAST_TRACE);
        assert_eq!(build_flags(0x25), F::PREFER_FAST_BUILD);
        assert_eq!(build_flags(0x12), F::PREFER_FAST_TRACE | F::LOW_MEMORY);
        assert_eq!((build_flags(0x8), build_flags(0xC)), (F::PREFER_FAST_BUILD, F::PREFER_FAST_TRACE), "never both");
    }
}
