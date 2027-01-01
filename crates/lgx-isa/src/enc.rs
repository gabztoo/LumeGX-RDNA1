//! gfx1201 encoder: the instruction forms the lowering emits, with the registers each one reads and writes (for the
//! wait and hazard passes). Opcode numbers come from [`crate::ops12`]; field layouts are checked against LLVM in the
//! tests (`tests::llvm_*`).

use crate::ops12::OPS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Enc {
    Sop2,
    Sopk,
    Sop1,
    Sopc,
    Sopp,
    Smem,
    Vop1,
    Vop2,
    Vopc,
    Vop3,
    Vop3p,
    Ds,
    Vbuffer,
    Vimage,
    Vsample,
    Vflat,
    Vglobal,
}

/// The gfx1201 opcode of `name` in encoding `enc`.
pub fn opcode(name: &str, enc: Enc) -> Option<u16> {
    let at = OPS.partition_point(|&(n, e, _)| (n, e) < (name, enc));
    OPS.get(at).filter(|&&(n, e, _)| n == name && e == enc).map(|&(_, _, op)| op)
}

/// Whether `name` exists in encoding `enc`.
pub fn has(name: &str, enc: Enc) -> bool {
    opcode(name, enc).is_some()
}

/// gfx1201 operand codes that differ from GFX10 or are used by name.
pub mod code {
    pub const VCC: u16 = 106;
    pub const NULL: u16 = 124;
    pub const M0: u16 = 125;
    pub const EXEC: u16 = 126;
    pub const ZERO: u16 = 128;
    pub const LITERAL: u16 = 255;
    pub const DPP16: u16 = 0xFA;
    pub const DPP8: u16 = 0xE9;
    pub const DPP8_FI: u16 = 0xEA;
}

/// A source or destination in gfx1201 numbering: 0-127 scalar, 128-254 constants, 255 literal, 256+ VGPR. `n` is the
/// size in dwords (for the register sets the passes track).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Src {
    pub code: u16,
    pub n: u8,
    pub lit: u32,
}

impl Src {
    pub const fn s(reg: u16) -> Self {
        Self { code: reg, n: 1, lit: 0 }
    }
    pub const fn sn(reg: u16, n: u8) -> Self {
        Self { code: reg, n, lit: 0 }
    }
    pub const fn v(reg: u16) -> Self {
        Self { code: 256 + reg, n: 1, lit: 0 }
    }
    pub const fn vn(reg: u16, n: u8) -> Self {
        Self { code: 256 + reg, n, lit: 0 }
    }
    pub const fn c(code: u16) -> Self {
        Self { code, n: 1, lit: 0 }
    }
    pub const fn lit(value: u32) -> Self {
        Self { code: code::LITERAL, n: 1, lit: value }
    }
    /// An integer as an inline constant when it fits, else a literal.
    pub const fn int(value: i32) -> Self {
        match value {
            0..=64 => Self::c(128 + value as u16),
            -16..=-1 => Self::c((192 - value) as u16),
            _ => Self::lit(value as u32),
        }
    }
    pub const fn is_vgpr(self) -> bool {
        self.code >= 256
    }
    pub const fn is_sgpr(self) -> bool {
        self.code < 128
    }
    pub const fn vgpr(self) -> u16 {
        self.code - 256
    }
    pub const fn with_n(self, n: u8) -> Self {
        Self { n, ..self }
    }
}

/// What an instruction is, for the wait and hazard passes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Class {
    #[default]
    Salu,
    Valu,
    Smem,
    /// Vector memory: buffer, image, global.
    Vmem,
    Ds,
    Exp,
    /// SOPP: waits, branches, program end.
    Sopp,
    /// `ds_param_load` (LDS direct).
    Ldsdir,
}

/// Registers an instruction reads and writes. Scalar codes 0-127 (incl. VCC, M0, EXEC), VGPRs 0-255.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Fx {
    pub class: Class,
    /// Transcendental VALU (v_exp, v_rcp...).
    pub trans: bool,
    pub sr: u128,
    pub sw: u128,
    pub vr: [u64; 4],
    pub vw: [u64; 4],
}

impl Fx {
    fn new(class: Class) -> Self {
        Self { class, ..Self::default() }
    }
    fn read(&mut self, s: Src) {
        Self::mark(&mut self.sr, &mut self.vr, s);
    }
    fn write(&mut self, s: Src) {
        Self::mark(&mut self.sw, &mut self.vw, s);
    }
    fn mark(sm: &mut u128, vm: &mut [u64; 4], s: Src) {
        for i in 0..u16::from(s.n.max(1)) {
            let c = s.code + i;
            if c < 128 {
                if c != code::NULL {
                    *sm |= 1 << c;
                }
            } else if (256..512).contains(&c) {
                let v = c - 256;
                vm[usize::from(v / 64)] |= 1 << (v % 64);
            }
        }
    }
    pub fn reads_vgpr_written_by(&self, other: &Fx) -> bool {
        (0..4).any(|i| self.vr[i] & other.vw[i] != 0)
    }
}

/// One encoded instruction. A branch keeps its target label until layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inst {
    pub words: Vec<u32>,
    pub fx: Fx,
    pub branch: Option<u32>,
    /// PC-relative literal (word 1): the byte distance from label `.0` to byte `.1` of the data blob placed after
    /// the code (see [`layout`]).
    pub pcrel: Option<(u32, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    I(Inst),
    Label(u32),
}

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum EncError {
    #[error("no gfx1201 opcode {0} in {1:?}")]
    NoOpcode(String, Enc),
    #[error("operand does not fit: {0}")]
    Operand(&'static str),
}

pub type R<T = ()> = Result<T, EncError>;

fn op(name: &str, enc: Enc) -> R<u32> {
    opcode(name, enc).map(u32::from).ok_or_else(|| EncError::NoOpcode(name.into(), enc))
}

fn trans(name: &str) -> bool {
    ["v_exp_", "v_log_", "v_rcp_", "v_rsq_", "v_sqrt_", "v_sin_", "v_cos_"].iter().any(|p| name.starts_with(p))
}

/// Builds the gfx1201 instruction list.
#[derive(Debug, Default, Clone)]
pub struct Asm {
    pub items: Vec<Item>,
    next_label: u32,
}

impl Asm {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn label(&mut self) -> u32 {
        self.next_label += 1;
        self.next_label - 1
    }
    pub fn reserve_labels(&mut self, n: u32) {
        self.next_label = self.next_label.max(n);
    }
    pub fn bind(&mut self, l: u32) {
        self.items.push(Item::Label(l));
    }
    fn push(&mut self, words: Vec<u32>, fx: Fx) {
        self.items.push(Item::I(Inst { words, fx, branch: None, pcrel: None }));
    }
    fn lits(words: &mut Vec<u32>, srcs: &[Src]) -> R {
        // One literal per instruction; equal literals share it.
        let mut lit = None;
        for s in srcs.iter().filter(|s| s.code == code::LITERAL) {
            match lit {
                None => lit = Some(s.lit),
                Some(l) if l == s.lit => {}
                Some(_) => return Err(EncError::Operand("two different literals")),
            }
        }
        words.extend(lit);
        Ok(())
    }

    // ---- scalar ALU

    pub fn sop2(&mut self, name: &str, d: Src, s0: Src, s1: Src) -> R {
        let mut w = vec![0x8000_0000 | op(name, Enc::Sop2)? << 23 | u32::from(d.code) << 16 | u32::from(s1.code) << 8 | u32::from(s0.code)];
        Self::lits(&mut w, &[s0, s1])?;
        let mut fx = Fx::new(Class::Salu);
        fx.read(s0);
        fx.read(s1);
        fx.write(d);
        // SCC is implicit; carry-in ops read it.
        self.push(w, fx);
        Ok(())
    }
    pub fn sop1(&mut self, name: &str, d: Src, s0: Src) -> R {
        let mut w = vec![0xBE80_0000 | u32::from(d.code) << 16 | op(name, Enc::Sop1)? << 8 | u32::from(s0.code)];
        Self::lits(&mut w, &[s0])?;
        let mut fx = Fx::new(Class::Salu);
        if name != "s_getpc_b64" {
            fx.read(s0);
        }
        fx.write(d);
        if name.contains("saveexec") || name.contains("wrexec") {
            fx.read(Src::sn(code::EXEC, 2));
            fx.write(Src::sn(code::EXEC, 2));
        }
        if name.starts_with("s_movrel") {
            fx.read(Src::s(code::M0));
        }
        self.push(w, fx);
        Ok(())
    }
    pub fn sopk(&mut self, name: &str, d: Src, imm: u16, lit: Option<u32>) -> R {
        let mut w = vec![0xB000_0000 | op(name, Enc::Sopk)? << 23 | u32::from(d.code) << 16 | u32::from(imm)];
        w.extend(lit);
        let mut fx = Fx::new(Class::Salu);
        if name.starts_with("s_setreg") || name.starts_with("s_cmovk") || name.starts_with("s_addk") || name.starts_with("s_mulk") {
            fx.read(d);
        }
        if !name.starts_with("s_setreg") {
            fx.write(d);
        }
        self.push(w, fx);
        Ok(())
    }
    pub fn sopc(&mut self, name: &str, s0: Src, s1: Src) -> R {
        let mut w = vec![0xBF00_0000 | op(name, Enc::Sopc)? << 16 | u32::from(s1.code) << 8 | u32::from(s0.code)];
        Self::lits(&mut w, &[s0, s1])?;
        let mut fx = Fx::new(Class::Salu);
        fx.read(s0);
        fx.read(s1);
        self.push(w, fx);
        Ok(())
    }
    pub fn sopp(&mut self, name: &str, imm: u16) -> R {
        let w = vec![0xBF80_0000 | op(name, Enc::Sopp)? << 16 | u32::from(imm)];
        let mut fx = Fx::new(Class::Sopp);
        match name {
            "s_cbranch_vccz" | "s_cbranch_vccnz" => fx.read(Src::sn(code::VCC, 2)),
            "s_cbranch_execz" | "s_cbranch_execnz" => fx.read(Src::sn(code::EXEC, 2)),
            _ => {}
        }
        self.push(w, fx);
        Ok(())
    }
    /// A SOPP branch to `label` (offset filled at layout).
    pub fn branch(&mut self, name: &str, label: u32) -> R {
        self.sopp(name, 0)?;
        if let Some(Item::I(i)) = self.items.last_mut() {
            i.branch = Some(label);
        }
        Ok(())
    }
    /// `s_wait_alu` with a DEPCTR immediate (fields: va_vdst 15:12, va_sdst 11:9, va_ssrc 8, hold 7, vm_vsrc 4:2,
    /// va_vcc 1, sa_sdst 0).
    pub fn wait_alu(&mut self, imm: u16) -> R {
        self.sopp("s_wait_alu", imm)
    }

    // ---- scalar memory

    pub fn smem(&mut self, name: &str, data: Src, base: Src, offset: i32, soffset: Option<Src>) -> R {
        if !(-(1 << 23)..1 << 23).contains(&offset) {
            return Err(EncError::Operand("SMEM offset"));
        }
        let w0 = 0xF400_0000 | op(name, Enc::Smem)? << 13 | u32::from(data.code & 0x7F) << 6 | u32::from(base.code >> 1);
        let so = soffset.map_or(code::NULL, |s| s.code);
        let w1 = u32::from(so) << 25 | (offset as u32 & 0xFF_FFFF);
        let mut fx = Fx::new(Class::Smem);
        fx.read(base);
        if let Some(s) = soffset {
            fx.read(s);
        }
        fx.write(data);
        self.push(vec![w0, w1], fx);
        Ok(())
    }

    // ---- vector ALU

    fn valu_fx(name: &str, d: Option<Src>, srcs: &[Src]) -> Fx {
        let mut fx = Fx::new(Class::Valu);
        fx.trans = trans(name);
        for &s in srcs {
            fx.read(s);
        }
        if let Some(d) = d {
            fx.write(d);
        }
        fx.read(Src::sn(code::EXEC, 2));
        if name.starts_with("v_cmpx") {
            fx.write(Src::sn(code::EXEC, 2));
        }
        if matches!(name, "v_movrels_b32" | "v_movreld_b32" | "v_movrelsd_b32" | "v_movrelsd_2_b32") {
            fx.read(Src::s(code::M0));
        }
        fx
    }
    pub fn vop1(&mut self, name: &str, d: Src, s0: Src) -> R {
        let mut w = vec![0x7E00_0000 | u32::from(d.code & 0xFF) << 17 | op(name, Enc::Vop1)? << 9 | u32::from(s0.code)];
        Self::lits(&mut w, &[s0])?;
        let fx = Self::valu_fx(name, Some(d), &[s0]);
        self.push(w, fx);
        Ok(())
    }
    /// VOP2; `k` is the constant of `v_fmaak`/`v_fmamk` forms; carry ops read/write VCC implicitly.
    pub fn vop2(&mut self, name: &str, d: Src, s0: Src, s1: Src, k: Option<u32>) -> R {
        if !s1.is_vgpr() {
            return Err(EncError::Operand("VOP2 src1 must be a VGPR"));
        }
        let mut w = vec![op(name, Enc::Vop2)? << 25 | u32::from(d.code & 0xFF) << 17 | u32::from(s1.code & 0xFF) << 9 | u32::from(s0.code)];
        Self::lits(&mut w, &[s0])?;
        w.extend(k);
        let mut fx = Self::valu_fx(name, Some(d), &[s0, s1]);
        if name == "v_cndmask_b32" || name.ends_with("_co_ci_u32") {
            fx.read(Src::sn(code::VCC, 2));
        }
        if name.ends_with("_co_ci_u32") {
            fx.write(Src::sn(code::VCC, 2));
        }
        if name.starts_with("v_fmac") || name == "v_dot2c_f32_f16" {
            fx.read(d);
        }
        self.push(w, fx);
        Ok(())
    }
    /// VOPC: writes VCC (or EXEC for v_cmpx).
    pub fn vopc(&mut self, name: &str, s0: Src, s1: Src, wave64: bool) -> R {
        if !s1.is_vgpr() {
            return Err(EncError::Operand("VOPC src1 must be a VGPR"));
        }
        let mut w = vec![0x7C00_0000 | op(name, Enc::Vopc)? << 17 | u32::from(s1.code & 0xFF) << 9 | u32::from(s0.code)];
        Self::lits(&mut w, &[s0])?;
        let n = if wave64 { 2 } else { 1 };
        let d = if name.starts_with("v_cmpx") { None } else { Some(Src::sn(code::VCC, n)) };
        let fx = Self::valu_fx(name, d, &[s0, s1]);
        self.push(w, fx);
        Ok(())
    }
    /// VOP3 (or VOP3SD with `sdst`). `src` holds 1-3 sources. `name` may be a VOP1/VOP2/VOPC opcode (its VOP3 form).
    #[allow(clippy::too_many_arguments)]
    pub fn vop3(&mut self, name: &str, d: Src, src: &[Src], m: Mods, sdst: Option<Src>) -> R {
        let opc = op(name, Enc::Vop3)?;
        let f = |i: usize| src.get(i).map_or(0, |s| u32::from(s.code));
        let mid = match sdst {
            Some(sd) => u32::from(sd.code) << 8,
            None => u32::from(m.abs & 7) << 8 | u32::from(m.opsel & 0xF) << 11,
        };
        let mut w = vec![
            0xD400_0000 | opc << 16 | u32::from(m.clamp) << 15 | mid | u32::from(d.code & 0xFF),
            u32::from(m.neg & 7) << 29 | u32::from(m.omod & 3) << 27 | f(2) << 18 | f(1) << 9 | f(0),
        ];
        Self::lits(&mut w, src)?;
        let mut fx = Self::valu_fx(name, Some(d), src);
        if let Some(sd) = sdst {
            fx.write(sd);
        }
        if name.starts_with("v_fmac") || name == "v_writelane_b32" {
            fx.read(d);
        }
        self.push(w, fx);
        Ok(())
    }
    /// VOP3P. `opsel_hi` bits 0-2 apply to src0-2.
    pub fn vop3p(&mut self, name: &str, d: Src, src: &[Src], m: Mods) -> R {
        let opc = op(name, Enc::Vop3p)?;
        let f = |i: usize| src.get(i).map_or(0, |s| u32::from(s.code));
        let mut w = vec![
            0xCC00_0000 | opc << 16 | u32::from(m.clamp) << 15 | u32::from(m.opsel_hi >> 2 & 1) << 14
                | u32::from(m.opsel & 7) << 11 | u32::from(m.neg_hi & 7) << 8 | u32::from(d.code & 0xFF),
            u32::from(m.neg & 7) << 29 | u32::from(m.opsel_hi & 3) << 27 | f(2) << 18 | f(1) << 9 | f(0),
        ];
        Self::lits(&mut w, src)?;
        let fx = Self::valu_fx(name, Some(d), src);
        self.push(w, fx);
        Ok(())
    }
    /// VOP1/VOP2/VOPC with a DPP16 or DPP8 source 0 (`enc` picks the form; `s1` unused for VOP1).
    #[allow(clippy::too_many_arguments)]
    pub fn vop_dpp(&mut self, name: &str, enc: Enc, d: Src, s0: Src, s1: Option<Src>, dpp: Dpp, wave64: bool) -> R {
        let opc = op(name, enc)?;
        let src0 = match dpp {
            Dpp::Row { .. } => code::DPP16,
            Dpp::Lanes { fi: false, .. } => code::DPP8,
            Dpp::Lanes { fi: true, .. } => code::DPP8_FI,
        };
        let v1 = s1.map_or(0, |s| u32::from(s.code & 0xFF));
        let w0 = match enc {
            Enc::Vop1 => 0x7E00_0000 | u32::from(d.code & 0xFF) << 17 | opc << 9 | u32::from(src0),
            Enc::Vop2 => opc << 25 | u32::from(d.code & 0xFF) << 17 | v1 << 9 | u32::from(src0),
            Enc::Vopc => 0x7C00_0000 | opc << 17 | v1 << 9 | u32::from(src0),
            _ => return Err(EncError::Operand("DPP form")),
        };
        let ext = match dpp {
            Dpp::Row { ctrl, row_mask, bank_mask, bound_ctrl, fi, neg, abs } => {
                u32::from(s0.code & 0xFF) | u32::from(ctrl & 0x1FF) << 8 | u32::from(fi) << 18 | u32::from(bound_ctrl) << 19
                    | u32::from(neg & 1) << 20 | u32::from(abs & 1) << 21 | u32::from(neg >> 1 & 1) << 22
                    | u32::from(abs >> 1 & 1) << 23 | u32::from(bank_mask & 0xF) << 24 | u32::from(row_mask & 0xF) << 28
            }
            Dpp::Lanes { sel, .. } => u32::from(s0.code & 0xFF) | (sel & 0xFF_FFFF) << 8,
        };
        let mut srcs = vec![s0];
        srcs.extend(s1);
        let dst = match enc {
            Enc::Vopc if name.starts_with("v_cmpx") => None,
            Enc::Vopc => Some(Src::sn(code::VCC, if wave64 { 2 } else { 1 })),
            _ => Some(d),
        };
        let mut fx = Self::valu_fx(name, dst, &srcs);
        if name == "v_cndmask_b32" {
            fx.read(Src::sn(code::VCC, 2));
        }
        if name.starts_with("v_fmac") {
            fx.read(d);
        }
        self.push(vec![w0, ext], fx);
        Ok(())
    }

    // ---- interpolation

    /// `v_interp_p10_*` / `v_interp_p2_*` (VINTERP): VGPR sources only. `opsel`: the high halves of the 16-bit forms
    /// (bit 0-2 the sources, bit 3 the destination).
    pub fn vinterp(&mut self, name: &str, d: u16, s: [u16; 3], opsel: u8, wait_exp: u8) -> R {
        let opc = match name {
            "v_interp_p10_f32" => 0,
            "v_interp_p2_f32" => 1,
            "v_interp_p10_f16_f32" => 2,
            "v_interp_p2_f16_f32" => 3,
            _ => return Err(EncError::NoOpcode(name.into(), Enc::Vop3)),
        };
        let w = vec![
            0xCD00_0000 | opc << 16 | u32::from(opsel & 0xF) << 11 | u32::from(wait_exp & 7) << 8 | u32::from(d & 0xFF),
            (256 + u32::from(s[2])) << 18 | (256 + u32::from(s[1])) << 9 | (256 + u32::from(s[0])),
        ];
        let srcs = s.map(Src::v);
        let fx = Self::valu_fx(name, Some(Src::v(d)), &srcs);
        self.push(w, fx);
        Ok(())
    }
    /// `ds_param_load vD, attrN.c` (reads M0).
    pub fn ds_param_load(&mut self, d: u16, attr: u8, chan: u8, wait_va_vdst: u8, wait_vm_vsrc: u8) -> R {
        let w = vec![
            0xCE00_0000 | u32::from(wait_vm_vsrc & 1) << 23 | u32::from(wait_va_vdst & 0xF) << 16 | u32::from(attr & 0x3F) << 10
                | u32::from(chan & 3) << 8 | u32::from(d & 0xFF),
        ];
        let mut fx = Fx::new(Class::Ldsdir);
        fx.read(Src::s(code::M0));
        fx.read(Src::sn(code::EXEC, 2));
        fx.write(Src::v(d));
        self.push(w, fx);
        Ok(())
    }

    // ---- memory

    pub fn ds(&mut self, name: &str, d: Option<Src>, addr: Option<Src>, data: [Option<Src>; 2], off0: u8, off1: u8) -> R {
        let f = |s: Option<Src>| s.map_or(0, |s| u32::from(s.code & 0xFF));
        let w = vec![
            0xD800_0000 | op(name, Enc::Ds)? << 18 | u32::from(off1) << 8 | u32::from(off0),
            f(d) << 24 | f(data[1]) << 16 | f(data[0]) << 8 | f(addr),
        ];
        let mut fx = Fx::new(Class::Ds);
        for s in [addr, data[0], data[1]].into_iter().flatten() {
            fx.read(s);
        }
        if let Some(d) = d {
            fx.write(d);
        }
        fx.read(Src::sn(code::EXEC, 2));
        if name.contains("swizzle") || name.contains("permute") || name.contains("addtid") || name.contains("gws") {
            fx.read(Src::s(code::M0));
        }
        self.push(w, fx);
        Ok(())
    }
    pub fn vbuffer(&mut self, name: &str, b: &Buf) -> R {
        if b.offset >= 1 << 23 {
            return Err(EncError::Operand("buffer offset"));
        }
        let w = vec![
            0xC400_0000 | u32::from(b.tfe) << 22 | op(name, Enc::Vbuffer)? << 14 | u32::from(b.soffset.code & 0x7F),
            u32::from(b.idxen) << 31 | u32::from(b.offen) << 30 | u32::from(b.format & 0x7F) << 23 | u32::from(b.th & 7) << 20
                | u32::from(b.scope & 3) << 18 | u32::from(b.rsrc) << 9 | u32::from(b.data.map_or(0, |d| d.code & 0xFF)),
            b.offset << 8 | u32::from(b.vaddr.map_or(0, |a| a.code & 0xFF)),
        ];
        let mut fx = Fx::new(Class::Vmem);
        fx.read(Src::sn(b.rsrc, 4));
        fx.read(b.soffset);
        if let Some(a) = b.vaddr {
            fx.read(a);
        }
        if let Some(d) = b.data {
            if b.store {
                fx.read(d);
            } else {
                fx.write(d);
            }
            if b.atomic {
                fx.read(d);
            }
        }
        fx.read(Src::sn(code::EXEC, 2));
        self.push(w, fx);
        Ok(())
    }
    /// VIMAGE (`samp` None) or VSAMPLE. `addr` holds 1-5 VGPR fields (VSAMPLE 1-4); the last may start a range.
    pub fn image(&mut self, name: &str, im: &Img) -> R {
        let sampled = im.samp.is_some();
        let (enc, base) = if sampled { (Enc::Vsample, 0xE400_0000) } else { (Enc::Vimage, 0xD000_0000) };
        if im.addr.is_empty() || im.addr.len() > if sampled { 4 } else { 5 } {
            return Err(EncError::Operand("image address count"));
        }
        let a = |i: usize| im.addr.get(i).map_or(0, |s| u32::from(s.code & 0xFF));
        let top = if sampled { u32::from(im.samp.unwrap_or(0)) } else { a(4) };
        let w = vec![
            base | u32::from(im.dmask & 0xF) << 22 | op(name, enc)? << 14 | u32::from(sampled && im.unorm) << 13
                | u32::from(im.a16) << 6 | u32::from(im.d16) << 5 | u32::from(im.r128) << 4 | u32::from(im.tfe) << 3
                | u32::from(im.dim & 7),
            top << 23 | u32::from(im.th & 7) << 20 | u32::from(im.scope & 3) << 18 | u32::from(im.rsrc) << 9
                | u32::from(im.data.code & 0xFF),
            a(3) << 24 | a(2) << 16 | a(1) << 8 | a(0),
        ];
        let mut fx = Fx::new(Class::Vmem);
        fx.read(Src::sn(im.rsrc, if im.r128 { 4 } else { 8 }));
        if let Some(s) = im.samp {
            fx.read(Src::sn(s, 4));
        }
        for &s in &im.addr {
            fx.read(s);
        }
        if im.store {
            fx.read(im.data);
        } else {
            fx.write(im.data);
        }
        if im.atomic {
            fx.read(im.data);
        }
        fx.read(Src::sn(code::EXEC, 2));
        self.push(w, fx);
        Ok(())
    }
    /// VGLOBAL (or VFLAT with `flat`). `saddr` None: 64-bit VGPR address.
    #[allow(clippy::too_many_arguments)]
    pub fn global(&mut self, name: &str, flat: bool, d: Option<Src>, vaddr: Src, data: Option<Src>, saddr: Option<Src>, offset: i32, th: u8, scope: u8) -> R {
        let (enc, base) = if flat { (Enc::Vflat, 0xEC00_0000) } else { (Enc::Vglobal, 0xEE00_0000) };
        if !(-(1 << 23)..1 << 23).contains(&offset) {
            return Err(EncError::Operand("global offset"));
        }
        let w = vec![
            base | op(name, enc)? << 14 | u32::from(saddr.map_or(code::NULL, |s| s.code) & 0x7F),
            u32::from(data.map_or(0, |s| s.code & 0xFF)) << 23 | u32::from(th & 7) << 20 | u32::from(scope & 3) << 18
                | u32::from(d.map_or(0, |s| s.code & 0xFF)),
            (offset as u32 & 0xFF_FFFF) << 8 | u32::from(vaddr.code & 0xFF),
        ];
        let mut fx = Fx::new(Class::Vmem);
        fx.read(vaddr);
        if let Some(s) = saddr {
            fx.read(s);
        }
        if let Some(s) = data {
            fx.read(s);
        }
        if let Some(s) = d {
            fx.write(s);
        }
        fx.read(Src::sn(code::EXEC, 2));
        self.push(w, fx);
        Ok(())
    }
    /// `export`: target (mrt 0-7, mrtz 8, pos 12-16, prim 20), channel enable, VGPRs.
    pub fn export(&mut self, target: u8, en: u8, src: [u16; 4], done: bool) -> R {
        let w = vec![
            0xF800_0000 | u32::from(done) << 11 | u32::from(target & 0x3F) << 4 | u32::from(en & 0xF),
            u32::from(src[3] & 0xFF) << 24 | u32::from(src[2] & 0xFF) << 16 | u32::from(src[1] & 0xFF) << 8 | u32::from(src[0] & 0xFF),
        ];
        let mut fx = Fx::new(Class::Exp);
        for i in 0..4 {
            if en >> i & 1 != 0 {
                fx.read(Src::v(src[i]));
            }
        }
        fx.read(Src::sn(code::EXEC, 2));
        self.push(w, fx);
        Ok(())
    }
    /// `export ... row_en` (mesh: lane outputs go to the rows of the wave whose index is in m0).
    pub fn export_row(&mut self, target: u8, en: u8, src: [u16; 4], done: bool) -> R {
        let w = vec![
            0xF800_2000 | u32::from(done) << 11 | u32::from(target & 0x3F) << 4 | u32::from(en & 0xF),
            u32::from(src[3] & 0xFF) << 24 | u32::from(src[2] & 0xFF) << 16 | u32::from(src[1] & 0xFF) << 8 | u32::from(src[0] & 0xFF),
        ];
        let mut fx = Fx::new(Class::Exp);
        for i in 0..4 {
            if en >> i & 1 != 0 {
                fx.read(Src::v(src[i]));
            }
        }
        fx.read(Src::sn(code::EXEC, 2));
        fx.read(Src::s(code::M0));
        self.push(w, fx);
        Ok(())
    }
    /// Raw words (frame code copied from the driver), with their effects.
    pub fn raw(&mut self, words: &[u32], fx: Fx) {
        self.push(words.to_vec(), fx);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Mods {
    pub abs: u8,
    pub neg: u8,
    pub neg_hi: u8,
    pub opsel: u8,
    pub opsel_hi: u8,
    pub clamp: bool,
    pub omod: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dpp {
    Row { ctrl: u16, row_mask: u8, bank_mask: u8, bound_ctrl: bool, fi: bool, neg: u8, abs: u8 },
    Lanes { sel: u32, fi: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Buf {
    pub data: Option<Src>,
    pub vaddr: Option<Src>,
    /// First SGPR of the V#.
    pub rsrc: u16,
    /// SGPR, M0 or NULL.
    pub soffset: Src,
    pub offset: u32,
    pub offen: bool,
    pub idxen: bool,
    pub format: u8,
    pub tfe: bool,
    pub th: u8,
    pub scope: u8,
    pub store: bool,
    pub atomic: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Img {
    pub data: Src,
    pub addr: Vec<Src>,
    pub rsrc: u16,
    pub samp: Option<u16>,
    pub dmask: u8,
    pub dim: u8,
    pub unorm: bool,
    pub a16: bool,
    pub d16: bool,
    pub tfe: bool,
    pub r128: bool,
    pub th: u8,
    pub scope: u8,
    pub store: bool,
    pub atomic: bool,
}

/// Lays out `items`: resolves branch offsets, returns the code words.
pub fn layout(items: &[Item]) -> Result<Vec<u32>, EncError> {
    layout_with_blob(items, 0)
}

/// Byte offset where the data blob goes after `words` dwords of code.
pub fn blob_start(words: usize) -> usize {
    (words * 4).next_multiple_of(256)
}

/// As [`layout`]; PC-relative literals point into a blob at [`blob_start`] (none when `blob_len` is 0).
pub fn layout_with_blob(items: &[Item], blob_len: usize) -> Result<Vec<u32>, EncError> {
    layout_far(items, blob_len, None).map(|(w, _)| w)
}

/// The inverse of a conditional branch.
fn invert(name: &str) -> Option<&'static str> {
    Some(match name {
        "s_cbranch_scc0" => "s_cbranch_scc1",
        "s_cbranch_scc1" => "s_cbranch_scc0",
        "s_cbranch_vccz" => "s_cbranch_vccnz",
        "s_cbranch_vccnz" => "s_cbranch_vccz",
        "s_cbranch_execz" => "s_cbranch_execnz",
        "s_cbranch_execnz" => "s_cbranch_execz",
        _ => return None,
    })
}

fn sopp_name(w: u32) -> Option<&'static str> {
    let op = (w >> 16 & 0x7F) as u16;
    ["s_branch", "s_cbranch_scc0", "s_cbranch_scc1", "s_cbranch_vccz", "s_cbranch_vccnz", "s_cbranch_execz", "s_cbranch_execnz"]
        .into_iter()
        .find(|n| opcode(n, Enc::Sopp) == Some(op))
}

/// As [`layout_with_blob`], with branch relaxation: a branch beyond the 16-bit range becomes
/// `s_getpc_b64 / s_add_co_u32 / s_add_co_ci_u32 / s_setpc_b64` through the SGPR pair `scratch` (a conditional one
/// behind the inverted condition). Like LLVM's long branches, the expansion clobbers SCC. Returns whether any branch
/// was relaxed.
pub fn layout_far(items: &[Item], blob_len: usize, scratch: Option<u16>) -> Result<(Vec<u32>, bool), EncError> {
    let _ = blob_len;
    // Long branch sizes: 5 words (getpc, add + literal, addc, setpc), plus the inverted skip.
    let size = |i: &Inst, long: bool| -> usize {
        match (long, i.branch) {
            (true, Some(_)) => 5 + usize::from(sopp_name(i.words[0]) != Some("s_branch")),
            _ => i.words.len(),
        }
    };
    let mut long = vec![false; items.len()];
    let (at, pc) = loop {
        let mut at = std::collections::HashMap::new();
        let mut pos = vec![0usize; items.len()];
        let mut pc = 0usize;
        for (k, it) in items.iter().enumerate() {
            pos[k] = pc;
            match it {
                Item::Label(l) => {
                    at.insert(*l, pc);
                }
                Item::I(i) => pc += size(i, long[k]),
            }
        }
        let mut grew = false;
        for (k, it) in items.iter().enumerate() {
            if let Item::I(i) = it {
                if let (Some(l), false) = (i.branch, long[k]) {
                    let target = *at.get(&l).ok_or(EncError::Operand("branch to an unbound label"))? as i64;
                    let delta = target - (pos[k] as i64 + 1);
                    if !(-32768..32768).contains(&delta) {
                        if scratch.is_none() || sopp_name(i.words[0]).is_none() {
                            return Err(EncError::Operand("branch out of range"));
                        }
                        long[k] = true;
                        grew = true;
                    }
                }
            }
        }
        if !grew {
            break (at, pc);
        }
    };
    let mut out = Vec::with_capacity(pc + 1);
    for (k, it) in items.iter().enumerate() {
        let Item::I(i) = it else { continue };
        let mut w = i.words.clone();
        if let Some(l) = i.branch {
            let target = *at.get(&l).ok_or(EncError::Operand("branch to an unbound label"))? as i64;
            if long[k] {
                let t = u32::from(scratch.expect("checked"));
                let name = sopp_name(w[0]).expect("checked");
                if let Some(inv) = invert(name) {
                    // Skip the 5-word jump when the condition fails.
                    out.push(0xBF80_0000 | op(inv, Enc::Sopp)? << 16 | 5);
                }
                let getpc_end = out.len() as i64 + 1;
                let delta = (target - getpc_end) * 4;
                let delta = i32::try_from(delta).map_err(|_| EncError::Operand("branch beyond 2 GiB"))?;
                out.push(0xBE80_0000 | t << 16 | op("s_getpc_b64", Enc::Sop1)? << 8);
                out.push(0x8000_0000 | op("s_add_co_u32", Enc::Sop2)? << 23 | t << 16 | 255 << 8 | t);
                out.push(delta as u32);
                // High half: + sign of the offset (-1 or 0, inline constants) + carry.
                let hi = if delta < 0 { 0xC1 } else { 0x80 };
                out.push(0x8000_0000 | op("s_add_co_ci_u32", Enc::Sop2)? << 23 | (t + 1) << 16 | hi << 8 | (t + 1));
                out.push(0xBE80_0000 | op("s_setpc_b64", Enc::Sop1)? << 8 | t);
                continue;
            }
            let delta = target - (out.len() as i64 + 1);
            w[0] = w[0] & 0xFFFF_0000 | (delta as u16 as u32);
        }
        if let Some((l, off)) = i.pcrel {
            let from = *at.get(&l).ok_or(EncError::Operand("pc-relative label unbound"))? * 4;
            w[1] = (blob_start(pc) + off as usize - from) as u32;
        }
        out.extend(w);
    }
    Ok((out, long.iter().any(|&x| x)))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn far_branch_relaxes() {
        let mut a = Asm::new();
        let l = a.label();
        a.branch("s_cbranch_scc1", l).unwrap();
        for _ in 0..40000 {
            a.sop1("s_mov_b32", Src::s(1), Src::s(2)).unwrap();
        }
        a.bind(l);
        a.sopp("s_endpgm", 0).unwrap();
        assert!(layout(&a.items).is_err());
        let (w, far) = layout_far(&a.items, 0, Some(20)).unwrap();
        assert!(far);
        assert_eq!(w.len(), 6 + 40000 + 1);
        let Some(want) = llvm("s_cbranch_scc0 5\ns_getpc_b64 s[20:21]\ns_add_co_u32 s20, s20, 0x27110\ns_add_co_ci_u32 s21, s21, 0\ns_setpc_b64 s[20:21]") else { return };
        assert_eq!(&w[..6], &want[..]);
    }

    /// The folder of the LLVM tools: `LLVM_BIN`, else those of the Rust toolchain in use (its component `llvm-tools`).
    fn llvm_bin() -> std::path::PathBuf {
        if let Some(dir) = std::env::var_os("LLVM_BIN") {
            return dir.into();
        }
        let said = std::process::Command::new("rustc").args(["--print", "sysroot"]).output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned());
        std::path::Path::new(&said.unwrap_or_default()).join("lib/rustlib/x86_64-pc-windows-msvc/bin")
    }

    /// Assembles gfx1201 wave64 code with LLVM; the words up to (excluding) s_endpgm. None without llc.
    pub(crate) fn llvm(asm: &str) -> Option<Vec<u32>> {
        let llc = llvm_bin().join("llc.exe");
        if !llc.exists() {
            eprintln!("llc not found: skipped");
            return None;
        }
        let dir = std::env::temp_dir().join(format!("lgx_isa_{}_{}", std::process::id(), blake3::hash(asm.as_bytes()).to_hex()));
        std::fs::create_dir_all(&dir).unwrap();
        let body = asm.trim().lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\\0A");
        let ll = format!("define amdgpu_cs void @main() {{\n  call void asm sideeffect \"{body}\", \"\"()\n  ret void\n}}\n");
        std::fs::write(dir.join("t.ll"), ll).unwrap();
        let out = std::process::Command::new(llc)
            .args(["-mtriple=amdgcn--amdpal", "-mcpu=gfx1201", "-mattr=+wavefrontsize64", "-filetype=obj"])
            .arg(dir.join("t.ll")).arg("-o").arg(dir.join("t.o")).output().unwrap();
        assert!(out.status.success(), "llc failed: {}", String::from_utf8_lossy(&out.stderr));
        let o = std::fs::read(dir.join("t.o")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let code = text(&o);
        let words: Vec<u32> = code.chunks(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
        let end = words.iter().rposition(|&w| w == 0xBFB0_0000).expect("s_endpgm");
        Some(words[..end].to_vec())
    }

    /// The .text section of an ELF64.
    pub(crate) fn text(elf: &[u8]) -> &[u8] {
        let u16_at = |o: usize| u16::from_le_bytes(elf[o..o + 2].try_into().unwrap()) as usize;
        let u64_at = |o: usize| u64::from_le_bytes(elf[o..o + 8].try_into().unwrap()) as usize;
        let u32_at = |o: usize| u32::from_le_bytes(elf[o..o + 4].try_into().unwrap()) as usize;
        let (shoff, shentsize, shnum, shstrndx) = (u64_at(0x28), u16_at(0x3a), u16_at(0x3c), u16_at(0x3e));
        let strtab = u64_at(shoff + shstrndx * shentsize + 0x18);
        (0..shnum)
            .map(|i| shoff + i * shentsize)
            .find_map(|h| {
                let name = &elf[strtab + u32_at(h)..];
                let name = &name[..name.iter().position(|&b| b == 0).unwrap()];
                (name == b".text").then(|| &elf[u64_at(h + 0x18)..u64_at(h + 0x18) + u64_at(h + 0x20)])
            })
            .unwrap()
    }

    fn words(a: &Asm) -> Vec<u32> {
        layout(&a.items).unwrap()
    }

    fn check(a: &Asm, asm: &str) {
        let Some(want) = llvm(asm) else { return };
        let got = words(a);
        let hex = |v: &[u32]| v.iter().map(|w| format!("{w:08x}")).collect::<Vec<_>>().join(" ");
        assert_eq!(hex(&got), hex(&want), "\n{asm}");
    }

    #[test]
    fn opcode_lookup() {
        assert_eq!(opcode("s_endpgm", Enc::Sopp), Some(48));
        assert_eq!(opcode("buffer_store_b128", Enc::Vbuffer), Some(29));
        assert_eq!(opcode("v_add_f32", Enc::Vop2), Some(3));
        assert_eq!(opcode("v_add_f32", Enc::Vop3), Some(0x103));
        assert_eq!(opcode("v_no_such", Enc::Vop3), None);
    }

    #[test]
    fn llvm_scalar() {
        let mut a = Asm::new();
        a.sop1("s_mov_b32", Src::s(4), Src::s(1)).unwrap();
        a.sop1("s_mov_b64", Src::sn(code::EXEC, 2), Src::int(-1)).unwrap();
        a.sop2("s_and_b32", Src::s(0), Src::s(0), Src::lit(0x3c0)).unwrap();
        a.sop2("s_bfe_u32", Src::s(0), Src::s(2), Src::lit(0x9000c)).unwrap();
        a.sop2("s_add_co_u32", Src::s(14), Src::s(2), Src::s(12)).unwrap();
        a.sop1("s_and_saveexec_b64", Src::sn(6, 2), Src::sn(code::VCC, 2)).unwrap();
        a.sopc("s_cmp_eq_u32", Src::s(3), Src::lit(1234)).unwrap();
        a.sopk("s_movk_i32", Src::s(5), 0x1234, None).unwrap();
        a.sopk("s_addk_co_i32", Src::s(1), 0x10, None).unwrap();
        a.sopp("s_wait_kmcnt", 0).unwrap();
        a.sopp("s_wait_loadcnt", 3).unwrap();
        a.wait_alu(0xFF9E).unwrap();
        a.sop1("s_mov_b32", Src::s(code::M0), Src::s(6)).unwrap();
        a.sop1("s_barrier_signal", Src::s(0), Src::int(-1)).unwrap();
        a.smem("s_load_b128", Src::sn(8, 4), Src::sn(4, 2), 0, None).unwrap();
        a.smem("s_load_b32", Src::s(1), Src::sn(2, 2), 0x10, Some(Src::s(4))).unwrap();
        a.smem("s_load_b32", Src::s(1), Src::sn(2, 2), -0x10, None).unwrap();
        a.smem("s_buffer_load_b512", Src::sn(32, 16), Src::sn(24, 4), 0, None).unwrap();
        check(&a, "
            s_mov_b32 s4, s1
            s_mov_b64 exec, -1
            s_and_b32 s0, s0, 0x3c0
            s_bfe_u32 s0, s2, 0x9000c
            s_add_co_u32 s14, s2, s12
            s_and_saveexec_b64 s[6:7], vcc
            s_cmp_eq_u32 s3, 1234
            s_movk_i32 s5, 0x1234
            s_addk_co_i32 s1, 0x10
            s_wait_kmcnt 0x0
            s_wait_loadcnt 0x3
            s_wait_alu depctr_sa_sdst(0)
            s_mov_b32 m0, s6
            s_barrier_signal -1
            s_load_b128 s[8:11], s[4:5], 0x0
            s_load_b32 s1, s[2:3], s4 offset:0x10
            s_load_b32 s1, s[2:3], -0x10
            s_buffer_load_b512 s[32:47], s[24:27], 0x0");
    }

    #[test]
    fn llvm_branches() {
        let mut a = Asm::new();
        let (l0, l1) = (a.label(), a.label());
        a.bind(l0);
        a.branch("s_cbranch_execz", l1).unwrap();
        a.sop1("s_mov_b32", Src::s(4), Src::s(1)).unwrap();
        a.branch("s_branch", l0).unwrap();
        a.bind(l1);
        check(&a, "
            L0:
            s_cbranch_execz L1
            s_mov_b32 s4, s1
            s_branch L0
            L1:");
    }

    #[test]
    fn llvm_vector_alu() {
        let mut a = Asm::new();
        let m = Mods::default();
        a.vop1("v_mov_b32", Src::v(0), Src::int(0)).unwrap();
        a.vop1("v_mov_b32", Src::v(19), Src::c(242)).unwrap();
        a.vop1("v_rcp_f32", Src::v(3), Src::s(5)).unwrap();
        a.vop2("v_add_nc_u32", Src::v(4), Src::s(0), Src::v(1), None).unwrap();
        a.vop2("v_fmac_f32", Src::v(6), Src::s(32), Src::v(11), None).unwrap();
        a.vop2("v_fmaak_f32", Src::v(6), Src::v(1), Src::v(2), Some(0x3f80_0000)).unwrap();
        a.vop2("v_cndmask_b32", Src::v(1), Src::v(2), Src::v(3), None).unwrap();
        a.vop2("v_mul_dx9_zero_f32", Src::v(1), Src::lit(0x4040_0000), Src::v(3), None).unwrap();
        a.vopc("v_cmp_gt_u32", Src::s(0), Src::v(4), true).unwrap();
        a.vopc("v_cmpx_gt_u32", Src::v(1), Src::v(2), true).unwrap();
        a.vop3("v_mbcnt_lo_u32_b32", Src::v(1), &[Src::int(-1), Src::int(0)], m, None).unwrap();
        a.vop3("v_fma_f32", Src::v(6), &[Src::s(33), Src::v(12), Src::s(35)], m, None).unwrap();
        a.vop3("v_add_f32", Src::v(1), &[Src::v(2), Src::s(3)], Mods { neg: 1, abs: 2, clamp: true, omod: 1, ..m }, None).unwrap();
        a.vop3("v_add_co_u32", Src::v(1), &[Src::v(2), Src::v(3)], m, Some(Src::sn(4, 2))).unwrap();
        a.vop3("v_cmp_gt_u32", Src::sn(2, 2), &[Src::v(1), Src::v(2)], m, None).unwrap();
        a.vop3("v_cmpx_gt_u32", Src::sn(code::EXEC, 2), &[Src::s(0), Src::v(4)], m, None).unwrap();
        a.vop3("v_writelane_b32", Src::v(1), &[Src::s(2), Src::int(3)], m, None).unwrap();
        a.vop3("v_readlane_b32", Src::s(1), &[Src::v(2), Src::s(3)], m, None).unwrap();
        a.vop3("v_cvt_pk_rtz_f16_f32", Src::v(0), &[Src::v(8), Src::v(9)], m, None).unwrap();
        a.vop3("v_bfe_u32", Src::v(1), &[Src::v(0), Src::int(10), Src::int(10)], m, None).unwrap();
        a.vop3p("v_pk_fma_f16", Src::v(1), &[Src::v(2), Src::v(3), Src::v(4)], Mods { neg: 1, neg_hi: 2, opsel: 1, opsel_hi: 3, ..m }).unwrap();
        a.vop3p("v_fma_mix_f32", Src::v(1), &[Src::v(2), Src::v(3), Src::v(4)], Mods { opsel_hi: 7, ..m }).unwrap();
        let row = |ctrl, rm, bm, bc, fi, neg, abs| Dpp::Row { ctrl, row_mask: rm, bank_mask: bm, bound_ctrl: bc, fi, neg, abs };
        a.vop_dpp("v_mov_b32", Enc::Vop1, Src::v(1), Src::v(2), None, row(0xAA, 15, 15, true, true, 0, 0), true).unwrap();
        a.vop_dpp("v_add_f32", Enc::Vop2, Src::v(1), Src::v(2), Some(Src::v(3)), row(0x111, 0xA, 0x5, false, false, 1, 2), true).unwrap();
        a.vop_dpp("v_mov_b32", Enc::Vop1, Src::v(1), Src::v(2), None, Dpp::Lanes { sel: 0o01234567, fi: false }, true).unwrap();
        a.vinterp("v_interp_p10_f32", 4, [2, 0, 2], 0, 1).unwrap();
        a.vinterp("v_interp_p2_f32", 6, [2, 1, 4], 0, 7).unwrap();
        a.vinterp("v_interp_p10_f16_f32", 4, [2, 0, 2], 0b0101, 0).unwrap();
        a.vinterp("v_interp_p10_f16_f32", 4, [2, 0, 2], 0, 0).unwrap();
        a.vinterp("v_interp_p2_f16_f32", 6, [2, 1, 4], 0b1001, 7).unwrap();
        a.vinterp("v_interp_p2_f16_f32", 6, [2, 1, 4], 0, 7).unwrap();
        a.ds_param_load(2, 0, 0, 15, 1).unwrap();
        a.ds_param_load(2, 3, 2, 0, 0).unwrap();
        check(&a, "
            v_mov_b32 v0, 0
            v_mov_b32 v19, 1.0
            v_rcp_f32 v3, s5
            v_add_nc_u32 v4, s0, v1
            v_fmac_f32 v6, s32, v11
            v_fmaak_f32 v6, v1, v2, 0x3f800000
            v_cndmask_b32 v1, v2, v3, vcc
            v_mul_dx9_zero_f32 v1, 0x40400000, v3
            v_cmp_gt_u32 vcc, s0, v4
            v_cmpx_gt_u32 v1, v2
            v_mbcnt_lo_u32_b32 v1, -1, 0
            v_fma_f32 v6, s33, v12, s35
            v_add_f32_e64 v1, -v2, |s3| clamp mul:2
            v_add_co_u32 v1, s[4:5], v2, v3
            v_cmp_gt_u32_e64 s[2:3], v1, v2
            v_cmpx_gt_u32_e64 s0, v4
            v_writelane_b32 v1, s2, 3
            v_readlane_b32 s1, v2, s3
            v_cvt_pk_rtz_f16_f32_e64 v0, v8, v9
            v_bfe_u32 v1, v0, 10, 10
            v_pk_fma_f16 v1, v2, v3, v4 op_sel:[1,0,0] op_sel_hi:[1,1,0] neg_lo:[1,0,0] neg_hi:[0,1,0]
            v_fma_mix_f32 v1, v2, v3, v4 op_sel_hi:[1,1,1]
            v_mov_b32_dpp v1, v2 quad_perm:[2,2,2,2] row_mask:0xf bank_mask:0xf bound_ctrl:1 fi:1
            v_add_f32_dpp v1, -v2, |v3| row_shr:1 row_mask:0xa bank_mask:0x5
            v_mov_b32_dpp v1, v2 dpp8:[7,6,5,4,3,2,1,0]
            v_interp_p10_f32 v4, v2, v0, v2 wait_exp:1
            v_interp_p2_f32 v6, v2, v1, v4 wait_exp:7
            v_interp_p10_f16_f32 v4, v2, v0, v2 op_sel:[1,0,1,0] wait_exp:0
            v_interp_p10_f16_f32 v4, v2, v0, v2 wait_exp:0
            v_interp_p2_f16_f32 v6, v2, v1, v4 op_sel:[1,0,0,1] wait_exp:7
            v_interp_p2_f16_f32 v6, v2, v1, v4 wait_exp:7
            ds_param_load v2, attr0.x wait_va_vdst:15 wait_vm_vsrc:1
            ds_param_load v2, attr3.z wait_va_vdst:0 wait_vm_vsrc:0");
    }

    #[test]
    fn llvm_memory() {
        let mut a = Asm::new();
        let buf = Buf {
            data: Some(Src::vn(1, 4)),
            vaddr: Some(Src::v(4)),
            rsrc: 0,
            soffset: Src::s(4),
            offset: 0,
            offen: false,
            idxen: true,
            format: 1,
            tfe: false,
            th: 0,
            scope: 0,
            store: true,
            atomic: false,
        };
        a.vbuffer("buffer_store_b128", &buf).unwrap();
        a.vbuffer("buffer_store_b128", &Buf { th: 7, scope: 2, ..buf }).unwrap();
        a.vbuffer("buffer_load_format_xy", &Buf { data: Some(Src::vn(11, 2)), vaddr: Some(Src::v(10)), rsrc: 20, soffset: Src::s(code::NULL), store: false, ..buf }).unwrap();
        a.vbuffer("tbuffer_load_format_x", &Buf { data: Some(Src::v(1)), vaddr: Some(Src::v(2)), rsrc: 4, soffset: Src::s(code::NULL), format: 22, store: false, ..buf }).unwrap();
        a.vbuffer("buffer_store_b32", &Buf { data: Some(Src::v(1)), vaddr: Some(Src::vn(2, 2)), rsrc: 4, soffset: Src::s(code::M0), offen: true, offset: 8388607, ..buf }).unwrap();
        a.vbuffer("buffer_load_b32", &Buf { data: Some(Src::vn(1, 2)), vaddr: None, rsrc: 4, soffset: Src::s(2), idxen: false, offset: 4095, tfe: true, store: false, ..buf }).unwrap();
        a.vbuffer("buffer_atomic_add_u32", &Buf { data: Some(Src::v(1)), vaddr: Some(Src::v(2)), rsrc: 4, soffset: Src::s(3), idxen: false, offen: true, th: 1, atomic: true, ..buf }).unwrap();
        let img = Img {
            data: Src::vn(8, 4),
            addr: vec![Src::v(6), Src::v(7)],
            rsrc: 20,
            samp: Some(32),
            dmask: 0xF,
            dim: 1,
            unorm: false,
            a16: false,
            d16: false,
            tfe: false,
            r128: false,
            th: 0,
            scope: 0,
            store: false,
            atomic: false,
        };
        a.image("image_sample", &img).unwrap();
        a.image("image_sample_d", &Img { addr: vec![Src::v(6), Src::v(7), Src::v(1), Src::vn(2, 3)], ..img.clone() }).unwrap();
        a.image("image_sample", &Img { data: Src::v(8), addr: vec![Src::v(6)], dmask: 3, a16: true, d16: true, ..img.clone() }).unwrap();
        a.image("image_sample", &Img { data: Src::vn(8, 2), dmask: 3, unorm: true, ..img.clone() }).unwrap();
        a.image("image_load", &Img { samp: None, addr: vec![Src::v(6), Src::v(7), Src::v(1), Src::v(2)], dim: 7, ..img.clone() }).unwrap();
        a.image("image_store", &Img { samp: None, addr: vec![Src::v(6), Src::v(7), Src::v(1), Src::v(2)], dim: 7, scope: 2, store: true, ..img.clone() }).unwrap();
        a.image("image_get_resinfo", &Img { samp: None, data: Src::vn(0, 4), addr: vec![Src::v(4)], rsrc: 8, ..img.clone() }).unwrap();
        a.ds("ds_load_b32", Some(Src::v(1)), Some(Src::v(2)), [None, None], 16, 0).unwrap();
        a.ds("ds_store_2addr_b32", None, Some(Src::v(1)), [Some(Src::v(2)), Some(Src::v(3))], 1, 4).unwrap();
        a.global("global_load_b32", false, Some(Src::v(1)), Src::vn(2, 2), None, None, 8, 0, 0).unwrap();
        a.global("global_load_b32", false, Some(Src::v(1)), Src::v(2), None, Some(Src::sn(4, 2)), -8, 0, 0).unwrap();
        a.global("global_store_b32", false, None, Src::vn(2, 2), Some(Src::v(5)), None, -16, 0, 0).unwrap();
        a.global("global_atomic_add_u32", false, Some(Src::v(1)), Src::v(2), Some(Src::v(3)), Some(Src::sn(4, 2)), 0, 1, 0).unwrap();
        a.export(20, 1, [0; 4], true).unwrap();
        a.export(12, 0xF, [6, 7, 18, 19], true).unwrap();
        a.export(0, 3, [0, 1, 0, 0], true).unwrap();
        check(&a, "
            buffer_store_b128 v[1:4], v4, s[0:3], s4 idxen
            buffer_store_b128 v[1:4], v4, s[0:3], s4 idxen th:TH_STORE_NT_WB scope:SCOPE_DEV
            buffer_load_format_xy v[11:12], v10, s[20:23], null idxen
            tbuffer_load_format_x v1, v2, s[4:7], null format:[BUF_FMT_32_FLOAT] idxen
            buffer_store_b32 v1, v[2:3], s[4:7], m0 idxen offen offset:8388607
            buffer_load_b32 v[1:2], off, s[4:7], s2 offset:4095 tfe
            buffer_atomic_add_u32 v1, v2, s[4:7], s3 offen th:TH_ATOMIC_RETURN
            image_sample v[8:11], [v6, v7], s[20:27], s[32:35] dmask:0xf dim:SQ_RSRC_IMG_2D
            image_sample_d v[8:11], [v6, v7, v1, v[2:4]], s[20:27], s[32:35] dmask:0xf dim:SQ_RSRC_IMG_2D
            image_sample v8, v6, s[20:27], s[32:35] dmask:0x3 dim:SQ_RSRC_IMG_2D a16 d16
            image_sample v[8:9], [v6, v7], s[20:27], s[32:35] dmask:0x3 dim:SQ_RSRC_IMG_2D unorm
            image_load v[8:11], [v6, v7, v1, v2], s[20:27] dmask:0xf dim:SQ_RSRC_IMG_2D_MSAA_ARRAY
            image_store v[8:11], [v6, v7, v1, v2], s[20:27] dmask:0xf dim:SQ_RSRC_IMG_2D_MSAA_ARRAY scope:SCOPE_DEV
            image_get_resinfo v[0:3], v4, s[8:15] dmask:0xf dim:SQ_RSRC_IMG_2D
            ds_load_b32 v1, v2 offset:16
            ds_store_2addr_b32 v1, v2, v3 offset0:1 offset1:4
            global_load_b32 v1, v[2:3], off offset:8
            global_load_b32 v1, v2, s[4:5] offset:-8
            global_store_b32 v[2:3], v5, off offset:-16
            global_atomic_add_u32 v1, v2, v3, s[4:5] th:TH_ATOMIC_RETURN
            export prim v0, off, off, off done
            export pos0 v6, v7, v18, v19 done
            export mrt0 v0, v1, off, off done");
    }
}
