//! `v_cmp_class_f32` by one compare of the bits, for the DXIL emitter (`LARP_CLASS_SHORT`).
//!
//! The instruction tests a value for up to ten kinds of number, named by the bits of its second
//! operand (`Lower::compare` has them), and in general the emitter works out the value's kind
//! first. The title asks four things only, each the same for both signs: whether the value is
//! infinite, no number, either, or neither. Without its sign, an f32's bits are in the order of
//! its magnitude: every finite value below infinity, every NaN above. So one compare of integers
//! answers each. Not `isinf` or `isnan`, nor a compare of floats, which a compiler may take to be
//! false.

use super::{Fields, Inst, Operand, pred};

/// An f32's bits but the sign.
pub(in crate::emit) const MAGNITUDE: u32 = 0x7FFF_FFFF;
/// The bits of infinity.
const INFINITY: u32 = 0x7F80_0000;

/// How the magnitude's bits compare with a number, for the kinds in `mask`: the predicate and
/// the number. `None` for any other mask than the title's four.
pub(in crate::emit) fn by_bits(mask: u32) -> Option<(u8, u32)> {
    match mask {
        0x003 => Some((pred::IUGT, INFINITY)), // signalling and quiet NaN
        0x204 => Some((pred::EQ, INFINITY)),   // -infinity, +infinity
        0x207 => Some((pred::IUGE, INFINITY)), // all four of these
        0x1F8 => Some((pred::IULT, INFINITY)), // the other six
        _ => None,
    }
}

/// [`by_bits`] for the test `inst`, in a program that takes it so ([`crate::emit::class_short_of`])
/// and where the instruction itself holds the mask, unchanged.
pub(super) fn short(inst: &Inst) -> Option<(u8, u32)> {
    let Fields::Valu(v) = &inst.fields else {
        return None;
    };
    if !crate::emit::class_short() || v.sdwa.is_some() || (v.abs | v.neg) >> 1 & 1 != 0 {
        return None;
    }
    match *v.src.get(1)? {
        Operand::Literal(mask) => by_bits(mask),
        // (the inline constants 0 to 64)
        Operand::Const(code @ 128..=192) => by_bits(u32::from(code) - 128),
        _ => None,
    }
}
