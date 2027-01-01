//! Typed buffer accesses (`buffer_*_format_*`, `tbuffer_*`) kept safe on GFX12. A typed access can hang the card when
//! its element lies past the stride, or its address is not aligned to the element. The card's typed access is used
//! only when:
//! 1. the FORMAT exists on GFX12;
//! 2. base, stride and offset are aligned to the element (at most 4 bytes), and the element fits the stride;
//! 3. there is no swizzle and no ADD_TID;
//! 4. OOB_SELECT is 0 or 1 (index check).
//!
//! [`safe`] is that rule over a descriptor's words, for the code that writes descriptors. In programs, [`gate`] tests it
//! on the descriptor an access is about to use and puts [`NO_RECORDS`] in its place where it fails, and [`flat`] makes
//! an access by byte offset one through an unstrided descriptor, every part of the address rounded down to the element.

use crate::enc::{Asm, EncError, Mods, Src};

type R = Result<(), EncError>;

/// Word 1: the swizzle bits of either generation. Word 3: ADD_TID_ENABLE and OOB_SELECT's high bit.
const SWIZZLE: u32 = 0xC000_0000;
const ADD_TID: u32 = 1 << 23;
const OOB_HIGH: u32 = 2 << 28;
const OOB: u32 = 3 << 28;

/// Word 3 of [`NO_RECORDS`]: 32_UINT, OOB_SELECT 1, x read and the other channels 0.
const SAFE_W3: u32 = 4 | 20 << 12 | 1 << 28;

/// The descriptor of a refused access: no records, so loads read 0 in every channel and stores are dropped.
pub const NO_RECORDS: [u32; 4] = [0, 0, 0, SAFE_W3];

/// Bytes of one element per GFX12 buffer format: (first format, bytes - 1), ascending.
const SIZES: [(u32, u32); 6] = [(1, 0), (7, 1), (20, 3), (48, 7), (58, 11), (61, 15)];

/// Bytes of one element of GFX12 buffer format `format`; `None` where GFX12 has no such format.
pub fn element_bytes(format: u32) -> Option<u32> {
    if !(1..=63).contains(&format) {
        return None;
    }
    SIZES.iter().rev().find(|s| format >= s.0).map(|s| s.1 + 1)
}

/// Whether the card can take a typed access by index at `offset` bytes in the element through the descriptor `v`.
pub fn safe(v: [u32; 4], offset: u32) -> bool {
    element_bytes(v[3] >> 12 & 0x7F).is_some_and(|bytes| safe_element(v, bytes, offset))
}

/// The same for elements known to be of `bytes`, on any card: GFX10 has other format numbers than [`element_bytes`]
/// goes by (four channels are 56 to 77 there), and only 0 is no format on both.
pub fn safe_element(v: [u32; 4], bytes: u32, offset: u32) -> bool {
    let stride = v[1] >> 16 & 0x3FFF;
    v[3] >> 12 & 0x7F != 0
        && v[1] & SWIZZLE == 0
        && v[3] & (ADD_TID | OOB_HIGH) == 0
        && (v[0] | stride | offset) & (bytes.min(4) - 1) == 0
        && (stride == 0 || bytes + offset <= stride)
}

/// SGPRs for one access: a 4-aligned group for the descriptor, and four for the work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Temps {
    pub rsrc: u16,
    pub work: [u16; 4],
}

impl Temps {
    /// `s[t..t+8]`.
    pub fn at(t: u16) -> Temps {
        Temps { rsrc: t, work: [t + 4, t + 5, t + 6, t + 7] }
    }

    /// Among the SGPRs `free` marks; `None` where they hold no aligned group and four more.
    /// `own`: the access's own descriptor where nothing reads it later, changed in place when no other group is free.
    pub fn among(free: &[bool; 106], own: Option<u16>) -> Option<Temps> {
        let mut free = *free;
        let rsrc = (0..26u16).rev().map(|q| 4 * q).find(|&q| (q..q + 4).all(|r| free[usize::from(r)])).or(own)?;
        free[usize::from(rsrc)..usize::from(rsrc) + 4].fill(false);
        let mut rest = (0..106u16).rev().filter(|&r| free[usize::from(r)]);
        Some(Temps { rsrc, work: [rest.next()?, rest.next()?, rest.next()?, rest.next()?] })
    }

    fn rsrc(self) -> [Src; 4] {
        [0, 1, 2, 3].map(|k| Src::s(self.rsrc + k))
    }

    fn work(self) -> [Src; 4] {
        self.work.map(Src::s)
    }
}

/// Puts [`NO_RECORDS`] in the place of the descriptor in `t.rsrc` where [`safe`] refuses it for `offset`; SCC kept.
pub(crate) fn gate(a: &mut Asm, t: Temps, offset: u32) -> R {
    let [bad, x, scc, last] = t.work();
    let [w0, w1, w2, w3] = t.rsrc();
    let (zero, one) = (Src::int(0), Src::int(1));
    a.sop2("s_cselect_b32", scc, one, zero)?;
    // 1: the format is 1-63; `last` is the element's bytes - 1.
    a.sop2("s_bfe_u32", x, w3, Src::lit(12 | 7 << 16))?;
    a.sop2("s_add_co_u32", bad, x, Src::int(-1))?;
    a.sopc("s_cmp_gt_u32", bad, Src::int(62))?;
    a.sop2("s_cselect_b32", bad, one, zero)?;
    for (k, &(first, value)) in SIZES.iter().enumerate().skip(1) {
        a.sopc("s_cmp_ge_u32", x, Src::int(first as i32))?;
        a.sop2("s_cselect_b32", last, Src::int(value as i32), if k == 1 { zero } else { last })?;
    }
    // 3 and 4.
    a.sop2("s_and_b32", x, w3, Src::lit(ADD_TID | OOB_HIGH))?;
    a.sop2("s_or_b32", bad, bad, x)?;
    a.sop2("s_and_b32", x, w1, Src::lit(SWIZZLE))?;
    a.sop2("s_or_b32", bad, bad, x)?;
    // 2: the low bits of base, stride and offset, then the element against the stride (stride 0 - 1 passes).
    a.sop2("s_lshr_b32", x, w1, Src::int(16))?;
    a.sop2("s_or_b32", x, x, w0)?;
    if offset & 3 != 0 {
        a.sop2("s_or_b32", x, x, Src::int((offset & 3) as i32))?;
    }
    a.sop2("s_and_b32", x, x, last)?;
    a.sop2("s_and_b32", x, x, Src::int(3))?;
    a.sop2("s_or_b32", bad, bad, x)?;
    a.sop2("s_bfe_u32", x, w1, Src::lit(16 | 14 << 16))?;
    a.sop2("s_add_co_u32", x, x, Src::int(-1))?;
    if offset != 0 {
        a.sop2("s_add_co_u32", last, last, Src::int(offset as i32))?;
    }
    a.sopc("s_cmp_lt_u32", x, last)?;
    a.sop2("s_cselect_b32", x, one, zero)?;
    a.sop2("s_or_b32", bad, bad, x)?; // SCC: refused
    a.sop2("s_cselect_b32", w0, zero, w0)?;
    a.sop2("s_cselect_b32", w1, zero, w1)?;
    a.sop2("s_cselect_b32", w2, zero, w2)?;
    a.sop2("s_cselect_b32", w3, Src::lit(SAFE_W3), w3)?;
    a.sopc("s_cmp_lg_u32", scc, zero)
}

/// The address of a [`flat`] access: at most a VGPR byte offset, an SGPR and a constant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Flat {
    pub vaddr: Option<Src>,
    pub soffset: Src,
    pub offset: u32,
}

/// Makes the descriptor in `t.rsrc` unstrided over the same bytes (byte check, no swizzle, no ADD_TID) and rounds
/// each part of the address down to `bytes` (at most 4): `index` x stride + `voffset` + `soffset` + `offset`. An
/// aligned address is unchanged. The VGPR part goes in `tv`; SCC kept.
#[allow(clippy::too_many_arguments)]
pub(crate) fn flat(a: &mut Asm, t: Temps, tv: Src, bytes: u32, index: Option<Src>, voffset: Option<Src>, soffset: Src, mut offset: u32) -> Result<Flat, EncError> {
    let low = bytes.min(4) - 1;
    let round = Src::int(!low as i32);
    let [size, stride, scc, soff] = t.work();
    let [w0, w1, w2, w3] = t.rsrc();
    a.sop2("s_cselect_b32", scc, Src::int(1), Src::int(0))?;
    a.sop2("s_bfe_u32", stride, w1, Src::lit(16 | 14 << 16))?; // SCC: strided
    a.sop2("s_mul_i32", size, stride, w2)?;
    a.sop2("s_cselect_b32", w2, size, w2)?;
    a.sop2("s_and_b32", w1, w1, Src::lit(0xFFFF))?;
    a.sop2("s_and_b32", w3, w3, Src::lit(!ADD_TID))?;
    a.sop2("s_or_b32", w3, w3, Src::lit(OOB))?;
    let mut soffset = soffset;
    if low != 0 {
        a.sop2("s_and_b32", w0, w0, round)?;
        if soffset.code != crate::enc::code::NULL {
            a.sop2("s_and_b32", soff, soffset, round)?;
            soffset = soff;
        }
    }
    a.sopc("s_cmp_lg_u32", scc, Src::int(0))?;
    let mut at = voffset;
    if let Some(i) = index {
        a.vop3("v_mul_lo_u32", tv, &[i, stride], Mods::default(), None)?;
        if let Some(v) = voffset {
            a.vop2("v_add_nc_u32", tv, v, tv, None)?;
        }
        at = Some(tv);
    }
    if low != 0 {
        if let Some(v) = at {
            let mut v = v;
            if offset & low != 0 {
                a.vop2("v_add_nc_u32", tv, Src::int(offset as i32), v, None)?;
                (v, offset) = (tv, 0);
            }
            a.vop2("v_and_b32", tv, round, v, None)?;
            at = Some(tv);
        }
        offset &= !low;
    }
    Ok(Flat { vaddr: at, soffset, offset })
}

/// Puts [`NO_RECORDS`] in `t.rsrc` (an access whose own format GFX12 lacks).
pub(crate) fn refuse(a: &mut Asm, t: Temps) -> R {
    for (d, w) in t.rsrc().into_iter().zip(NO_RECORDS) {
        a.sop1("s_mov_b32", d, Src::int(w as i32))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enc::{Enc, Item, code, opcode};

    const T: u16 = 8;
    const AT: Temps = Temps { rsrc: T, work: [T + 4, T + 5, T + 6, T + 7] };

    /// Runs the scalar code of `a` (the operations this module emits) over `s`, in and out; SCC in and out.
    fn run(a: &Asm, s: &mut [u32; 128], scc: &mut bool) {
        let sop2 = |n: &str| u32::from(opcode(n, Enc::Sop2).unwrap());
        let sopc = |n: &str| u32::from(opcode(n, Enc::Sopc).unwrap());
        for it in &a.items {
            let Item::I(i) = it else { continue };
            let w = i.words[0];
            let val = |c: u32| match c {
                0..=127 => s[c as usize],
                128..=192 => c - 128,
                193..=208 => (192 - c as i32) as u32,
                255 => i.words[1],
                _ => panic!("operand {c}"),
            };
            if w >> 31 == 0 || w >> 26 == 0b110101 {
                continue; // vector ALU: checked by its registers in the tests
            }
            if w >> 23 == 0x17D {
                assert_eq!(w >> 8 & 0xFF, u32::from(opcode("s_mov_b32", Enc::Sop1).unwrap()));
                s[(w >> 16 & 0x7F) as usize] = val(w & 0xFF);
                continue;
            }
            let (x, y) = (val(w & 0xFF), val(w >> 8 & 0xFF));
            if w >> 23 == 0x17E {
                let op = w >> 16 & 0x7F;
                *scc = match op {
                    o if o == sopc("s_cmp_gt_u32") => x > y,
                    o if o == sopc("s_cmp_ge_u32") => x >= y,
                    o if o == sopc("s_cmp_lt_u32") => x < y,
                    o if o == sopc("s_cmp_lg_u32") => x != y,
                    o => panic!("sopc {o}"),
                };
                continue;
            }
            let op = w >> 23 & 0x7F;
            let d = match op {
                o if o == sop2("s_cselect_b32") => if *scc { x } else { y },
                o if o == sop2("s_mul_i32") => x.wrapping_mul(y),
                o if o == sop2("s_add_co_u32") => {
                    *scc = x.checked_add(y).is_none();
                    x.wrapping_add(y)
                }
                o => {
                    let r = match o {
                        o if o == sop2("s_and_b32") => x & y,
                        o if o == sop2("s_or_b32") => x | y,
                        o if o == sop2("s_lshr_b32") => x >> (y & 31),
                        o if o == sop2("s_bfe_u32") => x >> (y & 31) & ((1u32 << (y >> 16 & 0x7F)) - 1),
                        o => panic!("sop2 {o}"),
                    };
                    *scc = r != 0;
                    r
                }
            };
            s[(w >> 16 & 0x7F) as usize] = d;
        }
    }

    fn after(a: &Asm, v: [u32; 4], scc_in: bool) -> [u32; 4] {
        let mut s = [0xDEAD_BEEFu32; 128];
        s[usize::from(T)..usize::from(T) + 4].copy_from_slice(&v);
        let mut scc = scc_in;
        run(a, &mut s, &mut scc);
        assert_eq!(scc, scc_in, "SCC kept");
        std::array::from_fn(|k| s[usize::from(T) + k])
    }

    fn vsharp(base: u32, stride: u32, format: u32) -> [u32; 4] {
        [base, 0x12 | stride << 16, 100, 0xFAC | format << 12 | 1 << 28]
    }

    #[test]
    fn element_sizes_follow_the_format_table() {
        // GFX10 numbers: 8, 8_8, 16, 32, 16_16, 10_11_11 float, 2_10_10_10, 8_8_8_8, 32_32, 16x4, 32x3, 32x4.
        for (gfx10, bytes) in [(1, 1), (6, 1), (7, 2), (13, 2), (14, 2), (19, 2), (20, 4), (22, 4), (23, 4), (29, 4), (36, 4), (50, 4), (55, 4), (56, 4), (61, 4), (62, 8), (64, 8), (65, 8), (71, 8), (72, 12), (74, 12), (75, 16), (77, 16)] {
            assert_eq!(element_bytes(u32::from(crate::FORMAT_10_TO_12[gfx10])), Some(bytes), "GFX10 {gfx10}");
        }
        assert_eq!(element_bytes(0), None);
        assert_eq!(element_bytes(64), None);
        assert_eq!(element_bytes(u32::from(crate::FORMAT_10_TO_12[52])), Some(4), "2_10_10_10 USCALED has a number");
        assert_eq!(crate::FORMAT_10_TO_12[30], 0, "10_11_11 UNORM has none");
    }

    #[test]
    fn the_four_conditions() {
        assert!(safe(vsharp(0x1000, 12, 60), 0), "32_32_32");
        assert!(safe(vsharp(0x1000, 0, 42), 0), "stride 0, base aligned");
        assert!(safe(vsharp(0x1001, 1, 1), 0), "bytes have no alignment");
        // 1
        assert!(!safe(vsharp(0x1000, 4, 0), 0), "no format");
        assert!(!safe(vsharp(0x1000, 4, 64), 0), "a console number past GFX12's");
        assert!(!safe([0; 4], 0), "a null descriptor");
        // 2
        assert!(!safe(vsharp(0x1002, 4, 42), 0), "base");
        assert!(!safe(vsharp(0x1002, 0, 42), 0), "base, unstrided");
        assert!(!safe(vsharp(0x1000, 6, 42), 0), "stride");
        assert!(!safe(vsharp(0x1000, 8, 42), 2), "offset");
        assert!(!safe(vsharp(0x1000, 8, 60), 0), "element past the stride");
        assert!(!safe(vsharp(0x1000, 8, 42), 8), "offset past the stride");
        assert!(safe(vsharp(0x1000, 8, 42), 4));
        // 3
        let with = |w: usize, bits: u32| {
            let mut v = vsharp(0x1000, 4, 42);
            v[w] |= bits;
            v
        };
        assert!(!safe(with(1, 1 << 31), 0), "swizzle");
        assert!(!safe(with(1, 1 << 30), 0), "swizzle, low bit");
        assert!(!safe(with(3, 1 << 23), 0), "ADD_TID");
        // 4
        let oob = |n: u32| {
            let mut v = vsharp(0x1000, 4, 42);
            v[3] = v[3] & !OOB | n << 28;
            v
        };
        assert_eq!([0, 1, 2, 3].map(|n| safe(oob(n), 0)), [true, true, false, false], "OOB_SELECT");
        assert!(safe(NO_RECORDS, 0), "what a refused access goes through");
    }

    /// The scalar code decides exactly as [`safe`], for every format against bases, strides, offsets and mode bits.
    #[test]
    fn gate_agrees_with_the_rule() {
        let mut refused = 0;
        for offset in [0, 1, 2, 4, 8, 12] {
            let mut a = Asm::new();
            gate(&mut a, AT, offset).unwrap();
            for format in 0..128 {
                for base in [0x1000, 0x1001, 0x1002, 0x1004] {
                    for stride in [0, 1, 2, 3, 4, 6, 8, 12, 14, 16, 20, 32, 0x3FFC] {
                        for (w1, w3) in [(0, 0), (1 << 31, 0), (1 << 30, 0), (0, 1 << 23), (0, 1 << 29)] {
                            let mut v = vsharp(base, stride, format);
                            v[1] |= w1;
                            v[3] |= w3;
                            let want = if safe(v, offset) { v } else { NO_RECORDS };
                            refused += u32::from(want == NO_RECORDS);
                            let got = after(&a, v, format & 1 == 0);
                            assert_eq!(got, want, "{v:08x?} at offset {offset}");
                        }
                    }
                }
            }
        }
        assert!(refused > 0);
    }

    /// The descriptor the title's programs build for a root buffer (stride 1, every byte, OOB_SELECT 1) becomes an
    /// unstrided one; a structured view keeps its bytes; the address parts are rounded down.
    #[test]
    fn flat_descriptor_and_address() {
        let null = Src::s(code::NULL);
        let mut a = Asm::new();
        let f = flat(&mut a, AT, Src::v(40), 4, None, Some(Src::v(5)), null, 8).unwrap();
        assert_eq!(f, Flat { vaddr: Some(Src::v(40)), soffset: null, offset: 8 });
        let root = [0x1000, 0x0001_0012, u32::MAX, 0x1001_4FAC];
        assert_eq!(after(&a, root, true), [0x1000, 0x12, u32::MAX, 0x3001_4FAC]);
        assert_eq!(after(&a, [0x1002, 0x8010_0012, 10, 0x1081_4FAC], false), [0x1000, 0x12, 160, 0x3001_4FAC], "structured, swizzle and ADD_TID gone, base down");
        assert_eq!(after(&a, [0x1000, 0x12, 80, 0x3001_4FAC], false), [0x1000, 0x12, 80, 0x3001_4FAC], "a raw view is unchanged");
        let Some(Item::I(and)) = a.items.last() else { panic!() };
        assert_eq!(and.words, [u32::from(opcode("v_and_b32", Enc::Vop2).unwrap()) << 25 | 40 << 17 | 5 << 9 | 196], "v_and_b32 v40, -4, v5");

        // A misaligned constant joins the VGPR before the rounding; an SGPR offset is rounded in s15.
        let mut a = Asm::new();
        let f = flat(&mut a, AT, Src::v(40), 4, None, Some(Src::v(5)), Src::s(30), 6).unwrap();
        assert_eq!(f, Flat { vaddr: Some(Src::v(40)), soffset: Src::s(T + 7), offset: 0 });
        // Bytes need no rounding; the index goes in through the stride.
        let mut a = Asm::new();
        let f = flat(&mut a, AT, Src::v(40), 1, Some(Src::v(6)), Some(Src::v(7)), null, 3).unwrap();
        assert_eq!(f, Flat { vaddr: Some(Src::v(40)), soffset: null, offset: 3 });
        let mut a = Asm::new();
        let f = flat(&mut a, AT, Src::v(40), 4, None, None, null, 6).unwrap();
        assert_eq!(f, Flat { vaddr: None, soffset: null, offset: 4 });
    }

    #[test]
    fn llvm_flat() {
        let mut a = Asm::new();
        let f = flat(&mut a, AT, Src::v(40), 2, Some(Src::v(6)), Some(Src::v(7)), Src::s(30), 5).unwrap();
        assert_eq!(f, Flat { vaddr: Some(Src::v(40)), soffset: Src::s(15), offset: 0 });
        let Some(want) = crate::enc::tests::llvm("
            s_cselect_b32 s14, 1, 0
            s_bfe_u32 s13, s9, 0xe0010
            s_mul_i32 s12, s13, s10
            s_cselect_b32 s10, s12, s10
            s_and_b32 s9, s9, 0xffff
            s_and_b32 s11, s11, 0xff7fffff
            s_or_b32 s11, s11, 0x30000000
            s_and_b32 s8, s8, -2
            s_and_b32 s15, s30, -2
            s_cmp_lg_u32 s14, 0
            v_mul_lo_u32 v40, v6, s13
            v_add_nc_u32 v40, v7, v40
            v_add_nc_u32 v40, 5, v40
            v_and_b32 v40, -2, v40") else { return };
        assert_eq!(crate::enc::layout(&a.items).unwrap(), want);
    }

    #[test]
    fn temporaries_among_free_registers() {
        let mut free = [false; 106];
        for r in [5, 6, 7, 8, 9, 20, 21, 22, 23, 40, 104] {
            free[r] = true;
        }
        assert_eq!(Temps::among(&free, Some(8)), Some(Temps { rsrc: 20, work: [104, 40, 9, 8] }), "s5-s8 are not aligned");
        free[21] = false;
        assert_eq!(Temps::among(&free, None), None, "no aligned group");
        assert_eq!(Temps::among(&free, Some(8)), Some(Temps { rsrc: 8, work: [104, 40, 23, 22] }), "in place");
        assert_eq!(Temps::among(&std::array::from_fn(|r| r < 7), None), None, "three others");
        assert_eq!(Temps::at(T), AT);
    }

    #[test]
    fn refused_descriptor() {
        let mut a = Asm::new();
        refuse(&mut a, AT).unwrap();
        assert_eq!(after(&a, [1, 2, 3, 4], true), NO_RECORDS);
    }
}
