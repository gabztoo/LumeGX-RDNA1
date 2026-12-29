//! The walk of the tiled light's programs (`TL_PS_*`) over the lights of a pixel's cells, bounded by what
//! the title's data can hold and by nothing else (`parts::Part::LightWalk`).
//!
//! Three loops in one another: the words of the light volume from a cell's first to its last, the bits of a
//! word, a light's clip planes. The first two numbers and the last come from memory, 16 and 8 bits wide,
//! and records nobody wrote yet can say anything; so each loop had our iteration limit
//! (`lower::LOOP_LIMIT`) and the nest one more, beside the loop's own test. AMD's compiler has made a loop
//! that never ends of such a pair of tests, in the shadow masks that walk the same data (there the shaders
//! are our own HLSL and have the bounds here).
//!
//! The volume has slices 0 to 12, the first of them the cell's range, so words 0 to [`LAST_WORD`]. A record
//! has room for [`PLANES`] planes. With the last word and the count of planes held to these the tests the
//! title wrote end every loop, whatever the memory says: [`Walk::passes`] has the most passes of each, and
//! the lowering counts none of them.
//!
//! Only this shape, found on the IR's values; a program with any other loop beside it is not changed:
//!
//! * words: `s_cmp_gt_u32 next, last` leaves, `next` a first-lane read plus 1, which the next pass
//!   reads; `last` one lane's read of a value reduced by `v_max_u32`;
//! * bits: `s_cmp_eq_u32 bits, bit` leaves, `bit` 1 shifted by the lowest bit's place in `bits`; the next
//!   pass has the two's `s_xor_b32`;
//! * planes: `s_cmp_ge_u32 n, count` leaves, `n` counting from 0 by 1; `count` some word's top 8 bits.

use std::collections::HashMap;

use crate::gfx10::{Fields, Operand};
use crate::ir::{Exit, Inst, Program, Reg, Value};

/// The last word of a cell's lights.
const LAST_WORD: u32 = 11;
/// The clip planes a light's record has room for (32 bytes each, from 0x90 to 0x1f0).
const PLANES: u32 = 11;

#[derive(Debug, Default)]
pub(super) struct Walk {
    /// Values that are read as no more than this.
    pub most: HashMap<Value, u32>,
    /// By header, the most passes of each loop then.
    pub passes: HashMap<usize, u32>,
}

struct Find<'a> {
    p: &'a Program,
    made: HashMap<Value, (usize, usize)>,
}

fn scalar(inst: &Inst, k: usize) -> Option<Value> {
    let Fields::Sop { src, .. } = &inst.fields else { return None };
    match src.get(k)? {
        Operand::Scalar { code, dwords: 1 } => inst.read(Reg::S(*code)),
        _ => None,
    }
}

fn is_const(inst: &Inst, k: usize, n: u8) -> bool {
    let (Fields::Sop { src, .. } | Fields::Valu(crate::gfx10::Valu { src, .. })) = &inst.fields else { return false };
    src.get(k) == Some(&Operand::Const(128 + n))
}

impl<'a> Find<'a> {
    fn inst(&self, v: Value) -> Option<&'a Inst> {
        let &(b, i) = self.made.get(&v)?;
        Some(&self.p.blocks[b].insts[i])
    }

    /// The instruction `name` that makes `v`.
    fn by(&self, v: Value, name: &str) -> Option<&'a Inst> {
        self.inst(v).filter(|i| i.name() == name)
    }

    /// The one vector register `inst` reads.
    fn vector(inst: &Inst) -> Option<Value> {
        let mut read = inst.reads.iter().filter(|r| matches!(r.0, Reg::V(_)));
        let v = read.next()?.1;
        read.next().is_none().then_some(v)
    }

    /// The compare that leaves the loop at `header` when it holds, and the block of the back edge.
    fn leaves(&self, header: usize, back: impl Fn(usize) -> bool) -> Option<(&'a Inst, usize)> {
        let mut latches = self.p.blocks[header].preds.iter().filter(|&&q| back(q));
        let &latch = latches.next()?;
        if latches.next().is_some() {
            return None;
        }
        // (The copies for the next pass can stand in a block of their own on the way back.)
        let (mut to, mut at) = (header, latch);
        while !matches!(self.p.blocks[at].exit, Exit::Branch { .. }) {
            let &[before] = self.p.blocks[at].preds.as_slice() else { return None };
            if before == header {
                return None;
            }
            (to, at) = (at, before);
        }
        let l = &self.p.blocks[at];
        let Exit::Branch { taken, not_taken } = l.exit else { return None };
        if (taken == to) == (not_taken == to) {
            return None;
        }
        let branch = l.insts.last()?;
        // (Taken while the compare does not hold.)
        if branch.name() != if taken == to { "s_cbranch_scc0" } else { "s_cbranch_scc1" } {
            return None;
        }
        Some((self.inst(branch.read(Reg::Scc)?)?, latch))
    }

    /// What the join `v` at `header` takes from the back edge of `latch`.
    fn again(&self, header: usize, latch: usize, v: Value) -> Option<Value> {
        let h = &self.p.blocks[header];
        let join = h.phis.iter().find(|f| f.value == v)?;
        let at = h.preds.iter().position(|&q| q == latch)?;
        join.args.get(at).copied()
    }

    /// `v` under copies from a scalar register to a vector one.
    fn copied(&self, v: Value) -> Value {
        match self.by(v, "v_mov_b32") {
            Some(i) if matches!(&i.fields, Fields::Valu(f) if matches!(f.src[..], [Operand::Scalar { .. }])) => {
                i.reads.iter().find(|r| matches!(r.0, Reg::S(_)) && r.0 != Reg::S(126) && r.0 != Reg::S(127)).map_or(v, |r| r.1)
            }
            _ => v,
        }
    }

    fn words(&self, header: usize, cmp: &Inst, latch: usize) -> Option<Value> {
        if cmp.name() != "s_cmp_gt_u32" {
            return None;
        }
        let (next, last) = (scalar(cmp, 0)?, scalar(cmp, 1)?);
        let step = self.by(next, "s_add_i32").filter(|i| is_const(i, 1, 1))?;
        let lane = Self::vector(self.by(scalar(step, 0)?, "v_readfirstlane_b32")?)?;
        if self.copied(self.again(header, latch, lane)?) != next {
            return None;
        }
        let read = self.by(last, "v_readlane_b32")?;
        self.by(Self::vector(read)?, "v_max_u32")?;
        Some(last)
    }

    fn bits(&self, header: usize, cmp: &Inst, latch: usize) -> Option<()> {
        if cmp.name() != "s_cmp_eq_u32" {
            return None;
        }
        let (mut bits, mut bit) = (scalar(cmp, 0)?, scalar(cmp, 1)?);
        if self.by(bits, "s_lshl_b32").is_some() {
            std::mem::swap(&mut bits, &mut bit);
        }
        let shift = self.by(bit, "s_lshl_b32").filter(|i| is_const(i, 0, 1))?;
        let mut place = scalar(shift, 1)?;
        if let Some(low) = self.by(place, "s_and_b32").filter(|i| is_const(i, 1, 31)) {
            place = scalar(low, 0)?;
        }
        if scalar(self.by(place, "s_ff1_i32_b32")?, 0)? != bits {
            return None;
        }
        let lane = Self::vector(self.by(bits, "v_readfirstlane_b32")?)?;
        let left = self.by(self.copied(self.again(header, latch, lane)?), "s_xor_b32")?;
        let (a, b) = (scalar(left, 0)?, scalar(left, 1)?);
        ((a, b) == (bits, bit) || (a, b) == (bit, bits)).then_some(())
    }

    fn planes(&self, header: usize, cmp: &Inst, latch: usize) -> Option<Value> {
        if cmp.name() != "s_cmp_ge_u32" {
            return None;
        }
        let (n, count) = (scalar(cmp, 0)?, scalar(cmp, 1)?);
        let join = scalar(self.by(n, "s_add_i32").filter(|i| is_const(i, 1, 1))?, 0)?;
        if self.again(header, latch, join)? != n {
            return None;
        }
        let h = &self.p.blocks[header];
        let join = h.phis.iter().find(|f| f.value == join)?;
        for (&arg, _) in join.args.iter().zip(&h.preds).filter(|&(_, &q)| q != latch) {
            self.by(arg, "s_mov_b32").filter(|i| is_const(i, 0, 0))?;
        }
        self.by(count, "s_lshr_b32").filter(|i| is_const(i, 1, 24))?;
        Some(count)
    }
}

/// The walk of `p`, whose loops have these `headers`; `back(header, block)`: whether `block`'s edge to it is
/// a back edge. None: some loop has another shape, or there is not one loop of words and one of bits.
pub(super) fn find(p: &Program, headers: &[usize], back: impl Fn(usize, usize) -> bool) -> Option<Walk> {
    let mut made = HashMap::new();
    for (b, block) in p.blocks.iter().enumerate() {
        for (i, inst) in block.insts.iter().enumerate() {
            for &(_, v) in &inst.writes {
                made.insert(v, (b, i));
            }
        }
    }
    let f = Find { p, made };
    let mut walk = Walk::default();
    let (mut words, mut bits) = (0, 0);
    for &h in headers {
        let (cmp, latch) = f.leaves(h, |q| back(h, q))?;
        if let Some(last) = f.words(h, cmp, latch) {
            words += 1;
            walk.most.insert(last, LAST_WORD);
            walk.passes.insert(h, LAST_WORD + 1);
        } else if f.bits(h, cmp, latch).is_some() {
            bits += 1;
            // (An empty word, which the title does not enter with, takes a pass more.)
            walk.passes.insert(h, 33);
        } else {
            let count = f.planes(h, cmp, latch)?;
            walk.most.insert(count, PLANES);
            walk.passes.insert(h, PLANES);
        }
    }
    (words == 1 && bits == 1).then_some(walk)
}

/// A small program with the three loops: the last word in `v1` (from 0), the count of planes in the high
/// byte of `v2`, the bits of every word in `v3` (not 0); the rounds of the innermost loop come out in `v0`.
#[cfg(test)]
pub(super) fn small_program() -> Vec<u32> {
    const V: u32 = 256;
    let sop1 = |op: u32, dst: u32, a: u32| 0xBE80_0000 | dst << 16 | op << 8 | a;
    let sop2 = |op: u32, dst: u32, a: u32, b: u32| 0x8000_0000 | op << 23 | dst << 16 | b << 8 | a;
    let mov = |dst: u32, a: u32| 0x7E00_0200 | dst << 17 | a;
    let first_lane = |dst: u32, v: u32| 0x7E00_0400 | dst << 17 | (V + v);
    // `s_cmp_<op> a, b`, and to `head` while it does not hold.
    let until = |code: &mut Vec<u32>, op: u32, a: u32, b: u32, head: usize| {
        code.push(0xBF00_0000 | op << 16 | b << 8 | a);
        code.push(0xBF84_0000 | (head as i64 - code.len() as i64 - 1) as u32 & 0xFFFF);
    };
    let mut code = vec![
        0x14 << 25 | 6 << 17 | 1 << 9 | 128, // v_max_u32 v6, 0, v1
        0xD760_0000 | 20,                    // v_readlane_b32 s20, v6, 0
        (V + 6) | 128 << 9,
        first_lane(28, 2),
        sop2(0x20, 27, 28, 128 + 24), // s_lshr_b32
        mov(7, 128),
        mov(0, 128),
    ];
    let words = code.len();
    code.extend([first_lane(21, 7), sop2(0x02, 22, 21, 129), mov(7, 22), mov(5, V + 3)]);
    let bits = code.len();
    // s_ff1_i32_b32, s_lshl_b32; the planes' count from 0.
    code.extend([first_lane(23, 5), sop1(0x13, 24, 23), sop2(0x1E, 25, 129, 24), sop1(0x03, 26, 128)]);
    let planes = code.len();
    code.extend([0x25 << 25 | 129, sop2(0x02, 26, 26, 129)]); // v0 += 1
    until(&mut code, 9, 26, 27, planes);
    code.extend([sop2(0x12, 29, 23, 25), mov(5, 29)]);
    until(&mut code, 6, 23, 25, bits);
    until(&mut code, 8, 22, 20, words);
    code
}

/// What [`small_program`] gives with its loops bounded.
#[cfg(test)]
pub(super) fn small_program_gives(last: u32, planes: u32, word: u32) -> u32 {
    (last.min(LAST_WORD) + 1) * word.count_ones() * (planes >> 24).clamp(1, PLANES)
}
