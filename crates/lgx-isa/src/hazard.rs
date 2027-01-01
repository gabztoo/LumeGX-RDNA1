//! gfx1201 hazards the hardware does not interlock, fixed with `s_wait_alu` (DEPCTR) before the reader. Rules follow
//! LLVM's GCNHazardRecognizer for GFX12, conservatively:
//! - an SGPR written by SALU, then read by VALU: `sa_sdst(0)`;
//! - an SGPR (pair) read by VALU, written by SALU, then read by SALU: `sa_sdst(0)` (VALUReadSGPRHazard);
//! - an SGPR written by VALU (VOPC, carry-out, readlane), then read by any instruction: `va_sdst(0)`, or `va_vcc(0)`
//!   for VCC;
//! - a VGPR written by a transcendental VALU, read by VALU within the next 5 VALUs: `va_vdst(0)` (VALUTransUseHazard).
//! State joins over branches (two passes for back edges).

use crate::enc::{Asm, Class, Fx, Inst, Item, code};

const SA_SDST: u16 = 1;
const VA_VCC: u16 = 2;
const VA_SDST: u16 = 0x0E00;
const VA_VDST: u16 = 0xF000;
/// `s_wait_alu` immediate that waits for nothing (as LLVM writes unused fields).
const NONE: u16 = 0xFF9F;
const VCC_BITS: u128 = 3 << code::VCC;
const EXEC_BITS: u128 = 3 << code::EXEC;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct St {
    salu_w: u128,
    valu_w: u128,
    valu_r: u128,
    trans_w: [u64; 4],
    since_trans: u8,
}

impl St {
    fn join(&mut self, o: &St) {
        self.salu_w |= o.salu_w;
        self.valu_w |= o.valu_w;
        self.valu_r |= o.valu_r;
        for i in 0..4 {
            self.trans_w[i] |= o.trans_w[i];
        }
        self.since_trans = self.since_trans.min(o.since_trans);
    }
    fn clear(&mut self, imm: u16) {
        if imm & SA_SDST == 0 {
            self.salu_w = 0;
        }
        if imm & VA_SDST == 0 {
            self.valu_w &= VCC_BITS;
        }
        if imm & VA_VCC == 0 {
            self.valu_w &= !VCC_BITS;
        }
        if imm & VA_VDST == 0 {
            self.trans_w = [0; 4];
        }
    }
}

/// Pair-expands a scalar register set (bit k marks k and k^1).
fn pairs(m: u128) -> u128 {
    let even = m & 0x5555_5555_5555_5555_5555_5555_5555_5555;
    let odd = m & 0xAAAA_AAAA_AAAA_AAAA_AAAA_AAAA_AAAA_AAAA;
    m | even << 1 | odd >> 1
}

/// What `fx` needs waited, given state `st`.
fn need(st: &St, fx: &Fx) -> u16 {
    let mut imm = NONE;
    let sr = fx.sr & !EXEC_BITS;
    let valu = matches!(fx.class, Class::Valu | Class::Ldsdir);
    let salu = matches!(fx.class, Class::Salu | Class::Sopp);
    if valu && sr & st.salu_w != 0 {
        imm &= !SA_SDST;
    }
    if salu && sr & st.salu_w & pairs(st.valu_r) != 0 {
        imm &= !SA_SDST;
    }
    let vw = sr & st.valu_w;
    if vw & !VCC_BITS != 0 {
        imm &= !VA_SDST;
    }
    if vw & VCC_BITS != 0 {
        imm &= !VA_VCC;
    }
    if valu && !fx.trans && (0..4).any(|i| fx.vr[i] & st.trans_w[i] != 0) {
        imm &= !VA_VDST;
    }
    imm
}

fn update(st: &mut St, fx: &Fx) {
    match fx.class {
        Class::Salu => st.salu_w |= fx.sw & !EXEC_BITS,
        Class::Valu => {
            st.valu_w |= fx.sw & !EXEC_BITS;
            st.valu_r |= fx.sr & !EXEC_BITS;
            if fx.trans {
                for i in 0..4 {
                    st.trans_w[i] |= fx.vw[i];
                }
                st.since_trans = 0;
            } else if st.since_trans < 6 {
                st.since_trans += 1;
                if st.since_trans >= 5 {
                    st.trans_w = [0; 4];
                }
            }
        }
        _ => {}
    }
}

fn wait_imm(i: &Inst) -> Option<u16> {
    // s_wait_alu: SOPP opcode 8.
    (i.words.len() == 1 && i.words[0] >> 16 == 0xBF88).then(|| i.words[0] as u16)
}

/// Inserts the waits into `a`.
pub(crate) fn fix(a: &mut Asm) {
    let items = std::mem::take(&mut a.items);
    let mut at_label: std::collections::HashMap<u32, St> = Default::default();
    // Pass 1 (and 2) collect the state at branch targets; the last pass emits.
    for pass in 0..3 {
        let emit = pass == 2;
        let mut out = Vec::with_capacity(items.len() + items.len() / 8);
        let mut st = St::default();
        let mut live = true;
        for it in &items {
            match it {
                Item::Label(l) => {
                    if let Some(s) = at_label.get(l) {
                        if live {
                            st.join(s);
                        } else {
                            st = *s;
                        }
                    } else if !live {
                        st = St::default();
                    }
                    live = true;
                    if emit {
                        out.push(it.clone());
                    }
                }
                Item::I(i) => {
                    if let Some(imm) = wait_imm(i) {
                        st.clear(imm);
                    } else {
                        let imm = need(&st, &i.fx);
                        if imm != NONE {
                            st.clear(imm);
                            if emit {
                                let mut w = Asm::new();
                                w.wait_alu(imm).expect("s_wait_alu");
                                out.extend(w.items);
                            }
                        }
                        update(&mut st, &i.fx);
                    }
                    if let Some(l) = i.branch {
                        at_label.entry(l).or_default().join(&st);
                        // s_branch does not fall through.
                        if i.words[0] >> 16 == 0xBFA0 {
                            live = false;
                        }
                    }
                    if i.words.len() == 1 && i.words[0] == 0xBFB0_0000 {
                        live = false;
                    }
                    if emit {
                        out.push(it.clone());
                    }
                }
            }
        }
        if emit {
            a.items = out;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enc::Src;

    #[test]
    fn salu_then_valu_waits() {
        let mut a = Asm::new();
        a.sop2("s_bfe_u32", Src::s(0), Src::s(2), Src::lit(0x9000c)).unwrap();
        a.vopc("v_cmp_gt_u32", Src::s(0), Src::v(4), true).unwrap();
        a.sop1("s_and_saveexec_b64", Src::sn(6, 2), Src::sn(code::VCC, 2)).unwrap();
        fix(&mut a);
        let w = crate::enc::layout(&a.items).unwrap();
        assert_eq!(w[2], 0xBF88_FF9E, "sa_sdst before the VALU read");
        assert_eq!(w[4], 0xBF88_FF9D, "va_vcc before the SALU read of VCC");
    }

    #[test]
    fn trans_use_waits() {
        let mut a = Asm::new();
        a.vop1("v_rcp_f32", Src::v(1), Src::v(2)).unwrap();
        a.vop2("v_mul_f32", Src::v(3), Src::v(1), Src::v(1), None).unwrap();
        fix(&mut a);
        let w = crate::enc::layout(&a.items).unwrap();
        assert_eq!(w[1], 0xBF88_0F9F);
    }
}
