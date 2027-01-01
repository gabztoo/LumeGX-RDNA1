//! GFX10 -> gfx1201 lowering of one program inside its frame.
//!
//! Registers: console SGPRs live in 4-register blocks above the frame's own SGPRs (used blocks only, so alignment is
//! kept); console VGPR k is card VGPR `vbase + k`; temporaries follow. The prologue copies the frame's inputs (user
//! data, system values) to where the console program expects them.

use std::collections::{HashMap, HashSet};

use larp_shader::gfx10::{self, Dpp, Encoding, Fields, Instruction, Operand, Sdwa, Valu};
use larp_shader::native::{NativeProgram, StageIo};

use crate::enc::{self, Asm, Buf, Enc, Img, Mods, Src, code, has};
use crate::frame::{PsInputs, VERTEX_TABLE_DWORD};
use crate::ops12::FORMAT_10_TO_12;
use crate::typed::Temps;
use crate::{Frame, Stage, SystemRegs, Translated, Uses, XlateError};

type R<T = ()> = Result<T, XlateError>;

const NONE: u16 = u16::MAX;
/// Temporary VGPRs for local sequences.
const POOL: u16 = 8;

/// GFX10 mnemonic -> gfx1201 mnemonic for the opcodes that only changed name.
/// The gfx1201 name of a GFX10 mnemonic (memoized: the set of names is small and fixed).
pub(crate) fn rename(n: &str) -> &'static str {
    names(n).0
}

/// The gfx1201 name and whether it is supported, cached per mnemonic.
fn names(n: &str) -> (&'static str, bool) {
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<String, (&'static str, bool)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(&v) = cache.lock().unwrap().get(n) {
        return v;
    }
    let r: &'static str = rename_uncached(n).leak();
    let ok = SPECIAL.contains(&n)
        || [Enc::Sop1, Enc::Sop2, Enc::Sopc, Enc::Sopk, Enc::Smem, Enc::Vop1, Enc::Vop2, Enc::Vopc, Enc::Vop3, Enc::Vop3p, Enc::Ds, Enc::Vbuffer, Enc::Vimage, Enc::Vsample, Enc::Vglobal, Enc::Vflat]
            .iter()
            .any(|&e| has(r, e));
    cache.lock().unwrap().insert(n.to_string(), (r, ok));
    (r, ok)
}

fn rename_uncached(n: &str) -> String {
    let fixed = match n {
        "v_cvt_pkrtz_f16_f32" => "v_cvt_pk_rtz_f16_f32",
        "v_mul_legacy_f32" => "v_mul_dx9_zero_f32",
        "v_fma_legacy_f32" => "v_fma_dx9_zero_f32",
        "v_fmac_legacy_f32" => "v_fmac_dx9_zero_f32",
        "v_max_f32" => "v_max_num_f32",
        "v_min_f32" => "v_min_num_f32",
        "v_max3_f32" => "v_max3_num_f32",
        "v_min3_f32" => "v_min3_num_f32",
        "v_med3_f32" => "v_med3_num_f32",
        "v_max_f16" => "v_max_num_f16",
        "v_min_f16" => "v_min_num_f16",
        "v_max3_f16" => "v_max3_num_f16",
        "v_min3_f16" => "v_min3_num_f16",
        "v_med3_f16" => "v_med3_num_f16",
        "v_max_f64" => "v_max_num_f64",
        "v_min_f64" => "v_min_num_f64",
        "v_pk_max_f16" => "v_pk_max_num_f16",
        "v_pk_min_f16" => "v_pk_min_num_f16",
        "v_ffbh_u32" => "v_clz_i32_u32",
        "v_ffbl_b32" => "v_ctz_i32_b32",
        "v_ffbh_i32" => "v_cls_i32",
        "v_cvt_rpi_i32_f32" => "v_cvt_nearest_i32_f32",
        "v_cvt_flr_i32_f32" => "v_cvt_floor_i32_f32",
        "v_cvt_pknorm_i16_f32" => "v_cvt_pk_norm_i16_f32",
        "v_cvt_pknorm_u16_f32" => "v_cvt_pk_norm_u16_f32",
        "v_cvt_pknorm_i16_f16" => "v_cvt_pk_norm_i16_f16",
        "v_cvt_pknorm_u16_f16" => "v_cvt_pk_norm_u16_f16",
        "v_mul_lo_i32" => "v_mul_lo_u32",
        "v_mad_u64_u32" => "v_mad_co_u64_u32",
        "v_mad_i64_i32" => "v_mad_co_i64_i32",
        "v_dot4_i32_i8" => "v_dot4_i32_iu8",
        "s_ff1_i32_b32" => "s_ctz_i32_b32",
        "s_ff1_i32_b64" => "s_ctz_i32_b64",
        "s_flbit_i32_b32" => "s_clz_i32_u32",
        "s_flbit_i32_b64" => "s_clz_i32_u64",
        "s_flbit_i32" => "s_cls_i32",
        "s_flbit_i32_i64" => "s_cls_i32_i64",
        "s_add_i32" => "s_add_co_i32",
        "s_sub_i32" => "s_sub_co_i32",
        "s_add_u32" => "s_add_co_u32",
        "s_sub_u32" => "s_sub_co_u32",
        "s_addc_u32" => "s_add_co_ci_u32",
        "s_subb_u32" => "s_sub_co_ci_u32",
        "s_addk_i32" => "s_addk_co_i32",
        "ds_cmpst_rtn_b32" => "ds_cmpstore_rtn_b32",
        "ds_cmpst_b32" => "ds_cmpstore_b32",
        "ds_cmpst_rtn_b64" => "ds_cmpstore_rtn_b64",
        "ds_cmpst_b64" => "ds_cmpstore_b64",
        "ds_wrxchg_rtn_b32" => "ds_storexchg_rtn_b32",
        "ds_wrxchg_rtn_b64" => "ds_storexchg_rtn_b64",
        _ => "",
    };
    if !fixed.is_empty() {
        return fixed.into();
    }
    let mut m = n.to_string();
    if m.starts_with("s_") {
        for (a, b) in [("andn2", "and_not1"), ("orn2", "or_not1"), ("andn1", "and_not0"), ("orn1", "or_not0")] {
            m = m.replace(a, b);
        }
        if let Some(rest) = m.strip_prefix("s_load_").or_else(|| m.strip_prefix("s_buffer_load_")) {
            let pre = if m.starts_with("s_load_") { "s_load_" } else { "s_buffer_load_" };
            if let Some(sz) = size(rest) {
                return format!("{pre}{sz}");
            }
        }
        return m;
    }
    for pre in ["buffer_load_", "buffer_store_", "global_load_", "global_store_", "flat_load_", "flat_store_", "scratch_load_", "scratch_store_"] {
        if let Some(rest) = m.strip_prefix(pre) {
            if let Some(sz) = size(rest) {
                return format!("{pre}{sz}");
            }
            if let Some(f) = rest.strip_prefix("format_d16_") {
                return format!("{pre}d16_format_{f}");
            }
            if let Some(sz) = rest.strip_suffix("_d16_hi").and_then(size) {
                return format!("{pre}d16_hi_{sz}");
            }
            if let Some(sz) = rest.strip_suffix("_d16").and_then(size) {
                return format!("{pre}d16_{sz}");
            }
        }
    }
    if let Some(f) = m.strip_prefix("tbuffer_load_format_d16_") {
        return format!("tbuffer_load_d16_format_{f}");
    }
    if let Some(f) = m.strip_prefix("tbuffer_store_format_d16_") {
        return format!("tbuffer_store_d16_format_{f}");
    }
    for pre in ["buffer_atomic_", "global_atomic_", "flat_atomic_"] {
        if let Some(rest) = m.strip_prefix(pre) {
            let (op, wide) = match rest.strip_suffix("_x2") {
                Some(r) => (r, true),
                None => (rest, false),
            };
            let t = match op {
                "add" | "sub" | "inc" | "dec" => if wide { "u64" } else { "u32" },
                "swap" | "cmpswap" | "and" | "or" | "xor" => if wide { "b64" } else { "b32" },
                "smin" | "smax" => if wide { "i64" } else { "i32" },
                "umin" | "umax" => if wide { "u64" } else { "u32" },
                "fmin" | "fmax" => "f32",
                "fadd" => "f32",
                _ => return m,
            };
            let op = match op {
                "smin" | "umin" => "min",
                "smax" | "umax" => "max",
                "fmin" => "min_num",
                "fmax" => "max_num",
                "fadd" => "add",
                o => o,
            };
            return format!("{pre}{op}_{t}");
        }
    }
    if let Some(rest) = m.strip_prefix("image_atomic_") {
        let t = match rest {
            "umax" => "max_uint",
            "umin" => "min_uint",
            "smax" => "max_int",
            "smin" => "min_int",
            "add" => "add_uint",
            "sub" => "sub_uint",
            "inc" => "inc_uint",
            "dec" => "dec_uint",
            "fmin" => "min_flt",
            "fmax" => "max_flt",
            o => o,
        };
        return format!("image_atomic_{t}");
    }
    for (a, b) in [
        ("ds_read2st64_", "ds_load_2addr_stride64_"),
        ("ds_write2st64_", "ds_store_2addr_stride64_"),
        ("ds_read2_", "ds_load_2addr_"),
        ("ds_write2_", "ds_store_2addr_"),
        ("ds_read_", "ds_load_"),
        ("ds_write_", "ds_store_"),
    ] {
        if let Some(rest) = m.strip_prefix(a) {
            let rest = match rest {
                "u8" | "i8" | "u16" | "i16" | "b32" | "b64" | "b96" | "b128" | "u8_d16" | "u8_d16_hi" | "i8_d16" | "i8_d16_hi"
                | "u16_d16" | "u16_d16_hi" => rest.to_string(),
                r => r.replace("b8", "b8"),
            };
            return format!("{b}{rest}");
        }
    }
    m
}

fn size(s: &str) -> Option<&'static str> {
    Some(match s {
        "dword" => "b32",
        "dwordx2" => "b64",
        "dwordx3" => "b96",
        "dwordx4" => "b128",
        "dwordx8" => "b256",
        "dwordx16" => "b512",
        "ubyte" => "u8",
        "sbyte" => "i8",
        "ushort" => "u16",
        "sshort" => "i16",
        "byte" => "b8",
        "short" => "b16",
        _ => return None,
    })
}

/// Opcodes with a lowering of their own (not a renamed re-encoding).
const SPECIAL: &[&str] = &[
    "image_gather4_l_o", "image_gather4_c_l_o",
    "s_nop", "s_inst_prefetch", "s_code_end", "s_endpgm", "s_waitcnt", "s_waitcnt_vscnt", "s_waitcnt_vmcnt",
    "s_waitcnt_lgkmcnt", "s_waitcnt_expcnt", "s_barrier", "s_branch", "s_cbranch_scc0", "s_cbranch_scc1",
    "s_cbranch_vccz", "s_cbranch_vccnz", "s_cbranch_execz", "s_cbranch_execnz", "s_swappc_b64", "s_setpc_b64",
    "s_getpc_b64", "s_cmpk_eq_i32", "s_cmpk_lg_i32", "s_cmpk_gt_i32", "s_cmpk_ge_i32", "s_cmpk_lt_i32",
    "s_cmpk_le_i32", "s_cmpk_eq_u32", "s_cmpk_lg_u32", "s_cmpk_gt_u32", "s_cmpk_ge_u32", "s_cmpk_lt_u32",
    "s_cmpk_le_u32", "s_setreg_imm32_b32", "s_setreg_b32", "s_getreg_b32", "s_dcache_inv", "s_gl1_inv",
    "s_dcache_wb", "s_sendmsg", "s_clause", "s_ttracedata", "s_waitcnt_depctr", "v_nop", "v_pipeflush",
    "v_clrexcp", "v_mad_f32", "v_mac_f32", "v_madak_f32", "v_madmk_f32", "v_mad_legacy_f32", "v_mac_legacy_f32",
    "v_interp_p1_f32", "v_interp_p2_f32", "v_interp_mov_f32", "v_interp_p1ll_f16", "v_interp_p2_f16", "exp",
    "s_setprio", "s_sleep", "s_icache_inv",
    "s_setkill", "s_wait_idle",
];

/// Whether a GFX10 mnemonic has a lowering (re-encoding or special).
pub fn supported(name: &str) -> bool {
    names(name).1
}

fn unsupported(i: &Instruction) -> XlateError {
    XlateError::Unsupported { name: i.name().unwrap_or("<unknown>").to_string(), offset: i.offset }
}

/// Branch target of a SOPP branch.
fn target(i: &Instruction) -> usize {
    (i.offset as i64 + 4 + 4 * i64::from(i.words[0] as u16 as i16)) as usize
}

fn is_branch(name: &str) -> bool {
    name == "s_branch" || name.starts_with("s_cbranch_")
}

/// Every operand of a decoded instruction (for register usage).
fn operands(f: &Fields) -> Vec<Operand> {
    let mut v = Vec::new();
    match f {
        Fields::Sop { dst, src, .. } => {
            v.extend(*dst);
            v.extend(src.iter().copied());
        }
        Fields::Sopp { .. } => {}
        Fields::Smem { data, base, soffset, .. } => {
            v.extend(*data);
            v.push(*base);
            v.push(*soffset);
        }
        Fields::Valu(x) => {
            v.extend(x.dst);
            v.extend(x.carry);
            v.extend(x.src.iter().copied());
        }
        Fields::Vintrp { dst, src, .. } => {
            v.push(*dst);
            v.push(*src);
        }
        Fields::Ds { dst, addr, data, .. } => {
            v.extend(*dst);
            v.extend(*addr);
            v.extend(data.iter().copied());
        }
        Fields::Buffer { data, addr, rsrc, soffset, .. } => {
            v.extend(*data);
            v.push(*addr);
            v.push(*rsrc);
            v.push(*soffset);
        }
        Fields::Image { data, addr, rsrc, sampler, .. } => {
            v.push(*data);
            v.extend(addr.iter().copied());
            v.push(*rsrc);
            v.extend(*sampler);
        }
        Fields::Flat { dst, addr, data, saddr, .. } => {
            v.extend(*dst);
            v.extend(*addr);
            v.extend(*data);
            v.extend(*saddr);
        }
        Fields::Exp { src, .. } => v.extend(src.iter().flatten().copied()),
    }
    v
}

struct Cx<'a> {
    a: Asm,
    f: &'a Frame,
    p: &'a NativeProgram,
    lanes: u8,
    smap: [u16; 106],
    vbase: u16,
    /// 8 temporary SGPRs (4-aligned).
    ts: u16,
    /// Whether `ts..ts+8` are free for the null guard.
    guard: bool,
    /// Where they are not: registers for the typed accesses (by instruction index) that hold nothing there.
    borrowed: HashMap<usize, Temps>,
    /// Temporary VGPR pool, then persistent temporaries from `vnext`.
    tv: u16,
    vnext: u16,
    interp: HashMap<(u8, u8), u16>,
    /// VS outputs: pos 0-3 then params, 4 VGPRs each, from `out_v`.
    out_v: u16,
    out_pos: u8,
    out_params: u64,
    labels: HashMap<usize, u32>,
    body_end: u32,
    uses: Uses,
    lit_override: HashMap<usize, u32>,
    /// Mip reads of a T# (by instruction index): the register and field the card has them in.
    mip_reads: HashMap<usize, (u8, u32)>,
    blob: bool,
    /// Console SGPRs read before written (in program order): the inputs the prologue copies.
    live_in: [bool; 106],
    /// Whether any instruction can address scratch (flat_* / scratch_*).
    uses_scratch: bool,
    /// Mesh: vec4 parameters the program exports.
    params: u16,
    /// Vertex: lowered for a rectangle list ([`Rect`]).
    rect: Option<Rect>,
}

/// The rectangle-list form of a vertex program. The card draws a triangle list of 6 vertices per rectangle; each
/// lane runs the body for the rectangle's 3 console vertices (index first + 3 x (n / 6) + k), keeps their outputs,
/// and exports the vertex its slot n % 6 takes: one of the three, or the fourth corner (a + b - corner, position and
/// every param), as the console completes a rectangle. Both triangles start at console vertex 0 (the provoking
/// vertex: flat params are vertex 0's).
#[derive(Clone, Copy)]
struct Rect {
    /// Loop counter SGPR (the console vertex 0-2 the body runs for).
    iter: u16,
    /// Loop head (before the user copy) and the epilogue's common part.
    top: u32,
    tail: u32,
    /// Outputs of console vertices 0 and 1 (laid out as `out_v`; vertex 2's stay in `out_v`).
    o: [u16; 2],
    /// First SGPR free after the body (masks of the corner pick).
    sfree: u16,
}

/// Frame VGPRs of the rectangle form: the rectangle's first console vertex index and 2 x the lane's slot.
const RECT_FIRST: u16 = 5;
const RECT_SLOT2: u16 = 6;

/// Per corner (0, 1, 2, none), the console vertex (3: the fourth) of each of the 6 slots, 2 bits per slot.
const RECT_SLOTS: [u32; 4] = [0xB34, 0xE24, 0x724, 0x224];

impl Cx<'_> {
    fn sreg(&self, c: u8, n: u8) -> R<Src> {
        let r = match c {
            0..=105 => {
                let m = self.smap[usize::from(c)];
                if m == NONE {
                    return Err(XlateError::Registers(format!("console s{c} has no card register")));
                }
                m
            }
            124 => code::M0,
            125 => code::NULL,
            c => u16::from(c),
        };
        Ok(Src::sn(r, n))
    }
    fn vreg(&self, r: u8, n: u8) -> Src {
        Src::vn(self.vbase + u16::from(r), n)
    }
    fn src(&self, o: Operand) -> R<Src> {
        Ok(match o {
            Operand::Scalar { code, dwords } => self.sreg(code, dwords)?,
            Operand::Vector { reg, dwords } => self.vreg(reg, dwords),
            Operand::Const(c) if c == 254 => return Err(XlateError::Feature("lds_direct operand".into())),
            Operand::Const(c) => Src::c(u16::from(c)),
            Operand::Literal(v) => Src::lit(v),
            Operand::Attr { .. } => return Err(XlateError::Feature("attribute operand".into())),
        })
    }
    /// The 64-bit address in `base`, or the zero page where it is 0, in temporaries `ts+4..ts+5`; SCC kept.
    fn null_safe_addr(&mut self, base: u16) -> R<Src> {
        if !self.guard {
            return Ok(Src::sn(base, 2));
        }
        let t = self.ts;
        let z = crate::frame::ZERO_PAGE_VA;
        self.a.sop2("s_cselect_b32", Src::s(t + 6), Src::int(1), Src::int(0))?; // SCC saved
        self.a.sop1("s_mov_b32", Src::s(t + 4), Src::lit(z as u32))?;
        self.a.sop1("s_mov_b32", Src::s(t + 5), Src::lit((z >> 32) as u32))?;
        self.a.sopc("s_cmp_eq_u64", Src::sn(base, 2), Src::int(0))?;
        self.a.sop2("s_cselect_b64", Src::sn(t + 4, 2), Src::sn(t + 4, 2), Src::sn(base, 2))?;
        self.a.sopc("s_cmp_lg_u32", Src::s(t + 6), Src::int(0))?; // SCC restored
        Ok(Src::sn(t + 4, 2))
    }

    /// The buffer descriptor in `r`, or one over the zero page where its base is 0 (records clamped to the page,
    /// stride dropped; no records for a store, which the card then drops), in temporaries `ts..ts+3`; SCC kept.
    fn null_safe_rsrc(&mut self, r: u16, store: bool) -> R<Src> {
        self.null_safe_rsrc_in(self.guard.then(|| Temps::at(self.ts)), r, store)
    }

    /// As [`Self::null_safe_rsrc`], in `temps` (without them the descriptor stays as it is).
    fn null_safe_rsrc_in(&mut self, temps: Option<Temps>, r: u16, store: bool) -> R<Src> {
        let Some(Temps { rsrc: t, work: [u0, u1, scc, _] }) = temps else {
            return Ok(Src::sn(r, 4));
        };
        let z = crate::frame::ZERO_PAGE_VA;
        self.a.sop2("s_cselect_b32", Src::s(scc), Src::int(1), Src::int(0))?; // SCC saved
        self.a.sop2("s_and_b32", Src::s(u0), Src::s(r + 1), Src::lit(0xFFFF))?;
        self.a.sop2("s_or_b32", Src::s(u0), Src::s(u0), Src::s(r))?; // SCC: base != 0
        self.a.sop1("s_mov_b32", Src::s(u1), Src::lit(z as u32))?;
        self.a.sop2("s_cselect_b32", Src::s(t), Src::s(r), Src::s(u1))?;
        self.a.sop1("s_mov_b32", Src::s(u1), Src::lit((z >> 32) as u32))?;
        self.a.sop2("s_cselect_b32", Src::s(t + 1), Src::s(r + 1), Src::s(u1))?;
        self.a.sop2("s_cselect_b32", Src::s(t + 2), Src::s(r + 2), if store { Src::int(0) } else { Src::lit(crate::frame::ZERO_PAGE_LEN) })?;
        self.a.sop1("s_mov_b32", Src::s(t + 3), Src::s(r + 3))?;
        self.a.sopc("s_cmp_lg_u32", Src::s(scc), Src::int(0))?; // SCC restored
        Ok(Src::sn(t, 4))
    }

    fn tmpv(&self, i: u16) -> Src {
        Src::v(self.tv + i)
    }

    // ---- frame

    /// The console SGPR of user dword 0: mesh programs have 8 system SGPRs first.
    fn user_base(&self) -> u8 {
        if self.f.stage == Stage::Mesh { 8 } else { 0 }
    }

    /// The moves that bring user SGPRs into their console places.
    fn user_moves(&self, count: u8, mv: &mut Vec<(u16, Mv)>) {
        for ud in 0..count.min(106 - self.user_base()) {
            let c = usize::from(ud + self.user_base());
            let dst = self.smap[c];
            if dst == NONE || !self.live_in[c] {
                continue;
            }
            if let Some(&card) = self.f.user_sgprs.get(usize::from(ud)).filter(|&&c| c != 0xFF) {
                mv.push((dst, Mv::Mov(u16::from(card))));
            }
        }
    }

    fn copy_user(&mut self, count: u8) -> R {
        let mut mv = Vec::new();
        self.user_moves(count, &mut mv);
        self.par_moves(mv)
    }

    /// Console SGPRs read before written that the frame feeds nothing start at 0: a leftover
    /// carrier value there becomes an address (a page fault at a random place) where the console had a defined one.
    fn zero_unfed(&mut self, user_count: u8, also_fed: &[u16]) -> R {
        for c in 0..106u16 {
            let dst = self.smap[usize::from(c)];
            if dst == NONE || !self.live_in[usize::from(c)] || self.user_fed(c, user_count) || also_fed.contains(&c) {
                continue;
            }
            self.a.sop1("s_mov_b32", Src::s(dst), Src::int(0))?;
        }
        Ok(())
    }

    /// Whether user dword `c` (below `count`) is fed by the frame.
    fn user_fed(&self, c: u16, count: u8) -> bool {
        let Some(c) = c.checked_sub(u16::from(self.user_base())) else { return false };
        c < u16::from(count) && self.f.user_sgprs.get(usize::from(c)).is_some_and(|&k| k != 0xFF)
    }

    /// Emits moves that read card SGPRs and write console places as one parallel move: the body's registers may
    /// overlap the frame's, so a place is written only once nothing still pending reads it (cycles go through `ts`).
    fn par_moves(&mut self, mut mv: Vec<(u16, Mv)>) -> R {
        mv.retain(|(d, m)| !matches!(m, Mv::Mov(s) if s == d));
        while !mv.is_empty() {
            let free = (0..mv.len()).find(|&i| {
                let d = mv[i].0;
                mv.iter().enumerate().all(|(j, (_, m))| j == i || m.src() != d)
            });
            match free {
                Some(i) => {
                    let (d, m) = mv.remove(i);
                    let (dst, src) = (Src::s(d), Src::s(m.src()));
                    match m {
                        Mv::Mov(_) => self.a.sop1("s_mov_b32", dst, src)?,
                        Mv::Lo16(_) => self.a.sop2("s_and_b32", dst, src, Src::lit(0xFFFF))?,
                        Mv::Hi16(_) => self.a.sop2("s_lshr_b32", dst, src, Src::int(16))?,
                    }
                }
                None => {
                    // A cycle: park one place's value in an SGPR no pending move reads or writes.
                    let d = mv[0].0;
                    let ts = (0..106u16)
                        .find(|&r| mv.iter().all(|(x, m)| *x != r && m.src() != r) && !self.smap.contains(&r))
                        .or_else(|| (0..106u16).find(|&r| mv.iter().all(|(x, m)| *x != r && m.src() != r)))
                        .ok_or_else(|| XlateError::Registers("no free SGPR for the prologue's move cycle".into()))?;
                    self.a.sop1("s_mov_b32", Src::s(ts), Src::s(d))?;
                    for (_, m) in &mut mv {
                        m.retarget(d, ts);
                    }
                }
            }
        }
        Ok(())
    }

    /// Compute prologue tail for a wave64 group of fewer than 64 threads: exec = the group's lanes, console
    /// v0..v2 = (x, y, z) of the lane index.
    fn small_group(&mut self, threads: [u32; 3], n: u8) -> R {
        let total = threads.iter().product::<u32>();
        let m = Mods::default();
        self.a.sop1("s_mov_b32", Src::s(code::EXEC), Src::lit(((1u64 << total) - 1) as u32))?;
        self.a.sop1("s_mov_b32", Src::s(code::EXEC + 1), Src::lit(((1u64 << total) - 1 >> 32) as u32))?;
        let lane = self.tmpv(0);
        self.a.vop3("v_mbcnt_lo_u32_b32", lane, &[Src::int(-1), Src::int(0)], m, None)?;
        self.a.vop3("v_mbcnt_hi_u32_b32", lane, &[Src::int(-1), lane], m, None)?;
        // x = lane % X, rest = lane / X; y = rest % Y, z = rest / Y. Lane < 64: q = (lane * ceil(2^16 / d)) >> 16.
        let div = |a: &mut Asm, q: Src, r: Src, x: Src, d: u32| -> R {
            if d.is_power_of_two() {
                a.vop2("v_lshrrev_b32", q, Src::int(d.trailing_zeros() as i32), x, None)?;
                a.vop2("v_and_b32", r, Src::int((d - 1) as i32), x, None)?;
            } else {
                a.vop3("v_mul_u32_u24", q, &[x, Src::lit((1u32 << 16).div_ceil(d))], m, None)?;
                a.vop2("v_lshrrev_b32", q, Src::int(16), q, None)?;
                a.vop3("v_mul_u32_u24", r, &[q, Src::lit(d)], m, None)?;
                a.vop2("v_sub_nc_u32", r, x, r, None)?;
            }
            Ok(())
        };
        let (rest, y_rest, x, y) = (self.tmpv(1), self.tmpv(2), self.tmpv(3), self.tmpv(4));
        div(&mut self.a, rest, x, lane, threads[0].max(1))?;
        div(&mut self.a, y_rest, y, rest, threads[1].max(1))?;
        if n > 2 {
            self.a.vop1("v_mov_b32", self.vreg(2, 1), y_rest)?;
        }
        if n > 1 {
            self.a.vop1("v_mov_b32", self.vreg(1, 1), self.tmpv(4))?;
        }
        self.a.vop1("v_mov_b32", self.vreg(0, 1), self.tmpv(3))?;
        Ok(())
    }

    fn prologue(&mut self, user_count: u8) -> R {
        let sys = self.f.sys.clone();
        match self.f.stage {
            Stage::Compute => {
                let mut mv = Vec::new();
                self.user_moves(user_count, &mut mv);
                if let StageIo::Cs(io) = &self.p.io {
                    let (ids, info) = io.system_sgprs();
                    let wg = sys.workgroup_id;
                    let packed = wg[1].is_some() && wg[1] == wg[2];
                    for k in 0..3 {
                        let (Some(c), Some(card)) = (ids[k], wg[k]) else { continue };
                        let dst = self.smap[usize::from(c)];
                        if dst == NONE || !self.live_in[usize::from(c)] {
                            continue;
                        }
                        let card = u16::from(card);
                        mv.push((dst, match (packed, k) {
                            (true, 1) => Mv::Lo16(card),
                            (true, 2) => Mv::Hi16(card),
                            _ => Mv::Mov(card),
                        }));
                    }
                    self.par_moves(mv)?;
                    let sysfed: Vec<u16> = (0..3).filter(|&k| ids[k].is_some() && wg[k].is_some()).map(|k| u16::from(ids[k].unwrap())).collect();
                    let mut fed = sysfed;
                    fed.extend(info.map(u16::from));
                    self.zero_unfed(user_count, &fed)?;
                    if let Some(c) = info {
                        if self.smap[usize::from(c)] != NONE {
                            return Err(XlateError::Feature("thread-group info SGPR".into()));
                        }
                    }
                    let n = io.thread_id_vgprs();
                    let m = Mods::default();
                    let total = io.threads.iter().product::<u32>();
                    if self.p.wave64 && (1..64).contains(&total) {
                        // A wave64 program whose group is smaller than a wave: the lanes past the group are masked off
                        // and the thread ids come from the lane index, so any wave64 carrier with one wave per group
                        // (e.g. local size 64x1x1) runs it.
                        return self.small_group(io.threads, n);
                    }
                    let tid = Src::v(u16::from(sys.thread_id.unwrap_or(0)));
                    if n > 2 {
                        self.a.vop3("v_bfe_u32", self.vreg(2, 1), &[tid, Src::int(20), Src::int(10)], m, None)?;
                    }
                    if n > 1 {
                        self.a.vop3("v_bfe_u32", self.vreg(1, 1), &[tid, Src::int(10), Src::int(10)], m, None)?;
                    }
                    self.a.vop2("v_and_b32", self.vreg(0, 1), Src::int(0x3FF), tid, None)?;
                }
            }
            Stage::Pixel => {
                if !self.interp.is_empty() {
                    let mut keys: Vec<_> = self.interp.iter().map(|(&k, &v)| (k, v)).collect();
                    keys.sort();
                    let vcc = Src::sn(code::VCC, 2);
                    let exec = Src::sn(code::EXEC, 2);
                    self.a.sop1("s_mov_b32", Src::s(code::M0), Src::s(u16::from(need(sys.prim_mask, "prim_mask")?)))?;
                    self.a.sop1("s_mov_b64", vcc, exec)?;
                    self.a.sop1("s_wqm_b64", exec, exec)?;
                    for ((index, chan), p) in keys {
                        self.a.ds_param_load(p, index, chan, 0, 0)?;
                    }
                    self.a.sop1("s_mov_b64", exec, vcc)?;
                }
                let mut mv = Vec::new();
                self.user_moves(user_count, &mut mv);
                let dst = self.smap[usize::from(user_count)];
                if dst != NONE && self.live_in[usize::from(user_count)] {
                    mv.push((dst, Mv::Mov(u16::from(need(sys.prim_mask, "prim_mask")?))));
                }
                self.par_moves(mv)?;
                self.zero_unfed(user_count, &[u16::from(user_count)])?;
                if let StageIo::Ps { input_addr, .. } = &self.p.io {
                    let (con, _) = PsInputs::layout(*input_addr);
                    for b in 0..16 {
                        if let Some(c) = con[b] {
                            let k = PsInputs::card(&sys, b).ok_or_else(|| XlateError::Feature(format!("pixel input {b} not in the carrier")))?;
                            for j in 0..PsInputs::SIZES[b] {
                                self.a.vop1("v_mov_b32", self.vreg(c + j, 1), Src::v(u16::from(k + j)))?;
                            }
                        }
                    }
                }
            }
            Stage::Vertex => {
                let s0 = Src::s(0);
                let s2 = Src::s(u16::from(need(sys.ngg_counts, "ngg_counts")?));
                let s3 = Src::s(u16::from(need(sys.ngg_wave_info, "ngg_wave_info")?));
                let m = Mods::default();
                self.a.sop1("s_mov_b64", Src::sn(code::EXEC, 2), Src::int(-1))?;
                self.a.vop3("v_mbcnt_lo_u32_b32", Src::v(1), &[Src::int(-1), Src::int(0)], m, None)?;
                self.a.sop2("s_lshr_b32", s0, s3, Src::int(18))?;
                self.a.sop2("s_and_b32", s0, s0, Src::lit(0x3C0))?;
                self.a.vop3("v_mbcnt_hi_u32_b32", Src::v(1), &[Src::int(-1), Src::v(1)], m, None)?;
                self.a.vop2("v_add_nc_u32", Src::v(4), s0, Src::v(1), None)?;
                self.a.sop2("s_bfe_u32", s0, s2, Src::lit(0x9000C))?;
                self.a.vopc("v_cmp_gt_u32", s0, Src::v(4), true)?;
                self.a.sop1("s_and_saveexec_b64", Src::sn(6, 2), Src::sn(code::VCC, 2))?;
                let vi = Src::v(u16::from(need(sys.vertex_index, "vertex_index")?));
                if let Some(r) = &self.rect {
                    let (iter, top, tail) = (r.iter, r.top, r.tail);
                    self.a.branch("s_cbranch_execz", tail)?;
                    // rectangle n / 6 (exact for any u32), slot n % 6
                    let (first, slot2) = (Src::v(RECT_FIRST), Src::v(RECT_SLOT2));
                    self.a.vop3("v_mul_hi_u32", Src::v(1), &[vi, Src::lit(0xAAAA_AAAB)], m, None)?;
                    self.a.vop2("v_lshrrev_b32", Src::v(1), Src::int(2), Src::v(1), None)?;
                    self.a.vop3("v_mul_lo_u32", slot2, &[Src::v(1), Src::int(6)], m, None)?;
                    self.a.vop2("v_sub_nc_u32", slot2, vi, slot2, None)?;
                    self.a.vop2("v_lshlrev_b32", slot2, Src::int(1), slot2, None)?;
                    self.a.vop3("v_mul_lo_u32", first, &[Src::v(1), Src::int(3)], m, None)?;
                    if let Some(b) = sys.base_vertex {
                        self.a.vop2("v_add_nc_u32", first, Src::s(u16::from(b)), first, None)?;
                    }
                    self.a.sop1("s_mov_b32", Src::s(iter), Src::int(0))?;
                    self.a.bind(top);
                    self.copy_user(user_count)?;
                    self.zero_unfed(user_count, &[])?;
                    self.a.vop2("v_add_nc_u32", self.vreg(0, 1), Src::s(iter), first, None)?;
                } else {
                    self.a.branch("s_cbranch_execz", self.body_end)?;
                    self.copy_user(user_count)?;
                    self.zero_unfed(user_count, &[])?;
                    // Console v0: the vertex index with the base vertex; v1/v3: the instance index.
                    match sys.base_vertex {
                        Some(b) => self.a.vop2("v_add_nc_u32", self.vreg(0, 1), Src::s(u16::from(b)), vi, None)?,
                        None => self.a.vop1("v_mov_b32", self.vreg(0, 1), vi)?,
                    }
                }
                if let Some(ii) = sys.instance_index {
                    for c in [1, 3] {
                        if u16::from(c) + self.vbase < self.tv {
                            self.a.vop1("v_mov_b32", self.vreg(c, 1), Src::v(u16::from(ii)))?;
                        }
                    }
                }
            }
            Stage::Mesh => self.mesh_prologue(user_count)?,
            s => return Err(XlateError::Feature(format!("{s:?} frame"))),
        }
        Ok(())
    }

    /// The console starts a mesh program with s3 (its wave's index in the group, bits 24-27), v5 (the group's number
    /// times its lanes) and the user dwords from s8. s0-s7 are the card's and then the frame's: s[0:3] the attribute
    /// ring's V#, s4 the wave's index (for the exports), s5 the ring offset; v0 the lane's index in the group.
    fn mesh_prologue(&mut self, user_count: u8) -> R {
        let sys = self.f.sys.clone();
        let StageIo::Ms(io) = &self.p.io else { return Err(XlateError::Feature("a mesh program without mesh limits".into())) };
        let threads = io.threads;
        if io.outputs.iter().any(|o| o.param & 0x80 != 0) {
            return Err(XlateError::Feature("per-primitive mesh outputs".into()));
        }
        let m = Mods::default();
        let wave = u16::from(need(sys.ngg_wave_info, "ngg_wave_info")?);
        let group = u16::from(need(sys.workgroup_id[0], "workgroup_id")?);
        let ring = u16::from(need(sys.attr_ring_offset, "attr_ring_offset")?);
        if (wave, group, ring) != (3, 4, 5) {
            return Err(XlateError::Feature("a mesh frame with other system registers".into()));
        }
        self.a.sop1("s_mov_b64", Src::sn(code::EXEC, 2), Src::int(-1))?;
        if self.params > 0 {
            // Before the user dwords move: the body's registers may take the table's.
            self.a.sop1("s_getpc_b64", Src::sn(6, 2), Src::c(0))?;
            self.a.sop1("s_sext_i32_i16", Src::s(7), Src::s(7))?;
            self.a.sop1("s_mov_b32", Src::s(6), Src::s(u16::from(need(sys.global_table, "global_table")?)))?;
        }
        let mut mv = Vec::new();
        self.user_moves(user_count, &mut mv);
        if self.smap[3] != NONE && self.live_in[3] {
            mv.push((self.smap[3], Mv::Mov(wave)));
        }
        self.par_moves(mv)?;
        self.zero_unfed(user_count, &[3])?;
        if self.vbase + 5 < self.tv {
            self.a.sop2("s_and_b32", Src::s(4), Src::s(group), Src::lit(0xFFFF))?;
            self.a.sop2("s_mul_i32", Src::s(4), Src::s(4), Src::lit(threads))?;
            self.a.vop1("v_mov_b32", self.vreg(5, 1), Src::s(4))?;
        }
        self.a.sop2("s_bfe_u32", Src::s(4), Src::s(wave), Src::lit(0x40018))?;
        if self.params > 0 {
            self.a.vop3("v_mbcnt_lo_u32_b32", Src::v(0), &[Src::int(-1), Src::int(0)], m, None)?;
            self.a.vop3("v_mbcnt_hi_u32_b32", Src::v(0), &[Src::int(-1), Src::v(0)], m, None)?;
            self.a.vop3("v_lshl_add_u32", Src::v(0), &[Src::s(4), Src::int(6), Src::v(0)], m, None)?;
            self.a.sop2("s_lshl_b32", Src::s(5), Src::s(ring), Src::int(9))?;
            self.a.sop2("s_and_b32", Src::s(5), Src::s(5), Src::lit(0xFFFE00))?;
            self.a.smem("s_load_b128", Src::sn(0, 4), Src::sn(6, 2), ATTR_RING_DESC, None)?;
            self.a.sopp("s_wait_kmcnt", 0)?;
            if self.params > 1 {
                // One vertex's stride in the ring, as the vertex epilogue has it.
                self.a.sop2("s_and_b32", Src::s(1), Src::s(1), Src::lit(0xC000_FFFF))?;
                self.a.sop2("s_or_b32", Src::s(1), Src::s(1), Src::lit(16 * u32::from(self.params) << 16))?;
            }
        }
        Ok(())
    }

    /// A mesh export, made where the program makes it (its lane mask is the export's).
    fn mesh_export(&mut self, target: u8, r: [Option<u16>; 4], done: bool) -> R {
        let m = Mods::default();
        let en = r.iter().enumerate().fold(0, |e, (k, x)| e | u8::from(x.is_some()) << k);
        let regs = r.map(|x| x.unwrap_or(0));
        match target {
            13..=15 => Err(XlateError::Feature("mesh clip distances".into())),
            12 => {
                self.uses.pos_export = true;
                self.a.sop1("s_mov_b32", Src::s(code::M0), Src::s(4))?;
                Ok(self.a.export_row(target, en, regs, done)?)
            }
            // The three vertices: 10 bits each on the console, 9 on the card (8 and an edge flag); bit 31 culls on both.
            20 => {
                self.uses.prim_export = true;
                let (t, x, p) = (self.tmpv(0), self.tmpv(1), Src::v(regs[0]));
                self.a.vop2("v_and_b32", t, Src::lit(0x8000_00FF), p, None)?;
                for (from, to) in [(10, 9), (20, 18)] {
                    self.a.vop3("v_bfe_u32", x, &[p, Src::int(from), Src::int(8)], m, None)?;
                    self.a.vop3("v_lshl_or_b32", t, &[x, Src::int(to), t], m, None)?;
                }
                self.a.sop1("s_mov_b32", Src::s(code::M0), Src::s(4))?;
                Ok(self.a.export_row(20, 1, [self.tv, 0, 0, 0], done)?)
            }
            32..=63 => {
                self.uses.attributes = self.params as u8;
                for (k, x) in r.iter().enumerate() {
                    self.a.vop1("v_mov_b32", self.tmpv(k as u16), x.map_or(Src::int(0), Src::v))?;
                }
                Ok(self.a.vbuffer("buffer_store_b128", &Buf {
                    data: Some(Src::vn(self.tv, 4)),
                    vaddr: Some(Src::v(0)),
                    rsrc: 0,
                    soffset: Src::s(5),
                    offset: 16 * u32::from(target - 32),
                    offen: false,
                    idxen: true,
                    format: 1,
                    tfe: false,
                    th: 7,
                    scope: 2,
                    store: true,
                    atomic: false,
                })?)
            }
            _ => Err(XlateError::Feature(format!("mesh export target {target}"))),
        }
    }

    fn epilogue(&mut self) -> R {
        if self.f.stage != Stage::Vertex {
            return Ok(());
        }
        let sys = self.f.sys.clone();
        let m = Mods::default();
        let (s0, s2) = (Src::s(0), Src::s(u16::from(need(sys.ngg_counts, "ngg_counts")?)));
        self.a.bind(self.body_end);
        if self.rect.is_some() {
            self.rect_loop()?;
        }
        self.a.sop2("s_or_b64", Src::sn(code::EXEC, 2), Src::sn(code::EXEC, 2), Src::sn(6, 2))?;
        // The vertex mask again (the body may have changed VCC).
        self.a.sop2("s_bfe_u32", Src::s(1), s2, Src::lit(0x9000C))?;
        self.a.vopc("v_cmp_gt_u32", Src::s(1), Src::v(4), true)?;
        self.a.sop2("s_bfe_u32", s0, s2, Src::lit(0x90016))?;
        self.a.sop1("s_mov_b64", Src::sn(2, 2), Src::sn(code::EXEC, 2))?;
        self.a.vop3("v_cmpx_gt_u32", Src::sn(code::EXEC, 2), &[s0, Src::v(4)], m, None)?;
        let prim_end = self.a.label();
        self.a.branch("s_cbranch_execz", prim_end)?;
        self.a.export(20, 1, [u16::from(need(sys.prim_data, "prim_data")?), 0, 0, 0], true)?;
        self.uses.prim_export = true;
        self.a.bind(prim_end);
        self.a.sopp("s_wait_expcnt", 0)?;
        self.a.sop2("s_or_b64", Src::sn(code::EXEC, 2), Src::sn(code::EXEC, 2), Src::sn(2, 2))?;
        self.a.sop1("s_and_saveexec_b64", Src::sn(0, 2), Src::sn(code::VCC, 2))?;
        let end = self.a.label();
        self.a.branch("s_cbranch_execz", end)?;
        let params = 64 - self.out_params.leading_zeros();
        if params > 0 {
            let (t, ro) = (u16::from(need(sys.global_table, "global_table")?), u16::from(need(sys.attr_ring_offset, "attr_ring_offset")?));
            self.a.sop1("s_getpc_b64", Src::sn(0, 2), Src::c(0))?;
            self.a.sop1("s_sext_i32_i16", Src::s(1), Src::s(1))?;
            self.a.sop2("s_lshl_b32", Src::s(4), Src::s(ro), Src::int(9))?;
            self.a.sop1("s_mov_b32", Src::s(t + 1), Src::s(1))?;
            self.a.sop2("s_and_b32", Src::s(4), Src::s(4), Src::lit(0xFFFE00))?;
            self.a.smem("s_load_b128", Src::sn(0, 4), Src::sn(t, 2), ATTR_RING_DESC, None)?;
        }
        let npos = 8 - self.out_pos.leading_zeros() as u8;
        for p in 0..npos.max(1) {
            let r = self.out_v + 4 * u16::from(p);
            self.a.export(12 + p, 0xF, [r, r + 1, r + 2, r + 3], p + 1 == npos.max(1))?;
        }
        self.uses.pos_export = true;
        if params > 0 {
            self.a.sopp("s_wait_kmcnt", 0)?;
            if params > 1 {
                // The ring V#'s stride is one vertex's params (16 bytes each): the driver's own VS patches word 1
                // bits 16-29 to 16 x count for more than one (its 3-attribute carrier, `s_or_b32 s1, s1, 0x300000`).
                self.a.sop2("s_and_b32", Src::s(1), Src::s(1), Src::lit(0xC000_FFFF))?;
                self.a.sop2("s_or_b32", Src::s(1), Src::s(1), Src::lit(16 * params << 16))?;
            }
            for k in 0..params as u16 {
                let r = self.out_v + 16 + 4 * k;
                self.a.vbuffer("buffer_store_b128", &Buf {
                    data: Some(Src::vn(r, 4)),
                    vaddr: Some(Src::v(4)),
                    rsrc: 0,
                    soffset: Src::s(4),
                    offset: 16 * u32::from(k),
                    offen: false,
                    idxen: true,
                    format: 1,
                    tfe: false,
                    th: 7,
                    scope: 2,
                    store: true,
                    atomic: false,
                })?;
            }
        }
        self.a.bind(end);
        self.a.sopp("s_endpgm", 0)?;
        Ok(())
    }

    /// The output registers (offsets from an output block) the epilogue exports: positions, then params.
    fn out_channels(&self) -> Vec<u16> {
        let npos = u16::from((8 - self.out_pos.leading_zeros() as u8).max(1));
        let params = 64 - self.out_params.leading_zeros() as u16;
        (0..4 * npos).chain((0..4 * params).map(|c| 16 + c)).collect()
    }

    /// Rectangle form, at the body's end: the loop over the rectangle's 3 console vertices, then the pick of the
    /// lane's vertex into `out_v`. Ends at the epilogue's common part (`Rect::tail`).
    fn rect_loop(&mut self) -> R {
        let Some(&Rect { iter, top, tail, o, sfree }) = self.rect.as_ref() else { return Ok(()) };
        let (out_v, vbase) = (self.out_v, self.vbase);
        let m = Mods::default();
        let exec = Src::sn(code::EXEC, 2);
        let s2 = Src::s(u16::from(need(self.f.sys.ngg_counts, "ngg_counts")?));
        let chans = self.out_channels();
        let pick = self.a.label();
        self.a.sop2("s_or_b64", exec, exec, Src::sn(6, 2))?;
        // Nothing of this run may land in registers the next one writes.
        for w in ["s_wait_loadcnt", "s_wait_samplecnt", "s_wait_kmcnt", "s_wait_dscnt"] {
            self.a.sopp(w, 0)?;
        }
        self.a.sopc("s_cmp_eq_u32", Src::s(iter), Src::int(2))?;
        self.a.branch("s_cbranch_scc1", pick)?;
        for &c in &chans {
            self.a.vop1("v_mov_b32", Src::v(o[0] + c), Src::v(o[1] + c))?;
            self.a.vop1("v_mov_b32", Src::v(o[1] + c), Src::v(out_v + c))?;
        }
        self.a.sop2("s_add_co_u32", Src::s(iter), Src::s(iter), Src::int(1))?;
        self.a.sop2("s_bfe_u32", Src::s(0), s2, Src::lit(0x9000C))?;
        self.a.vopc("v_cmp_gt_u32", Src::s(0), Src::v(4), true)?;
        self.a.sop1("s_and_saveexec_b64", Src::sn(6, 2), Src::sn(code::VCC, 2))?;
        self.a.branch("s_branch", top)?;

        // The pick (all lanes; the body's registers are free): which vertex is the right-angle corner, then the
        // slot's vertex. A corner needs all three w equal and positive, three distinct points, and the corner sharing
        // x with one neighbour and y with the other; with none the fourth vertex is vertex 0 (one triangle drawn).
        self.a.bind(pick);
        let src = |k: usize| if k < 2 { o[k] } else { out_v };
        let mk = |k: u16| Src::sn(sfree + 2 * k, 2);
        let (plain, x, y, x2, is3, a1, a2) = (mk(0), mk(1), mk(2), mk(3), mk(4), mk(5), mk(6));
        let corner = [mk(7), mk(8), mk(9)];
        let cmp = |a: &mut Asm, name: &str, d: Src, s0: Src, s1: Src| a.vop3(name, d, &[s0, s1], m, None);
        let (px, py, pw) = (|k: usize| Src::v(src(k)), |k: usize| Src::v(src(k) + 1), |k: usize| Src::v(src(k) + 3));
        cmp(&mut self.a, "v_cmp_gt_f32", plain, pw(0), Src::int(0))?;
        for k in [1, 2] {
            cmp(&mut self.a, "v_cmp_eq_f32", x, pw(k), pw(0))?;
            self.a.sop2("s_and_b64", plain, plain, x)?;
        }
        for (i, j) in [(0, 1), (0, 2), (1, 2)] {
            cmp(&mut self.a, "v_cmp_eq_f32", x, px(i), px(j))?;
            cmp(&mut self.a, "v_cmp_eq_f32", y, py(i), py(j))?;
            self.a.sop2("s_and_b64", x, x, y)?;
            self.a.sop2("s_and_not1_b64", plain, plain, x)?;
        }
        for i in 0..3 {
            let (a, c) = ((i + 1) % 3, (i + 2) % 3);
            cmp(&mut self.a, "v_cmp_eq_f32", x, px(i), px(a))?;
            cmp(&mut self.a, "v_cmp_eq_f32", y, py(i), py(c))?;
            self.a.sop2("s_and_b64", x, x, y)?;
            cmp(&mut self.a, "v_cmp_eq_f32", x2, px(i), px(c))?;
            cmp(&mut self.a, "v_cmp_eq_f32", y, py(i), py(a))?;
            self.a.sop2("s_and_b64", x2, x2, y)?;
            self.a.sop2("s_or_b64", corner[i], x, x2)?;
            self.a.sop2("s_and_b64", corner[i], corner[i], plain)?;
            for e in 0..i {
                self.a.sop2("s_and_not1_b64", corner[i], corner[i], corner[e])?;
            }
        }
        // Temporaries in the body's first VGPRs (below every output block).
        let t = |k: u16| Src::v(vbase + k);
        let (table, vtx, a3, a, ta, tb, tc, sum) = (t(0), t(1), t(2), t(3), t(4), t(5), t(6), t(7));
        let sel = |a: &mut Asm, d: Src, s0: Src, s1: Src, mask: Src| a.vop3("v_cndmask_b32", d, &[s0, s1, mask], m, None);
        self.a.vop1("v_mov_b32", table, Src::lit(RECT_SLOTS[3]))?;
        for i in 0..3 {
            sel(&mut self.a, table, table, Src::lit(RECT_SLOTS[i]), corner[i])?;
        }
        self.a.vop3("v_bfe_u32", vtx, &[table, Src::v(RECT_SLOT2), Src::int(2)], m, None)?;
        cmp(&mut self.a, "v_cmp_eq_u32", is3, vtx, Src::int(3))?;
        // The fourth vertex of corner c is (A + B) - C with A = c + 1, B = c + 2 (mod 3), C = c.
        self.a.vop1("v_mov_b32", a3, Src::int(0))?;
        sel(&mut self.a, a3, a3, Src::int(1), corner[0])?;
        sel(&mut self.a, a3, a3, Src::int(2), corner[1])?;
        sel(&mut self.a, a, vtx, a3, is3)?;
        cmp(&mut self.a, "v_cmp_eq_u32", a1, a, Src::int(1))?;
        cmp(&mut self.a, "v_cmp_eq_u32", a2, a, Src::int(2))?;
        // B is vertex 1 for corner 2 and vertex 2 for corner 0; C is vertex 1 for corner 1 and vertex 2 for corner 2.
        let (b1, b2, c1, c2) = (corner[2], corner[0], corner[1], corner[2]);
        for &c in &chans {
            let p = [Src::v(o[0] + c), Src::v(o[1] + c), Src::v(out_v + c)];
            for (d, m1, m2) in [(ta, a1, a2), (tb, b1, b2), (tc, c1, c2)] {
                sel(&mut self.a, d, p[0], p[1], m1)?;
                sel(&mut self.a, d, d, p[2], m2)?;
            }
            self.a.vop2("v_add_f32", sum, ta, tb, None)?;
            self.a.vop2("v_sub_f32", sum, sum, tc, None)?;
            sel(&mut self.a, p[2], ta, sum, is3)?;
        }
        self.a.bind(tail);
        Ok(())
    }

    // ---- body

    fn label_of(&self, offset: usize) -> u32 {
        self.labels[&offset]
    }

    fn inst(&mut self, idx: usize, i: &Instruction, waits: &[(&'static str, u16)], far: Option<usize>, last: bool) -> R {
        let name = i.name().ok_or_else(|| unsupported(i))?;
        let f = i.fields(self.lanes == 2);
        match (i.encoding, name) {
            (_, "s_nop" | "s_inst_prefetch" | "s_code_end" | "s_clause" | "s_ttracedata" | "s_waitcnt_depctr"
            | "v_nop" | "v_pipeflush" | "v_clrexcp" | "s_dcache_inv" | "s_gl1_inv" | "s_dcache_wb") => Ok(()),
            (_, "s_waitcnt" | "s_waitcnt_vscnt" | "s_waitcnt_vmcnt" | "s_waitcnt_lgkmcnt" | "s_waitcnt_expcnt") => {
                for &(n, c) in waits {
                    self.a.sopp(n, c)?;
                }
                Ok(())
            }
            (_, "s_endpgm") => {
                if self.f.stage == Stage::Vertex {
                    if !last {
                        self.a.branch("s_branch", self.body_end)?;
                    }
                    Ok(())
                } else {
                    Ok(self.a.sopp("s_endpgm", 0)?)
                }
            }
            (_, "s_barrier") => {
                self.a.sop1("s_barrier_signal", Src::s(0), Src::int(-1))?;
                Ok(self.a.sopp("s_barrier_wait", 0xFFFF)?)
            }
            (Encoding::Sopp, n) if is_branch(n) => {
                if n.starts_with("s_cbranch_cdbg") {
                    return Err(unsupported(i));
                }
                Ok(self.a.branch(n, self.label_of(target(i)))?)
            }
            (Encoding::Sopp, "s_setprio" | "s_sleep" | "s_icache_inv" | "s_setkill" | "s_wait_idle") => {
                Ok(self.a.sopp(name, i.words[0] as u16)?)
            }
            (Encoding::Sopp, "s_sendmsg") => {
                // GS_ALLOC_REQ (9) and INTERRUPT (1) keep their ids on GFX12.
                let imm = i.words[0] as u16;
                if matches!(imm & 0xFF, 1 | 9) {
                    Ok(self.a.sopp("s_sendmsg", imm)?)
                } else {
                    Err(unsupported(i))
                }
            }
            (_, "s_swappc_b64") => self.fetch(i),
            (_, "s_setpc_b64") => match far {
                Some(t) => Ok(self.a.branch("s_branch", self.label_of(t))?),
                None => Err(unsupported(i)),
            },
            (_, "s_getpc_b64") => {
                let Fields::Sop { dst: Some(d), .. } = f else { return Err(unsupported(i)) };
                let d = self.src(d)?;
                self.a.sop1("s_getpc_b64", d.with_n(2), Src::c(0))?;
                let l = self.a.label();
                self.a.bind(l);
                // Console code read through the PC finds the console code: it is appended after ours.
                self.a.sop2("s_add_co_u32", Src::s(d.code), Src::s(d.code), Src::lit(0))?;
                if let Some(enc::Item::I(x)) = self.a.items.last_mut() {
                    x.pcrel = Some((l, (i.offset + 4) as u32));
                }
                self.a.sop2("s_add_co_ci_u32", Src::s(d.code + 1), Src::s(d.code + 1), Src::int(0))?;
                self.blob = true;
                Ok(())
            }
            (Encoding::Sopk, n) if n.starts_with("s_cmpk_") => {
                let Fields::Sop { src, imm: Some(k), .. } = f else { return Err(unsupported(i)) };
                let s0 = self.src(src[0])?;
                let v = if n.ends_with("_i32") { i32::from(k as i16) } else { i32::from(k) };
                let src1 = if n.ends_with("_u32") && v > 64 { Src::lit(v as u32) } else { Src::int(v) };
                Ok(self.a.sopc(&n.replace("s_cmpk_", "s_cmp_"), s0, src1)?)
            }
            (Encoding::Sopk, "s_setreg_imm32_b32" | "s_setreg_b32" | "s_getreg_b32") => {
                let Fields::Sop { dst, src, imm: Some(k), .. } = f else { return Err(unsupported(i)) };
                // The flat-scratch base (hwreg 20/21) is dead in a program that never addresses scratch.
                if matches!(k & 0x3F, 20 | 21) && name != "s_getreg_b32" && !self.uses_scratch {
                    return Ok(());
                }
                // Only MODE (hwreg 1) keeps its id and layout.
                if k & 0x3F != 1 {
                    return Err(XlateError::Feature(format!("{name} hwreg {}", k & 0x3F)));
                }
                match name {
                    "s_setreg_imm32_b32" => {
                        let Some(Operand::Literal(v)) = src.first().copied() else { return Err(unsupported(i)) };
                        Ok(self.a.sopk(name, Src::s(0), k, Some(v))?)
                    }
                    "s_setreg_b32" => Ok(self.a.sopk(name, self.src(src[0])?, k, None)?),
                    _ => Ok(self.a.sopk(name, self.src(dst.ok_or_else(|| unsupported(i))?)?, k, None)?),
                }
            }
            (Encoding::Sopk, _) => {
                let Fields::Sop { dst, src, imm: Some(k), .. } = f else { return Err(unsupported(i)) };
                let d = match (dst, src.first()) {
                    (Some(d), _) => self.src(d)?,
                    (None, Some(&s)) => self.src(s)?,
                    _ => Src::s(0),
                };
                let n12 = rename(name);
                if !has(&n12, Enc::Sopk) {
                    return Err(unsupported(i));
                }
                Ok(self.a.sopk(&n12, d, k, None)?)
            }
            (Encoding::Sop1 | Encoding::Sop2 | Encoding::Sopc, _) => {
                let Fields::Sop { dst, src, .. } = f else { return Err(unsupported(i)) };
                let n12 = rename(name);
                let mut s: Vec<Src> = src.iter().map(|&o| self.src(o)).collect::<R<_>>()?;
                if let (Some(&v), "s_mov_b32") = (self.lit_override.get(&idx), name) {
                    s[0] = Src::lit(v);
                }
                if let Some(&(code, field)) = self.mip_reads.get(&idx) {
                    s = vec![self.src(Operand::Scalar { code, dwords: 1 })?, Src::lit(field)];
                    self.uses.mip_reads += 1;
                }
                let d = dst.map(|d| self.src(d)).transpose()?.unwrap_or(Src::s(0));
                match i.encoding {
                    Encoding::Sop1 if has(&n12, Enc::Sop1) => Ok(self.a.sop1(&n12, d, s.first().copied().unwrap_or(Src::c(0)))?),
                    Encoding::Sop2 if has(&n12, Enc::Sop2) => Ok(self.a.sop2(&n12, d, s[0], s[1])?),
                    Encoding::Sopc if has(&n12, Enc::Sopc) => Ok(self.a.sopc(&n12, s[0], s[1])?),
                    _ => Err(unsupported(i)),
                }
            }
            (Encoding::Smem, _) => {
                let Fields::Smem { data, base, offset, soffset, .. } = f else { return Err(unsupported(i)) };
                let n12 = rename(name);
                if !has(&n12, Enc::Smem) {
                    return Err(unsupported(i));
                }
                let soff = match soffset {
                    Operand::Scalar { code: 125, .. } => None,
                    o => Some(self.src(o)?),
                };
                let d = data.map(|d| self.src(d)).transpose()?.unwrap_or(Src::s(0));
                let b = self.src(base)?;
                // A null address or descriptor reads the zero page (the console reads zeros; the card faults).
                let b = if n12.starts_with("s_buffer_load") { self.null_safe_rsrc(b.code, false)? } else if n12.starts_with("s_load") { self.null_safe_addr(b.code)? } else { b };
                Ok(self.a.smem(&n12, d, b, offset, soff)?)
            }
            (Encoding::Vintrp, _) => self.interp(i, name, f),
            (Encoding::Vop1 | Encoding::Vop2 | Encoding::Vopc | Encoding::Vop3 | Encoding::Vop3p, _) => {
                let Fields::Valu(v) = f else { return Err(unsupported(i)) };
                self.valu(i, name, v)
            }
            (Encoding::Ds, _) => self.ds(i, name, f),
            (Encoding::Mubuf | Encoding::Mtbuf, _) => self.buffer(idx, i, name, f),
            (Encoding::Mimg, _) => self.image(i, name, f),
            (Encoding::Global | Encoding::Flat, _) => self.global(i, name, f),
            (Encoding::Exp, _) => self.export(i, f),
            _ => Err(unsupported(i)),
        }
    }

    fn valu(&mut self, i: &Instruction, name: &str, v: Valu) -> R {
        let m = Mods { abs: v.abs, neg: v.neg, neg_hi: v.neg_hi, opsel: v.opsel, opsel_hi: v.opsel_hi, clamp: v.clamp, omod: v.omod };
        if matches!(name, "v_mad_f32" | "v_mac_f32" | "v_madak_f32" | "v_madmk_f32" | "v_mad_legacy_f32" | "v_mac_legacy_f32") {
            return self.mad(i, name, &v, m);
        }
        if name.starts_with("v_interp_") {
            return self.interp16(i, name, &v);
        }
        let n12 = rename(name);
        let wave64 = self.lanes == 2;
        let d = v.dst.map(|d| self.src(d)).transpose()?.unwrap_or(Src::v(0));
        let carry_in = name.ends_with("_co_ci_u32") || name == "v_cndmask_b32";
        if let Some(sd) = v.sdwa {
            return self.sdwa(i, &n12, &v, sd, d);
        }
        let srcs: Vec<Src> = v.src.iter().map(|&o| self.src(o)).collect::<R<_>>()?;
        if let Some(dpp) = v.dpp {
            let enc = match i.encoding {
                Encoding::Vop1 => Enc::Vop1,
                Encoding::Vop2 => Enc::Vop2,
                Encoding::Vopc => Enc::Vopc,
                _ => return Err(unsupported(i)),
            };
            if !has(&n12, enc) {
                return Err(XlateError::Feature(format!("DPP {name}")));
            }
            let dpp = match dpp {
                Dpp::Row { ctrl, row_mask, bank_mask, bound_ctrl, fi } => {
                    enc::Dpp::Row { ctrl, row_mask, bank_mask, bound_ctrl, fi, neg: v.neg, abs: v.abs }
                }
                Dpp::Lanes { sel, fi } => enc::Dpp::Lanes { sel, fi },
            };
            return Ok(self.a.vop_dpp(&n12, enc, d, srcs[0], srcs.get(1).copied(), dpp, wave64)?);
        }
        let plain = m == Mods { opsel_hi: m.opsel_hi, neg_hi: m.neg_hi, ..Mods::default() };
        match i.encoding {
            Encoding::Vop1 if has(&n12, Enc::Vop1) => return Ok(self.a.vop1(&n12, d, srcs[0])?),
            Encoding::Vop2 if has(&n12, Enc::Vop2) && srcs[1].is_vgpr() || n12.ends_with("mk_f32") || n12.ends_with("ak_f32") => {
                if n12.ends_with("mk_f32") {
                    return Ok(self.a.vop2(&n12, d, srcs[0], srcs[2], Some(srcs[1].lit))?);
                }
                if n12.ends_with("ak_f32") {
                    return Ok(self.a.vop2(&n12, d, srcs[0], srcs[1], Some(srcs[2].lit))?);
                }
                return Ok(self.a.vop2(&n12, d, srcs[0], srcs[1], None)?);
            }
            Encoding::Vopc if has(&n12, Enc::Vopc) => return Ok(self.a.vopc(&n12, srcs[0], srcs[1], wave64)?),
            Encoding::Vop3p => return Ok(self.a.vop3p(&n12, d, &srcs, m)?),
            _ => {}
        }
        if !has(&n12, Enc::Vop3) {
            return Err(unsupported(i));
        }
        let _ = plain;
        // VOP3 form: compares write VCC/EXEC explicitly, carry ops name VCC.
        let d = match i.encoding {
            Encoding::Vopc if n12.starts_with("v_cmpx") => Src::sn(code::EXEC, self.lanes),
            Encoding::Vopc => Src::sn(code::VCC, self.lanes),
            _ => d,
        };
        let sdst = match (i.encoding, v.carry) {
            (_, Some(c)) => Some(self.src(c)?),
            _ => None,
        };
        let srcs = if carry_in && i.encoding == Encoding::Vop2 { srcs } else { srcs };
        Ok(self.a.vop3(&n12, d, &srcs, m, sdst)?)
    }

    /// v_mad/v_mac (not fused, gone on GFX12): multiply then add.
    fn mad(&mut self, i: &Instruction, name: &str, v: &Valu, m: Mods) -> R {
        let s: Vec<Src> = v.src.iter().map(|&o| self.src(o)).collect::<R<_>>()?;
        let d = self.src(v.dst.ok_or_else(|| unsupported(i))?)?;
        let (a, b, c) = match name {
            "v_madmk_f32" => (s[0], s[1], s[2]),
            "v_mac_f32" | "v_mac_legacy_f32" => (s[0], s[1], d),
            _ => (s[0], s[1], s[2]),
        };
        let mul = if name.contains("legacy") { "v_mul_dx9_zero_f32" } else { "v_mul_f32" };
        let t = self.tmpv(0);
        self.a.vop3(mul, t, &[a, b], Mods { abs: m.abs & 3, neg: m.neg & 3, ..Mods::default() }, None)?;
        let (ca, cn) = (m.abs >> 2 & 1, m.neg >> 2 & 1);
        Ok(self.a.vop3("v_add_f32", d, &[t, c], Mods { abs: ca << 1, neg: cn << 1, clamp: m.clamp, omod: m.omod, ..Mods::default() }, None)?)
    }

    /// SDWA (gone on GFX12): extract the selected bytes/words, run the op, insert the result.
    fn sdwa(&mut self, i: &Instruction, n12: &str, v: &Valu, sd: Sdwa, d: Src) -> R {
        if !has(n12, Enc::Vop3) {
            return Err(unsupported(i));
        }
        let half = n12.ends_with("_f16") || n12.ends_with("_u16") || n12.ends_with("_i16");
        let mut srcs = Vec::new();
        let mut opsel = 0u8;
        let nsrc = v.src.len().min(2);
        for k in 0..nsrc {
            let s = self.src(v.src[k])?;
            let sel = sd.src_sel[k];
            let s = match sel {
                6 => s,
                4 if half => s,
                5 if half => {
                    opsel |= 1 << k;
                    s
                }
                _ => {
                    let (off, width) = if sel < 4 { (8 * sel, 8) } else { (16 * (sel - 4), 16) };
                    let t = self.tmpv(1 + k as u16);
                    let op = if sd.sext >> k & 1 != 0 { "v_bfe_i32" } else { "v_bfe_u32" };
                    self.a.vop3(op, t, &[s, Src::int(i32::from(off)), Src::int(width)], Mods::default(), None)?;
                    t
                }
            };
            srcs.push(s);
        }
        for k in nsrc..v.src.len() {
            srcs.push(self.src(v.src[k])?);
        }
        let m = Mods { abs: v.abs, neg: v.neg, opsel, clamp: v.clamp, omod: v.omod, ..Mods::default() };
        if i.encoding == Encoding::Vopc {
            let d = if n12.starts_with("v_cmpx") { Src::sn(code::EXEC, self.lanes) } else { d };
            return Ok(self.a.vop3(n12, d, &srcs, m, None)?);
        }
        let carry = if n12.ends_with("_co_ci_u32") { Some(Src::sn(code::VCC, self.lanes)) } else { None };
        if sd.dst_sel == 6 {
            return Ok(self.a.vop3(n12, d, &srcs, m, carry)?);
        }
        let r = self.tmpv(3);
        self.a.vop3(n12, r, &srcs, m, carry)?;
        let (off, width) = if sd.dst_sel < 4 { (8 * u32::from(sd.dst_sel), 8u32) } else { (16 * u32::from(sd.dst_sel - 4), 16) };
        let mask = ((1u64 << width) - 1) as u32;
        let z = Mods::default();
        match sd.dst_unused {
            2 => {
                let t = self.tmpv(4);
                self.a.vop2("v_lshlrev_b32", t, Src::int(off as i32), r, None)?;
                self.a.vop3("v_bfi_b32", d, &[Src::lit(mask << off), t, d], z, None)?;
            }
            u => {
                let op = if u == 1 { "v_bfe_i32" } else { "v_bfe_u32" };
                self.a.vop3(op, r, &[r, Src::int(0), Src::int(width as i32)], z, None)?;
                self.a.vop2("v_lshlrev_b32", d, Src::int(off as i32), r, None)?;
            }
        }
        Ok(())
    }

    fn interp(&mut self, i: &Instruction, name: &str, f: Fields) -> R {
        let Fields::Vintrp { dst, src, attr: Operand::Attr { index, chan, .. } } = f else { return Err(unsupported(i)) };
        let d = self.src(dst)?.vgpr();
        let p = *self.interp.get(&(index, chan)).ok_or_else(|| XlateError::Feature("interpolation outside a pixel frame".into()))?;
        self.uses.interp_attrs = self.uses.interp_attrs.max(index + 1);
        match name {
            "v_interp_p1_f32" => {
                let vi = self.src(src)?.vgpr();
                Ok(self.a.vinterp("v_interp_p10_f32", d, [p, vi, p], 0, 0)?)
            }
            "v_interp_p2_f32" => {
                let vj = self.src(src)?.vgpr();
                Ok(self.a.vinterp("v_interp_p2_f32", d, [p, vj, d], 0, 7)?)
            }
            _ => {
                let Operand::Const(param) = src else { return Err(unsupported(i)) };
                // GFX10 names the vertices P10 = 0 (vertex 1), P20 = 1 (vertex 2), P0 = 2 (vertex 0); ds_param_load
                // leaves vertex k's value in quad lane k (Mesa ACO: param = (vertex + 2) % 3, quad_perm vertex).
                let q = u16::from((param & 3) + 1) % 3;
                self.a.sopp("s_wait_expcnt", 0)?;
                let dpp = enc::Dpp::Row { ctrl: q | q << 2 | q << 4 | q << 6, row_mask: 15, bank_mask: 15, bound_ctrl: false, fi: false, neg: 0, abs: 0 };
                Ok(self.a.vop_dpp("v_mov_b32", Enc::Vop1, Src::v(d), Src::v(p), None, dpp, self.lanes == 2)?)
            }
        }
    }

    /// The 16-bit interpolation pair: `v_interp_p1ll_f16` is P10.f16 x I + P0.f16 in 32 bits, `v_interp_p2_f16` is
    /// P20.f16 x J + that, in a 16-bit half; `high` picks the attribute's half.
    fn interp16(&mut self, i: &Instruction, name: &str, v: &Valu) -> R {
        let (Some(&Operand::Attr { index, chan, high }), Some(dst)) = (v.src.first(), v.dst) else { return Err(unsupported(i)) };
        if v.neg != 0 || v.abs != 0 || v.omod != 0 || v.clamp || v.opsel & 7 != 0 {
            return Err(XlateError::Feature(format!("{name} with modifiers")));
        }
        let d = self.src(dst)?.vgpr();
        let p = *self.interp.get(&(index, chan)).ok_or_else(|| XlateError::Feature("interpolation outside a pixel frame".into()))?;
        self.uses.interp_attrs = self.uses.interp_attrs.max(index + 1);
        let h = u8::from(high);
        match (name, &v.src[1..]) {
            ("v_interp_p1ll_f16", &[bary @ Operand::Vector { .. }]) => {
                let vi = self.src(bary)?.vgpr();
                Ok(self.a.vinterp("v_interp_p10_f16_f32", d, [p, vi, p], h | h << 2, 0)?)
            }
            ("v_interp_p2_f16", &[bary @ Operand::Vector { .. }, first @ Operand::Vector { .. }]) => {
                let (vj, x) = (self.src(bary)?.vgpr(), self.src(first)?.vgpr());
                Ok(self.a.vinterp("v_interp_p2_f16_f32", d, [p, vj, x], h | v.opsel & 8, 7)?)
            }
            _ => Err(unsupported(i)),
        }
    }

    fn ds(&mut self, i: &Instruction, name: &str, f: Fields) -> R {
        let Fields::Ds { dst, addr, mut data, offset0, offset1, gds } = f else { return Err(unsupported(i)) };
        if gds {
            return Err(XlateError::Feature("GDS".into()));
        }
        let n12 = rename(name);
        if !has(&n12, Enc::Ds) {
            return Err(unsupported(i));
        }
        if name.starts_with("ds_cmpst") {
            data.swap(0, 1);
        }
        self.uses.lds = true;
        let d = dst.map(|o| self.src(o)).transpose()?;
        let a = addr.map(|o| self.src(o)).transpose()?;
        let d0 = data.first().map(|&o| self.src(o)).transpose()?;
        let d1 = data.get(1).map(|&o| self.src(o)).transpose()?;
        Ok(self.a.ds(&n12, d, a, [d0, d1], offset0, offset1)?)
    }

    fn buffer(&mut self, idx: usize, i: &Instruction, name: &str, f: Fields) -> R {
        let Fields::Buffer { data, addr, rsrc, soffset, offset, offen, idxen, format, lds, tfe, cache } = f else {
            return Err(unsupported(i));
        };
        if lds {
            return Err(XlateError::Feature("buffer load to LDS".into()));
        }
        let n12 = rename(name);
        if !has(&n12, Enc::Vbuffer) {
            return Err(unsupported(i));
        }
        let atomic = name.contains("atomic");
        let store = name.contains("store");
        let (soffset, extra) = match soffset {
            Operand::Const(c @ 128..=192) => (Src::s(code::NULL), u32::from(c - 128)),
            Operand::Const(_) | Operand::Literal(_) => return Err(XlateError::Feature("buffer soffset constant".into())),
            o => (self.src(o)?, 0),
        };
        let typed = name.contains("_format");
        let mut temps = self.guard.then(|| Temps::at(self.ts));
        if typed && temps.is_none() {
            temps = self.borrowed.get(&idx).copied();
        }
        let r = self.null_safe_rsrc_in(temps, self.src(rsrc)?.code, store || atomic)?.code;
        let mut b = Buf {
            data: data.map(|o| self.src(o)).transpose()?,
            vaddr: if offen || idxen { Some(self.src(addr)?) } else { None },
            rsrc: r,
            soffset,
            offset: u32::from(offset) + extra,
            offen,
            idxen,
            format: format.map_or(1, |f| FORMAT_10_TO_12[usize::from(f & 0x7F)]),
            tfe,
            th: u8::from(atomic && cache.glc),
            scope: if !atomic && cache.glc { 2 } else { 0 },
            store,
            atomic,
        };
        if typed {
            self.typed_safe(&mut b, format.is_some(), temps)?;
        }
        Ok(self.a.vbuffer(&n12, &b)?)
    }

    /// Makes a typed access one the card can take without hanging ([`crate::typed`]). The descriptor is the null
    /// guard's copy in `temps`. An access with its own format (`tbuffer`) goes by byte offset through an unstrided
    /// descriptor: the title's go so already, through root buffers whose stride of 1 is less than the element. One
    /// with the descriptor's format has the descriptor tested.
    fn typed_safe(&mut self, b: &mut Buf, own_format: bool, temps: Option<Temps>) -> R {
        let Some(t) = temps else {
            // No temporaries: the views the layer writes are safe by themselves for an access by index alone.
            return if own_format || b.offen || b.soffset.code != code::NULL {
                Err(XlateError::Registers("no temporaries for a typed access by offset".into()))
            } else {
                Ok(())
            };
        };
        let bytes = if own_format {
            match crate::typed::element_bytes(u32::from(b.format)) {
                Some(n) => n,
                None => {
                    b.format = 20;
                    crate::typed::refuse(&mut self.a, t)?;
                    4
                }
            }
        } else {
            let by_index = !b.offen && b.soffset.code == code::NULL;
            crate::typed::gate(&mut self.a, t, if by_index { b.offset } else { 0 })?;
            if by_index {
                return Ok(());
            }
            // The format is known only on the card: rounded as for 4 bytes.
            4
        };
        let index = b.vaddr.filter(|_| b.idxen).map(|a| a.with_n(1));
        let voffset = b.vaddr.filter(|_| b.offen).map(|a| Src::v(a.vgpr() + u16::from(b.idxen)));
        let tv = self.tmpv(0);
        let at = crate::typed::flat(&mut self.a, t, tv, bytes, index, voffset, b.soffset, b.offset)?;
        (b.vaddr, b.soffset, b.offset) = (at.vaddr, at.soffset, at.offset);
        (b.idxen, b.offen) = (false, at.vaddr.is_some());
        Ok(())
    }

    fn image(&mut self, i: &Instruction, name: &str, f: Fields) -> R {
        let Fields::Image { data, addr, rsrc, sampler, dmask, dim, unorm, r128, a16, d16, tfe, lwe, cache } = f else {
            return Err(unsupported(i));
        };
        if lwe {
            return Err(XlateError::Feature("image lwe".into()));
        }
        let mut n12 = rename(name);
        let enc = if sampler.is_some() { Enc::Vsample } else { Enc::Vimage };
        let offset_lowered = matches!(name, "image_gather4_l_o" | "image_gather4_c_l_o");
        if !offset_lowered && !has(&n12, enc) {
            return Err(unsupported(i));
        }
        if r128 && sampler.is_some() {
            return Err(XlateError::Feature("sampled image with a 128-bit T#".into()));
        }
        self.uses.image_ops = true;
        // One VGPR per address.
        let mut regs: Vec<u16> = Vec::new();
        for o in addr {
            let s = self.src(o)?;
            regs.extend((0..u16::from(s.n)).map(|k| s.vgpr() + k));
        }
        if offset_lowered {
            // gfx12 has no gather4 with both an explicit LOD and texel offsets: the offsets move the coordinates by
            // offset / (size at that LOD) and the gather goes without them.
            let compare = name.contains("_c_");
            if dim != 1 || regs.len() != 4 + usize::from(compare) {
                return Err(XlateError::Feature(format!("{name} outside 2D")));
            }
            let (off, s0, t0, lod) = (regs[0], regs[1 + usize::from(compare)], regs[2 + usize::from(compare)], regs[regs.len() - 1]);
            let rsrc_code = self.src(rsrc)?.code;
            let [mip, w, h, ox, oy, ..] = std::array::from_fn::<u16, 8, _>(|k| self.tv + k as u16);
            let m = Mods::default();
            self.a.vop1("v_rndne_f32", Src::v(mip), Src::v(lod))?;
            self.a.vop1("v_cvt_u32_f32", Src::v(mip), Src::v(mip))?;
            self.a.image("image_get_resinfo", &Img {
                data: Src::vn(w, 2),
                addr: vec![Src::v(mip)],
                rsrc: rsrc_code,
                samp: None,
                dmask: 3,
                dim: 1,
                unorm: false,
                a16: false,
                d16: false,
                tfe: false,
                r128,
                th: 0,
                scope: 0,
                store: false,
                atomic: false,
            })?;
            self.a.sopp("s_wait_loadcnt", 0)?;
            for (v, size, bit, c) in [(ox, w, 0, s0), (oy, h, 8, t0)] {
                self.a.vop1("v_cvt_f32_u32", Src::v(size), Src::v(size))?;
                self.a.vop1("v_rcp_f32", Src::v(size), Src::v(size))?;
                self.a.vop3("v_bfe_i32", Src::v(v), &[Src::v(off), Src::int(bit), Src::int(6)], m, None)?;
                self.a.vop1("v_cvt_f32_i32", Src::v(v), Src::v(v))?;
                self.a.vop3("v_fma_f32", Src::v(v), &[Src::v(v), Src::v(size), Src::v(c)], m, None)?;
            }
            let mut moved = Vec::with_capacity(regs.len() - 1);
            if compare {
                moved.push(regs[1]);
            }
            moved.extend([ox, oy, lod]);
            regs = moved;
            n12 = if compare { "image_gather4_c_l" } else { "image_gather4_l" };
        }
        let fields = if sampler.is_some() { 4 } else { 5 };
        let mut list: Vec<Src> = Vec::new();
        if regs.len() <= fields {
            list.extend(regs.iter().map(|&r| Src::v(r)));
        } else {
            list.extend(regs[..fields - 1].iter().map(|&r| Src::v(r)));
            let rest = &regs[fields - 1..];
            let contiguous = rest.windows(2).all(|w| w[1] == w[0] + 1);
            let start = if contiguous {
                rest[0]
            } else {
                let t = self.vnext;
                for (k, &r) in rest.iter().enumerate() {
                    self.a.vop1("v_mov_b32", Src::v(t + k as u16), Src::v(r))?;
                }
                self.vnext = self.vnext.max(t + rest.len() as u16);
                t
            };
            list.push(Src::vn(start, rest.len() as u8));
        }
        let atomic = name.contains("atomic");
        let store = name.starts_with("image_store");
        let im = Img {
            data: self.src(data)?,
            addr: list,
            rsrc: self.src(rsrc)?.code,
            samp: sampler.map(|s| self.src(s)).transpose()?.map(|s| s.code),
            dmask,
            dim,
            unorm,
            a16,
            d16,
            tfe,
            r128,
            th: u8::from(atomic && cache.glc),
            scope: if !atomic && cache.glc { 2 } else { 0 },
            store,
            atomic,
        };
        Ok(self.a.image(&n12, &im)?)
    }

    fn global(&mut self, i: &Instruction, name: &str, f: Fields) -> R {
        let Fields::Flat { dst, addr, data, saddr, offset, lds, cache } = f else { return Err(unsupported(i)) };
        if lds {
            return Err(XlateError::Feature("global load to LDS".into()));
        }
        let flat = i.encoding == Encoding::Flat;
        let n12 = rename(name);
        if !has(&n12, if flat { Enc::Vflat } else { Enc::Vglobal }) {
            return Err(unsupported(i));
        }
        let saddr = match saddr {
            Some(Operand::Scalar { code: 125, .. }) | None => None,
            Some(o) => Some(self.src(o)?),
        };
        let atomic = name.contains("atomic");
        Ok(self.a.global(
            &n12,
            flat,
            dst.map(|o| self.src(o)).transpose()?,
            self.src(addr.ok_or_else(|| unsupported(i))?)?,
            data.map(|o| self.src(o)).transpose()?,
            saddr,
            i32::from(offset),
            u8::from(atomic && cache.glc),
            if !atomic && cache.glc { 2 } else { 0 },
        )?)
    }

    fn export(&mut self, i: &Instruction, f: Fields) -> R {
        let Fields::Exp { target, src, compr, done, .. } = f else { return Err(unsupported(i)) };
        let mut rr = [None; 4];
        for k in 0..4 {
            rr[k] = src[k].map(|o| self.src(o).map(|s| s.vgpr())).transpose()?;
        }
        let reg = |k: usize| rr[k];
        match self.f.stage {
            Stage::Pixel => {
                let (en, regs) = if compr {
                    let lo = reg(0).or(reg(1));
                    let hi = reg(2).or(reg(3));
                    (u8::from(lo.is_some()) | u8::from(hi.is_some()) << 1, [lo.unwrap_or(0), hi.unwrap_or(0), 0, 0])
                } else {
                    let r: [Option<u16>; 4] = rr;
                    (r.iter().enumerate().fold(0, |e, (k, x)| e | u8::from(x.is_some()) << k), r.map(|x| x.unwrap_or(0)))
                };
                match target {
                    0..=7 => {
                        self.uses.mrt_mask |= 1 << target;
                        if compr {
                            self.uses.mrt_fp16 |= 1 << target;
                        }
                        Ok(self.a.export(target, en, regs, done)?)
                    }
                    8 => {
                        self.uses.depth_export = true;
                        Ok(self.a.export(8, en, regs, done)?)
                    }
                    9 => Ok(self.a.export(0, 0, [0; 4], done)?),
                    _ => Err(XlateError::Feature(format!("pixel export target {target}"))),
                }
            }
            Stage::Vertex => {
                let base = match target {
                    12..=15 => {
                        self.out_pos |= 1 << (target - 12);
                        self.out_v + 4 * u16::from(target - 12)
                    }
                    32..=63 => {
                        self.out_params |= 1 << (target - 32);
                        self.uses.attributes = self.uses.attributes.max(target - 31);
                        self.out_v + 16 + 4 * u16::from(target - 32)
                    }
                    _ => return Err(XlateError::Feature(format!("vertex export target {target}"))),
                };
                if compr {
                    return Err(XlateError::Feature("packed vertex export".into()));
                }
                for k in 0..4 {
                    if let Some(r) = reg(k) {
                        self.a.vop1("v_mov_b32", Src::v(base + k as u16), Src::v(r))?;
                    }
                }
                Ok(())
            }
            Stage::Mesh if !compr => self.mesh_export(target, rr, done),
            _ => Err(XlateError::Feature(format!("export in {:?}", self.f.stage))),
        }
    }

    /// The console fetch shader call: each vertex input loaded through its typed V# in the frame's vertex table.
    fn fetch(&mut self, i: &Instruction) -> R {
        let table = self.f.user_sgprs.get(VERTEX_TABLE_DWORD).copied().filter(|&c| c != 0xFF);
        let (StageIo::Vs { inputs, .. }, Some(table)) = (&self.p.io, table) else {
            return Err(XlateError::Feature("fetch shader call without a vertex table".into()));
        };
        let _ = i;
        let t = self.ts;
        self.a.sop1("s_mov_b32", Src::s(t + 4), Src::s(u16::from(table)))?;
        self.a.sop1("s_mov_b32", Src::s(t + 5), Src::int(0))?;
        for (k, inp) in inputs.iter().enumerate() {
            let chans = 8 - (inp.mask & 0xF).leading_zeros() as u8;
            if chans == 0 {
                continue;
            }
            self.a.smem("s_load_b128", Src::sn(t, 4), Src::sn(t + 4, 2), 16 * k as i32, None)?;
            self.a.sopp("s_wait_kmcnt", 0)?;
            let op = ["buffer_load_format_x", "buffer_load_format_xy", "buffer_load_format_xyz", "buffer_load_format_xyzw"][usize::from(chans - 1)];
            self.a.vbuffer(op, &Buf {
                data: Some(self.vreg(inp.vgpr, chans)),
                vaddr: Some(self.vreg(0, 1)),
                rsrc: t,
                soffset: Src::s(code::NULL),
                offset: 0,
                offen: false,
                idxen: true,
                format: 1,
                tfe: false,
                th: 0,
                scope: 0,
                store: false,
                atomic: false,
            })?;
        }
        self.a.sopp("s_wait_loadcnt", 0)?;
        Ok(())
    }
}

/// Far jumps: `s_getpc_b64 s[n:n+1]`, `s_add_u32|s_sub_u32 sn, sn, lit`, `s_addc_u32|s_subb_u32`, `s_setpc_b64`.
/// Returns setpc index -> target offset, and the indices the jump replaces.
fn far_jumps(insts: &[Instruction]) -> (HashMap<usize, usize>, HashSet<usize>) {
    let mut jumps = HashMap::new();
    let mut skip = HashSet::new();
    for k in 0..insts.len() {
        if insts[k].name() != Some("s_getpc_b64") || k + 3 >= insts.len() {
            continue;
        }
        let n = insts[k].words[0] >> 16 & 0x7F;
        let (a, b, c) = (&insts[k + 1], &insts[k + 2], &insts[k + 3]);
        let add = a.name();
        let lit_ok = a.words.len() == 2 && a.words[0] >> 16 & 0x7F == n && a.words[0] & 0xFF == n && a.words[0] >> 8 & 0xFF == 0xFF;
        let carry_ok = matches!(b.name(), Some("s_addc_u32" | "s_subb_u32")) && b.words[0] >> 16 & 0x7F == n + 1;
        if matches!(add, Some("s_add_u32" | "s_sub_u32")) && lit_ok && carry_ok && c.name() == Some("s_setpc_b64") && c.words[0] & 0xFF == n {
            let lit = i64::from(a.words[1] as i32);
            let delta = if add == Some("s_add_u32") { lit } else { -lit };
            let t = (insts[k].offset as i64 + 4 + delta) as usize;
            jumps.insert(k + 3, t);
            skip.extend([k, k + 1, k + 2]);
        }
    }
    (jumps, skip)
}

/// For buffer ops whose V# dword 3 was set by `s_mov_b32 literal` in the same block: the literal with FORMAT remapped
/// (by instruction index); and the buffer ops whose V# was loaded from memory.
fn rsrc_origins(insts: &[Instruction], targets: &HashSet<usize>, wave64: bool) -> (HashMap<usize, u32>, HashSet<usize>) {
    let mut lits = HashMap::new();
    let mut loaded = HashSet::new();
    for (k, i) in insts.iter().enumerate() {
        if !matches!(i.encoding, Encoding::Mubuf | Encoding::Mtbuf) {
            continue;
        }
        let Fields::Buffer { rsrc: Operand::Scalar { code: r, .. }, .. } = i.fields(wave64) else { continue };
        let want = r + 3;
        let mut j = k;
        while j > 0 {
            if targets.contains(&insts[j].offset) {
                break;
            }
            j -= 1;
            let covers = |o: Option<Operand>| matches!(o, Some(Operand::Scalar { code, dwords }) if code <= want && want < code + dwords);
            match insts[j].fields(wave64) {
                Fields::Sop { dst, src, .. } if covers(dst) => {
                    if insts[j].name() == Some("s_mov_b32") {
                        if let Some(Operand::Literal(v)) = src.first() {
                            let fmt = (v >> 12 & 0x7F) as usize;
                            let new = v & !(0x7F << 12) & !(1 << 24) | u32::from(FORMAT_10_TO_12[fmt]) << 12;
                            lits.insert(j, new);
                        }
                    }
                    break;
                }
                Fields::Smem { data, .. } if covers(data) => {
                    loaded.insert(k);
                    break;
                }
                Fields::Valu(v) if covers(v.dst) => break,
                _ => {}
            }
            if insts[j].encoding == Encoding::Sopp && insts[j].name().is_some_and(is_branch) {
                break;
            }
        }
    }
    samplers_to_gfx12(insts, targets, wave64, &mut lits);
    (lits, loaded)
}

/// GFX10 S# words 1-3 in their GFX12 places: max LOD one bit up, the mip filter split over words 2 and 3, the border
/// colour pointer and type in word 3, word 2 bit 28 cleared.
pub(crate) fn ssharp_gfx10_to_gfx12(s: [u32; 4]) -> [u32; 4] {
    let border = (s[3] & 0xFFF) << 18 | s[3] & 0xC000_0000;
    let w1 = s[1] & 0xF000_0FFF | (s[1] & 0x00FF_F000) << 1;
    let w2 = s[2] & 0x2FFF_FFFF | (s[1] & 0x0300_0000) << 6;
    let w3 = (s[1] & 0x0C00_0000) >> 26 | border;
    [s[0], w1, w2, w3]
}

/// Samplers an image op takes from constants moved in its block (the UI's pixel programs build theirs so): the
/// moves of words 1-3 get the GFX12 words. A sampler loaded from memory is the card's own (the heaps hold card S#s).
fn samplers_to_gfx12(insts: &[Instruction], targets: &HashSet<usize>, wave64: bool, lits: &mut HashMap<usize, u32>) {
    for (k, i) in insts.iter().enumerate() {
        let Fields::Image { sampler: Some(Operand::Scalar { code: r, .. }), .. } = i.fields(wave64) else { continue };
        // The defining move of each word: (instruction, value), if a constant `s_mov_b32` in the block.
        let def = |want: u8| -> Option<(usize, u32)> {
            let mut j = k;
            while j > 0 {
                if targets.contains(&insts[j].offset) {
                    return None;
                }
                j -= 1;
                let covers = |o: Option<Operand>| matches!(o, Some(Operand::Scalar { code, dwords }) if code <= want && want < code + dwords);
                match insts[j].fields(wave64) {
                    Fields::Sop { dst, src, .. } if covers(dst) => {
                        if insts[j].name() != Some("s_mov_b32") {
                            return None;
                        }
                        return match src.first() {
                            Some(Operand::Literal(v)) => Some((j, *v)),
                            Some(Operand::Const(c @ 128..=192)) => Some((j, u32::from(*c) - 128)),
                            Some(Operand::Const(c @ 193..=208)) => Some((j, (192i32 - i32::from(*c)) as u32)),
                            _ => None,
                        };
                    }
                    Fields::Smem { data, .. } if covers(data) => return None,
                    Fields::Valu(v) if covers(v.dst) => return None,
                    _ => {}
                }
                if insts[j].encoding == Encoding::Sopp && insts[j].name().is_some_and(is_branch) {
                    return None;
                }
            }
            None
        };
        let (Some(d1), Some(d2), Some(d3)) = (def(r + 1), def(r + 2), def(r + 3)) else { continue };
        let w = ssharp_gfx10_to_gfx12([0, d1.1, d2.1, d3.1]);
        for (d, v) in [(d1, w[1]), (d2, w[2]), (d3, w[3])] {
            lits.insert(d.0, v);
        }
    }
}

pub(crate) fn translate(p: &NativeProgram, code: &[u8], f: &Frame, rect: bool) -> Result<Translated, XlateError> {
    if p.wave64 != f.wave64 {
        return Err(XlateError::Feature("wave size differs from the frame".into()));
    }
    if rect && (f.stage != Stage::Vertex || !f.wave64) {
        return Err(XlateError::Feature("rectangle list outside a wave64 vertex frame".into()));
    }
    let insts = gfx10::decode(code).map_err(|e| XlateError::Decode(e.to_string()))?;
    let wave64 = p.wave64;
    // First unsupported mnemonic, in program order.
    for i in &insts {
        match i.name() {
            Some(n) if supported(n) => {}
            _ => return Err(unsupported(i)),
        }
    }
    let (far, skip) = far_jumps(&insts);
    let fields: Vec<Fields> = insts.iter().map(|i| i.fields(wave64)).collect();

    // Registers used.
    let mut sused = [false; 106];
    let mut vmax: u16 = p.vgprs;
    let mut movrel = false;
    for (k, fl) in fields.iter().enumerate() {
        if skip.contains(&k) {
            continue;
        }
        if insts[k].name().is_some_and(|n| n.contains("movrel")) {
            movrel = true;
        }
        for o in operands(fl) {
            match o {
                Operand::Scalar { code, dwords } if code < 106 => {
                    for c in code..(code + dwords).min(106) {
                        sused[usize::from(c)] = true;
                    }
                }
                Operand::Vector { reg, dwords } => vmax = vmax.max(u16::from(reg) + u16::from(dwords)),
                _ => {}
            }
        }
    }
    // Console SGPRs whose first access in program order is a read.
    let mut live_in = [false; 106];
    let mut seen = [false; 106];
    for (k, (i, fl)) in insts.iter().zip(&fields).enumerate() {
        if skip.contains(&k) {
            continue;
        }
        let (reads, writes) = scalar_access(i, fl);
        for c in reads {
            if !seen[c] {
                live_in[c] = true;
                seen[c] = true;
            }
        }
        for c in writes {
            seen[c] = true;
        }
    }
    // Console user SGPRs.
    let user_count = match &p.io {
        StageIo::Cs(io) => io.user_sgprs(),
        _ => {
            let from_layout = p.layout.iter().map(|r| r.user_data + r.sgprs as u8).max().unwrap_or(0);
            // Pixel: the primitive mask arrives right after the user SGPRs, and the program moves it into M0, often
            // through other SGPRs (`s_mov_b32 s2, s9; s_mov_b32 s9, 0; s_mov_b32 m0, s2`): the move chain is followed
            // back to the SGPR read before written, which is where user SGPRs end.
            let mov = |k: usize| match (insts[k].name(), &fields[k]) {
                (Some("s_mov_b32"), Fields::Sop { dst: Some(Operand::Scalar { code: d, .. }), src, .. }) => match src.first() {
                    Some(Operand::Scalar { code, .. }) if *code < 106 || *code == 124 => Some((*d, *code)),
                    _ => Some((*d, 0xFF)),
                },
                _ => None,
            };
            let m0_at = (0..insts.len()).find(|&k| mov(k).is_some_and(|(d, _)| d == 124));
            let mask = m0_at.and_then(|k| {
                let (_, mut c) = mov(k)?;
                let mut at = k;
                loop {
                    if c >= 106 {
                        return None;
                    }
                    if live_in[usize::from(c)] {
                        // read before written: unless an earlier move wrote it first, it is the program's input
                        let earlier = (0..at).rev().find(|&j| scalar_access(&insts[j], &fields[j]).1.contains(&usize::from(c)));
                        match earlier {
                            None => return Some(c),
                            Some(j) => {
                                let (_, src) = mov(j)?;
                                c = src;
                                at = j;
                            }
                        }
                    } else {
                        let j = (0..at).rev().find(|&j| scalar_access(&insts[j], &fields[j]).1.contains(&usize::from(c)))?;
                        let (_, src) = mov(j)?;
                        c = src;
                        at = j;
                    }
                }
            });
            match (f.stage, mask) {
                (Stage::Pixel, Some(m)) => m.max(from_layout),
                _ => from_layout,
            }
        }
    };
    if let (Stage::Pixel, true) = (f.stage, (user_count as usize) < 106) {
        sused[usize::from(user_count)] = true;
    }
    if let StageIo::Cs(io) = &p.io {
        let (ids, info) = io.system_sgprs();
        for s in ids.into_iter().chain([info]).flatten() {
            if (s as usize) < 106 && sused[usize::from(s)] {
                sused[usize::from(s)] = true;
            }
        }
    }

    // Frame registers: everything the frame reads stays below the body's SGPRs.
    let sys = &f.sys;
    let vbase = frame_regs(f)?;
    let mut sframe: u16 = f.user_sgprs.iter().filter(|&&c| c != 0xFF).map(|&c| u16::from(c) + 1).max().unwrap_or(0);
    for r in [sys.global_table, sys.base_vertex, sys.base_instance, sys.draw_index, sys.ngg_counts, sys.ngg_wave_info, sys.attr_ring_offset, sys.prim_mask]
        .into_iter()
        .chain(sys.workgroup_id)
        .flatten()
        .filter(|&r| r < 106)
    {
        sframe = sframe.max(u16::from(r) + 1);
    }
    // The vertex epilogue still needs its frame SGPRs (s0-s7, s[6:7] the vertex exec mask, s8/s9 the global table
    // pair); compute and pixel frames are dead after the prologue's parallel move, so the body may overlap them.
    // A mesh frame keeps s0-s7 throughout; its user dwords are dead after the prologue's move.
    let sbase = match f.stage {
        Stage::Vertex => sframe.max(16).next_multiple_of(4),
        Stage::Mesh => 8,
        _ => 0,
    };
    let mut smap = [NONE; 106];
    let mut next = sbase;
    if movrel {
        for c in 0..106u16 {
            smap[usize::from(c)] = c + sbase;
        }
        next = sbase + 106;
    } else {
        for b in 0..27 {
            if (4 * b..(4 * b + 4).min(106)).any(|c| sused[c]) {
                for c in 4 * b..(4 * b + 4).min(106) {
                    smap[c] = next + (c - 4 * b) as u16;
                }
                // The last block (s104/s105) is only two registers.
                next += ((4 * b + 4).min(106) - 4 * b) as u16;
            }
        }
    }
    // The temporaries must not overlap a frame SGPR the prologue still reads. The vertex fetch needs 6 (8 reserved).
    // The null guard (7) and the long-branch fallback pair (ts+6..7) use the 8 where they fit below s106; where they
    // do not, title loads stay unguarded.
    let ts = next.max(sframe.next_multiple_of(4));
    // Rectangle form: one more, the loop counter (ts+8).
    let tneed = if f.stage == Stage::Vertex { 8 + u16::from(rect) } else { 0 };
    let guard = ts + 8 <= 106;
    if ts + tneed > 106 {
        return Err(XlateError::Registers(format!("SGPRs: body ends at s{next}, the card has 106")));
    }
    let tv = vbase + vmax;
    let vnext = tv + POOL;

    let mut labels = HashMap::new();
    let mut targets = HashSet::new();
    let mut a = Asm::new();
    for (k, i) in insts.iter().enumerate() {
        let n = i.name().unwrap_or("");
        if is_branch(n) && i.encoding == Encoding::Sopp {
            targets.insert(target(i));
        }
        if let Some(&t) = far.get(&k) {
            targets.insert(t);
        }
    }
    for &t in &targets {
        labels.insert(t, a.label());
    }
    let body_end = a.label();
    let (lit_override, _loaded) = rsrc_origins(&insts, &targets, wave64);

    // Successors for the wait plan.
    let at: HashMap<usize, usize> = insts.iter().enumerate().map(|(k, i)| (i.offset, k)).collect();
    let succ: Vec<Vec<usize>> = insts
        .iter()
        .enumerate()
        .map(|(k, i)| {
            let n = i.name().unwrap_or("");
            let next = k + 1;
            let t = |o: usize| at.get(&o).copied().unwrap_or(usize::MAX);
            if let Some(&o) = far.get(&k) {
                return vec![t(o)];
            }
            match n {
                "s_branch" => vec![t(target(i))],
                n if n.starts_with("s_cbranch_") => vec![next, t(target(i))],
                "s_endpgm" | "s_setpc_b64" | "s_code_end" | "s_endpgm_saved" => vec![],
                _ => vec![next],
            }
        })
        .collect();
    let waits = crate::wait::plan(&insts, &succ);
    let mip_reads = crate::tsharp::plan(&insts, &fields, &succ, |k| scalar_access(&insts[k], &fields[k]).1)?;
    let mip_reads: HashMap<usize, (u8, u32)> = mip_reads.into_iter().map(|(k, code, field)| (k, (code, field))).collect();
    // `s_movrel*` reads or writes SGPRs no operand names (`v_movrel*` only VGPRs).
    let sgpr_indexed = insts.iter().any(|i| i.name().is_some_and(|n| n.starts_with("s_movrel")));
    let (borrowed, far_pair) = if guard || sgpr_indexed { (HashMap::new(), None) } else { borrow(&insts, &as_read(&fields, &mip_reads), &succ, &smap, sbase) };

    let mut cx = Cx {
        a,
        f,
        p,
        lanes: if wave64 { 2 } else { 1 },
        smap,
        vbase,
        ts,
        guard,
        borrowed,
        tv,
        vnext,
        interp: HashMap::new(),
        out_v: 0,
        out_pos: 0,
        out_params: 0,
        labels,
        body_end,
        uses: Uses { user_dwords: user_count, ..Uses::default() },
        lit_override,
        mip_reads,
        blob: false,
        live_in,
        uses_scratch: insts.iter().any(|i| i.name().is_some_and(|n| n.starts_with("flat_") || n.starts_with("scratch_"))),
        params: fields.iter().filter_map(|fl| if let Fields::Exp { target: t @ 32..=63, .. } = fl { Some(u16::from(*t) - 31) } else { None }).max().unwrap_or(0),
        rect: None,
    };
    // VS outputs (pos 0-3, then params) after the pool.
    if f.stage == Stage::Vertex {
        let params = fields
            .iter()
            .filter_map(|fl| match fl {
                Fields::Exp { target: t @ 32..=63, .. } => Some(u16::from(*t) - 31),
                _ => None,
            })
            .max()
            .unwrap_or(0);
        cx.out_v = cx.vnext;
        cx.vnext += 16 + 4 * params;
        if rect {
            // The pick's 10 lane masks go in the body's SGPRs, dead by then.
            if sbase + 20 > 106 {
                return Err(XlateError::Registers(format!("SGPRs: the rectangle pick needs s{sbase}-s{}", sbase + 19)));
            }
            let block = 16 + 4 * params;
            let o = [cx.vnext, cx.vnext + block];
            cx.vnext += 2 * block;
            let (top, tail) = (cx.a.label(), cx.a.label());
            cx.rect = Some(Rect { iter: ts + 8, top, tail, o, sfree: sbase });
        }
    }
    // Pixel attributes: every (attribute, channel) the program interpolates gets one parameter VGPR, loaded once in
    // the prologue under whole-quad mode (v_interp_p10/p2 read the quad's other lanes of it).
    if f.stage == Stage::Pixel {
        let mut whole = 0u32;
        for fl in &fields {
            let attr = match fl {
                Fields::Vintrp { attr, src, .. } => {
                    // (`v_interp_mov_f32` moves the whole dword, halves or not)
                    if let (Operand::Attr { index, .. }, Operand::Vector { .. }) = (attr, src) {
                        whole |= 1 << (index & 31);
                    }
                    Some(attr)
                }
                Fields::Valu(v) => {
                    if let Some(Operand::Attr { index, .. }) = v.src.first() {
                        cx.uses.half_attrs |= 1 << (index & 31);
                    }
                    v.src.first()
                }
                _ => None,
            };
            if let Some(Operand::Attr { index, chan, .. }) = attr {
                if !cx.interp.contains_key(&(*index, *chan)) {
                    cx.interp.insert((*index, *chan), cx.vnext);
                    cx.vnext += 1;
                }
            }
        }
        if cx.uses.half_attrs & whole != 0 {
            return Err(XlateError::Feature("an attribute interpolated both whole and as halves".into()));
        }
    }
    cx.prologue(user_count)?;
    let lastk = insts.len().saturating_sub(1);
    for (k, i) in insts.iter().enumerate() {
        if let Some(&l) = cx.labels.get(&i.offset) {
            cx.a.bind(l);
        }
        if skip.contains(&k) {
            continue;
        }
        cx.inst(k, i, &waits[k], far.get(&k).copied(), k == lastk)?;
    }
    cx.epilogue()?;

    if cx.vnext > 256 {
        return Err(XlateError::Registers(format!("VGPRs: {} needed", cx.vnext)));
    }

    crate::hazard::fix(&mut cx.a);
    let blob_len = if cx.blob { code.len() } else { 0 };
    // A free even SGPR pair for long branches (programs over 128 KiB).
    let touched = cx.a.items.iter().fold(0u128, |m, it| match it {
        enc::Item::I(x) => m | x.fx.sr | x.fx.sw,
        _ => m,
    });
    // Else a temporary pair: temporaries live only inside one instruction's expansion, never across a branch.
    let scratch = (0..53u16).map(|k| 2 * k).find(|&r| touched >> r & 3 == 0 && !cx.smap.contains(&r) && !cx.smap.contains(&(r + 1))).or(cx.guard.then_some(cx.ts + 6)).or(far_pair);
    let (mut words, far_used) = enc::layout_far(&cx.a.items, blob_len, scratch)?;
    // Register counts from what the code touches.
    let (mut smax, mut vmaxc) = (0u16, 0u16);
    for it in &cx.a.items {
        if let enc::Item::I(x) = it {
            let s = (x.fx.sr | x.fx.sw) & ((1u128 << 106) - 1);
            if s != 0 {
                smax = smax.max(128 - s.leading_zeros() as u16);
            }
            for q in (0..4).rev() {
                let v = x.fx.vr[q] | x.fx.vw[q];
                if v != 0 {
                    vmaxc = vmaxc.max(64 * q as u16 + 64 - v.leading_zeros() as u16);
                    break;
                }
            }
        }
    }
    if cx.blob {
        let start = enc::blob_start(words.len()) / 4;
        words.resize(start, 0xBF9F_0000);
        words.extend(code.chunks(4).map(|c| u32::from_le_bytes(c.try_into().expect("4 bytes"))));
    }
    let lds_bytes = match &p.io {
        StageIo::Cs(io) => io.lds_bytes(),
        StageIo::Ms(m) => m.lds_bytes,
        _ => 0,
    };
    Ok(Translated {
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        sgprs: if movrel { 106 } else { smax.max(sframe).max(u16::from(f.sgprs)).max(if far_used { scratch.unwrap_or(0) + 2 } else { 0 }) as u8 },
        vgprs: vmaxc.max(f.vgprs).max(1),
        lds_bytes: lds_bytes.max(f.lds_bytes),
        scratch_bytes: 0,
        uses: cx.uses,
    })
}

/// `fields` with the mip reads as they are made: from the register the card has the field in, which the title may be
/// done with by then and [`borrow`] must leave alone.
fn as_read(fields: &[Fields], mip_reads: &HashMap<usize, (u8, u32)>) -> Vec<Fields> {
    let mut out = fields.to_vec();
    for (&k, &(code, field)) in mip_reads {
        if let Fields::Sop { src, .. } = &mut out[k] {
            *src = vec![Operand::Scalar { code, dwords: 1 }, Operand::Literal(field)];
        }
    }
    out
}

/// For each typed buffer access of a program that leaves no SGPRs free throughout: card SGPRs that hold nothing there;
/// and an even pair that holds nothing at any branch, for the long ones.
/// A console register is in use where a later instruction may read what it holds, where the access itself reads it,
/// and from a scalar load into it until the wait for that load (the card may still write it).
fn borrow(insts: &[Instruction], fields: &[Fields], succ: &[Vec<usize>], smap: &[u16; 106], sbase: u16) -> (HashMap<usize, Temps>, Option<u16>) {
    let mask = |v: &[usize]| v.iter().fold(0u128, |m, &c| m | 1 << c);
    let n = insts.len();
    let (mut reads, mut writes) = (vec![0u128; n], vec![0u128; n]);
    for k in 0..n {
        let (r, w) = scalar_access(&insts[k], &fields[k]);
        (reads[k], writes[k]) = (mask(&r), mask(&w));
        if let Fields::Smem { base, soffset, .. } = &fields[k] {
            // An address the load overwrites is still read.
            for o in [base, soffset] {
                if let Operand::Scalar { code, dwords } = *o {
                    reads[k] |= mask(&(code..code + dwords).filter(|&c| c < 106).map(usize::from).collect::<Vec<_>>());
                }
            }
        }
        // Writes of some bits, or under a condition, keep the old value in use.
        if insts[k].name().is_some_and(|n| n.contains("bitset") || n.contains("cmov")) {
            reads[k] |= writes[k];
        }
    }
    let mut live_out = vec![0u128; n];
    let mut loading = vec![0u128; n];
    let mut changed = true;
    while changed {
        changed = false;
        for k in (0..n).rev() {
            let out = succ[k].iter().filter(|&&s| s < n).fold(0, |m, &s| m | reads[s] | live_out[s] & !writes[s]);
            changed |= out != live_out[k];
            live_out[k] = out;
        }
        for k in 0..n {
            let mut after = loading[k];
            match insts[k].name() {
                _ if insts[k].encoding == Encoding::Smem => after |= writes[k],
                Some("s_waitcnt") if insts[k].words[0] >> 8 & 0x3F == 0 => after = 0,
                Some("s_waitcnt_lgkmcnt") if insts[k].words[0] & 0x7F_FFFF == 125 << 16 => after = 0,
                _ => {}
            }
            for &s in succ[k].iter().filter(|&&s| s < n) {
                changed |= after & !loading[s] != 0;
                loading[s] |= after;
            }
        }
    }
    let free = |used: u128| {
        let mut free = [true; 106];
        // The frame's own.
        free[..usize::from(sbase)].fill(false);
        for (c, &r) in smap.iter().enumerate() {
            if r < 106 && used >> c & 1 != 0 {
                free[usize::from(r)] = false;
            }
        }
        free
    };
    let at_branches = (0..n)
        .filter(|&k| insts[k].encoding == Encoding::Sopp && insts[k].name().is_some_and(is_branch) || insts[k].name() == Some("s_setpc_b64"))
        .fold(0, |m, k| m | live_out[k] | loading[k]);
    let at_branches = free(at_branches);
    let pair = (0..53u16).rev().map(|k| 2 * k).find(|&r| at_branches[usize::from(r)] && at_branches[usize::from(r) + 1]);
    let temps = (0..n)
        .filter(|&k| matches!(insts[k].encoding, Encoding::Mubuf | Encoding::Mtbuf) && insts[k].name().is_some_and(|n| n.contains("_format")))
        .filter_map(|k| {
            let own = match &fields[k] {
                Fields::Buffer { rsrc: Operand::Scalar { code, .. }, soffset, .. } if *code <= 100 && (live_out[k] | loading[k]) >> code & 0xF == 0 => {
                    let offset_inside = matches!(soffset, Operand::Scalar { code: s, .. } if (*code..*code + 4).contains(s));
                    (!offset_inside).then_some(smap[usize::from(*code)])
                }
                _ => None,
            };
            Some((k, Temps::among(&free(live_out[k] | reads[k] | loading[k]), own)?))
        })
        .collect();
    (temps, pair)
}

/// Offset of the attribute-ring V# in the driver's global table (V for the UI carrier).
const ATTR_RING_DESC: i32 = 0xB0;

fn need(r: Option<u8>, what: &str) -> R<u8> {
    r.ok_or_else(|| XlateError::Feature(format!("frame has no {what}")))
}

/// The first VGPR of the console's registers: past the frame's input VGPRs.
fn frame_regs(f: &Frame) -> R<u16> {
    let sys: &SystemRegs = &f.sys;
    Ok(match f.stage {
        Stage::Compute => u16::from(sys.thread_id.unwrap_or(0)) + 1,
        Stage::Pixel => {
            let regs = [sys.persp_center.map(|r| r + 1), sys.linear_center.map(|r| r + 1)]
                .into_iter()
                .chain(sys.pos_xyzw)
                .chain([sys.front_face])
                .flatten()
                .max()
                .map_or(0, |r| r + 1);
            u16::from(regs)
        }
        // v0-v4 are the frame's (primitive data, vertex index, thread id in the subgroup).
        Stage::Vertex => 8,
        // v0, the lane's index in the group.
        Stage::Mesh => 1,
        s => return Err(XlateError::Feature(format!("{s:?} frame"))),
    })
}

/// Console SGPRs (0-105) an instruction reads and writes.
fn scalar_access(i: &Instruction, f: &Fields) -> (Vec<usize>, Vec<usize>) {
    let regs = |o: &Option<Operand>| -> Vec<usize> {
        match o {
            Some(Operand::Scalar { code, dwords }) if *code < 106 => (*code..(*code + *dwords).min(106)).map(usize::from).collect(),
            _ => Vec::new(),
        }
    };
    let name = i.name().unwrap_or("");
    let mut w = Vec::new();
    let mut r = Vec::new();
    match f {
        Fields::Sop { dst, src, .. } => {
            w = regs(dst);
            for s in src {
                r.extend(regs(&Some(*s)));
            }
            if name.starts_with("s_cmpk") || name.starts_with("s_addk") || name.starts_with("s_mulk") || name.starts_with("s_cmovk") {
                r.extend(regs(dst));
            }
        }
        Fields::Smem { data, .. } => {
            w = regs(data);
            r = operands(f).iter().filter(|o| Some(**o) != *data).flat_map(|o| regs(&Some(*o))).collect();
        }
        Fields::Valu(v) => {
            w.extend(regs(&v.dst));
            w.extend(regs(&v.carry));
            for s in &v.src {
                r.extend(regs(&Some(*s)));
            }
        }
        _ => {
            for o in operands(f) {
                r.extend(regs(&Some(o)));
            }
        }
    }
    (r, w)
}

/// One prologue move into a console SGPR: a copy, or the low / high half of a packed card SGPR.
#[derive(Clone, Copy)]
enum Mv {
    Mov(u16),
    Lo16(u16),
    Hi16(u16),
}

impl Mv {
    fn src(self) -> u16 {
        match self {
            Mv::Mov(s) | Mv::Lo16(s) | Mv::Hi16(s) => s,
        }
    }

    fn retarget(&mut self, from: u16, to: u16) {
        let (Mv::Mov(s) | Mv::Lo16(s) | Mv::Hi16(s)) = self;
        if *s == from {
            *s = to;
        }
    }
}

#[cfg(test)]
mod ssharp {
    /// default_ps_tex's literal sampler (GFX10 words 1-3 0x00C00000, 0x18F00000, 0) against the driver's gfx1201
    /// words for linear filtering, linear mips, max LOD 12 (01800000 08500000 0):
    /// the LOD word equal, the mip-linear bit set, bit 28 clear.
    #[test]
    fn ui_sampler_words() {
        let w = super::ssharp_gfx10_to_gfx12([0x400, 0x00C0_0000, 0x18F0_0000, 0]);
        assert_eq!(w, [0x400, 0x0180_0000, 0x08F0_0000, 0]);
        assert_eq!(w[2] & 0x0C00_0000, 0x0800_0000);
        let b = super::ssharp_gfx10_to_gfx12([0, 0x0C00_0000, 0, 0xC000_0ABC]);
        assert_eq!(b[3], 0x3 | 0xABC << 18 | 0xC000_0000, "mip bits and the border pointer and type move to word 3");
    }
}

#[cfg(test)]
mod borrowing {
    use super::*;

    /// The registers a typed load may take: not those a later instruction reads, not its own, and not the target of a
    /// load still on its way, even one nothing reads.
    #[test]
    fn only_registers_that_hold_nothing() {
        let words: [u32; 10] = [
            0xF408_0100, 0xFA00_0000, // s_load_dwordx4 s[4:7], s[0:1], 0
            0xBF8C_C07F, // s_waitcnt lgkmcnt(0)
            0xF408_1900, 0xFA00_0000, // s_load_dwordx4 s[100:103], s[0:1], 0
            0xE9C3_1000, 0x8001_3B05, // tbuffer_load_format_xyzw v[59:62], v5, s[4:7], 0 offen
            0xBF8C_C07F,
            0xBE80_0360, // s_mov_b32 s0, s96
            0xBF81_0000, // s_endpgm
        ];
        let code: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let insts = gfx10::decode(&code).unwrap();
        assert_eq!(insts[3].name(), Some("tbuffer_load_format_xyzw"));
        let fields: Vec<Fields> = insts.iter().map(|i| i.fields(true)).collect();
        let succ: Vec<Vec<usize>> = (0..insts.len()).map(|k| if k + 1 < insts.len() { vec![k + 1] } else { vec![] }).collect();
        let smap: [u16; 106] = std::array::from_fn(|c| c as u16);
        let (got, pair) = borrow(&insts, &fields, &succ, &smap, 0);
        assert_eq!(pair, Some(104), "no branch: any pair");
        assert_eq!(got.len(), 1);
        assert_eq!(got[&3], Temps { rsrc: 92, work: [105, 104, 99, 98] });
    }

    /// A descriptor's word 1 that only a mip read after the access still needs: the title reads word 3 there.
    #[test]
    fn not_the_word_a_mip_read_needs() {
        let mut words = vec![
            0xF408_0100, 0xFA00_0000, // s_load_dwordx4 s[4:7], s[0:1], 0
            0xF40C_1600, 0xFA00_0000, // s_load_dwordx8 s[88:95], s[0:1], 0
            0xBF8C_C07F, // s_waitcnt lgkmcnt(0)
        ];
        // Loads on their way into nearly all the rest: s[8:87] and s[96:103].
        for s in [8u32, 24, 40, 56, 72] {
            words.extend([0xF410_0000 | s << 6, 0xFA00_0000]); // s_load_dwordx16
        }
        words.extend([
            0xF40C_1800, 0xFA00_0000, // s_load_dwordx8 s[96:103], s[0:1], 0
            0xE9C3_1000, 0x8001_3B05, // tbuffer_load_format_xyzw v[59:62], v5, s[4:7], 0 offen
            0x9380_FF5B, 0x0004_000C, // s_bfe_u32 s0, s91, 0x4000c
            0xBF81_0000, // s_endpgm
        ]);
        let code: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let insts = gfx10::decode(&code).unwrap();
        let fields: Vec<Fields> = insts.iter().map(|i| i.fields(true)).collect();
        let succ: Vec<Vec<usize>> = (0..insts.len()).map(|k| if k + 1 < insts.len() { vec![k + 1] } else { vec![] }).collect();
        let reads = crate::tsharp::plan(&insts, &fields, &succ, |k| scalar_access(&insts[k], &fields[k]).1).unwrap();
        assert_eq!(reads.iter().map(|r| (r.0, r.1)).collect::<Vec<_>>(), [(10, 89)]);
        let reads: HashMap<usize, (u8, u32)> = reads.into_iter().map(|(k, code, field)| (k, (code, field))).collect();
        let smap: [u16; 106] = std::array::from_fn(|c| c as u16);
        let taken = |f: &[Fields]| {
            let t = borrow(&insts, f, &succ, &smap, 0).0[&9];
            (t.rsrc..t.rsrc + 4).chain(t.work).collect::<Vec<_>>()
        };
        assert!(taken(&fields).contains(&89), "by the title's own reads it is free");
        assert!(!taken(&as_read(&fields, &reads)).contains(&89));
    }
}
