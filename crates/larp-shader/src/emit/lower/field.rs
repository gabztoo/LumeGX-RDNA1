//! Signed bit fields at a fixed place (`v_bfe_i32`, `s_bfe_i32`), for the DXIL emitter
//! (`LARP_FIELD_SHORT`).
//!
//! The field is moved up to the top of the word and back down by a shift that repeats the sign, where
//! the general form (`Lower::bfe`) masks it in between.

use super::{Bin, Lower, Operand, V};

/// The shifts, left and then right with the sign, that read `width` bits from bit `off` (its low 5
/// bits) as a signed number. A field that reaches past bit 31 takes its sign there. `None` for
/// no bits.
pub(in crate::emit) fn shifts(off: u32, width: u32) -> Option<(u32, u32)> {
    let off = off & 31;
    match width {
        0 => None,
        w if w >= 32 - off => Some((0, off)),
        w => Some((32 - off - w, 32 - w)),
    }
}

/// The 32 bits an operand of an instruction holds itself.
fn fixed(op: Option<&Operand>) -> Option<u32> {
    match *op? {
        Operand::Literal(x) => Some(x),
        Operand::Const(code) => crate::resource::inline(code),
        _ => None,
    }
}

/// [`shifts`] for `v_bfe_i32` with these operands: the place and the width in the low 5 bits of each.
pub(super) fn of_vector(src: &[Operand]) -> Option<(u32, u32)> {
    let (off, width) = (fixed(src.get(1))?, fixed(src.get(2))?);
    if crate::emit::field_short() { shifts(off, width & 31) } else { None }
}

/// [`shifts`] for `s_bfe_i32`: the place in bits 0 to 4 of the second operand, the width in bits 16 to 22.
pub(super) fn of_scalar(src: &[Operand]) -> Option<(u32, u32)> {
    let at = fixed(src.get(1))?;
    if crate::emit::field_short() { shifts(at, at >> 16 & 0x7F) } else { None }
}

impl Lower<'_> {
    /// The field of `x` that [`shifts`] gave `left` and `right` for.
    pub(super) fn signed_field(&mut self, x: V, (left, right): (u32, u32)) -> V {
        let c = self.cur;
        let (left, right) = (self.s.m.i32(left), self.s.m.i32(right));
        let x = self.s.m.bin(c, Bin::Shl, x, left);
        self.s.m.bin(c, Bin::AShr, x, right)
    }
}
