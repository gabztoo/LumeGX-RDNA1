//! The records as the Vulkan layer's stream has them (a card without mesh shaders): what a group writes, and where.
//!
//! The stream gives a dispatch a run of records, and the draw after it one instance a group, whose number counts from the
//! start of the stream's half. So a program is told two addresses ([`super::super::vulkan::Target`]): the half's, and that of
//! the number of the dispatch's first group. Its record lies at `half + (first + group) * stream_bytes`, and has
//!
//! * the primitives, each a dword of three corners (10 bits each, all 0: culled) with its own values behind it;
//! * the vertices, from a multiple of 16 bytes on, each with its dwords side by side, halves two to a dword.
//!
//! Side by side, as the draw reads three vertices at any place for each triangle: four dwords come with one load, from one or
//! two lines of the cache. No counts go in. The program culls every primitive first and those that name a vertex nobody
//! writes, so the corners alone say what is drawn. How far the draw has to go the program tells the draw itself ([`count`]).

use super::MeshRecordLayout;
use crate::emit::bitcode::{Attr, Bin, Cast, Term, V, pred};
use crate::emit::shader::Shader;
use crate::emit::vulkan;

impl MeshRecordLayout {
    /// The draw's number of vertices lies this many bytes before the number of the first group.
    pub const VERTICES_BEFORE_FIRST: u32 = 16;

    /// Dwords of a primitive: its corners and its own values.
    pub fn stream_primitive(&self) -> u32 {
        1 + self.prim_components.len() as u32
    }

    /// Dwords of a vertex.
    pub fn stream_vertex(&self) -> u32 {
        self.planes()
    }

    /// The dword of vertex 0.
    pub(crate) fn stream_vertices_at(&self) -> u32 {
        (self.max_primitives * self.stream_primitive()).next_multiple_of(4)
    }

    /// Bytes of a group's record: a multiple of 16, which the stream counts in.
    pub fn stream_bytes(&self) -> u32 {
        4 * (self.stream_vertices_at() + self.max_vertices * self.stream_vertex()).next_multiple_of(4)
    }

    /// The dword of primitive or vertex 0, and the dwords of each. A primitive's first are its corners.
    pub(crate) fn stream_item(&self, primitive: bool) -> (u32, u32) {
        if primitive { (0, self.stream_primitive()) } else { (self.stream_vertices_at(), self.stream_vertex()) }
    }
}

/// The address that push words `word` and the one behind it hold.
pub(crate) fn pushed_address(s: &mut Shader, word: u32) -> V {
    let (b, i64t) = (s.entry, s.m.int(64));
    let (lo, hi) = (vulkan::pushed(s, word), vulkan::pushed(s, word + 1));
    let (lo, hi) = (s.m.cast(b, Cast::ZExt, lo, i64t), s.m.cast(b, Cast::ZExt, hi, i64t));
    let by = s.m.int_const(i64t, 32);
    let hi = s.m.bin(b, Bin::Shl, hi, by);
    s.m.bin(b, Bin::Or, lo, hi)
}

/// Has the draw go as far as primitive `prim`, which this lane wrote, unless it is `culled`: one atomic maximum for the wave's
/// lanes together, none where they all culled theirs. A draw of empty groups then has no vertices at all. Gives the block to go
/// on in.
pub(crate) fn count(s: &mut Shader, block: usize, prim: V, culled: V) -> usize {
    let (i1, i32t, i64t) = (s.t.i1, s.t.i32, s.m.int(64));
    let (zero, one, three) = (s.m.i32(0), s.m.i32(1), s.m.i32(3));
    let end = s.m.bin(block, Bin::Add, prim, one);
    let end = s.m.bin(block, Bin::Mul, end, three);
    let end = s.m.select(block, culled, zero, end);
    // (3: the largest, 1: of numbers without a sign)
    let (largest, unsigned) = (s.m.i8(3), s.m.i8(1));
    let end = s.op(block, "waveActiveOp.i32", Attr::NoUnwind, i32t, 119, &[end, largest, unsigned]);
    let first = s.op(block, "waveIsFirstLane", Attr::NoUnwind, i1, 110, &[]);
    let any = s.m.cmp(block, pred::NE, end, zero);
    let tells = s.m.bin(block, Bin::And, first, any);
    let (then, join) = (s.m.new_block(), s.m.new_block());
    s.m.terminate(block, Term::CondBr(tells, then, join));
    let place = vulkan::target().expect("a Vulkan target").place_word;
    let at = pushed_address(s, place);
    let back = s.m.int_const(i64t, -i64::from(MeshRecordLayout::VERTICES_BEFORE_FIRST));
    let at = s.m.bin(then, Bin::Add, at, back);
    let good = s.m.bool(true);
    let draw = vulkan::address(s, then, at, good, 0);
    let (most, none) = (s.m.i32(7), s.m.undef(i32t));
    s.op(then, "atomicBinOp.i32", Attr::NoUnwind, i32t, 78, &[draw, most, zero, none, none, end]);
    s.m.terminate(then, Term::Br(join));
    join
}
