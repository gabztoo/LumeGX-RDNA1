//! The console's own code on an RX 5700 XT (gfx1010): the same encodings, so a program runs as it is but for what this card
//! lacks or gets wrong. No translation, no compiler.
//!
//! - **Known faults of the card** ([`hazards`]; Mesa's `README-ISA.md`, "RDNA / GFX10 hazards", and LLVM's
//!   `GCNHazardRecognizer`): an instruction is put in where one of them could show. The console's compiler knows nothing of
//!   them. Found by the state before each instruction, over every branch, to a fixed point.
//! - **The dot product of bytes** (`v_dot4_i32_i8`), which this card does not have: four products, each added to the sum before.
//! - **More than five loose address registers** of an image instruction: gathered in registers of our own first.
//! - **The ray node test** (`image_bvh_intersect_ray`), the one instruction the card does not have: `node.s`, put in at each
//!   place with the program's own registers as its inputs. It reads and writes nothing else of the program's.
//! - With `LGX_NODE_JOINED=1`, in the walks named in `navi10/walks.rs`: `node_joined.s` in its place, which reads all of a node at
//!   once. The title's own reads of the same node behind the test, and of the instance the ray is in, are copies of registers then.
//! - Branches, and tables among or behind the code, are set again. Far jumps become branches where one reaches.
//!
//! Left out (an error): what jumps or indexes scalar registers by numbers of its own, scratch memory, the global data share.

use std::collections::{HashMap, HashSet};

use larp_shader::gfx10::{self, Encoding, Fields, Instruction, Operand};

use crate::{XlateError, low};

mod walks;

type R<T> = Result<T, XlateError>;

/// The node test, assembled from `node.s` (llvm-mc, gfx1010, 32 lanes). Its registers are places: see [`Places`].
const NODE: &[u8] = include_bytes!("node.bin");
/// The one that reads a node once, from `node_joined.s`: what stands behind its first `s_branch` is seldom run and goes behind
/// the program.
const NODE_JOINED: &[u8] = include_bytes!("node_joined.bin");
/// v0-v11 of the node test are its inputs, v12-v15 its answer, from here on its own.
const NODE_OWN: u16 = 16;
const NODE_VGPRS: u16 = 42;
/// The first number in [`Place::Node`] of a branch's step on a way too far for one.
const STEP: u32 = u32::MAX - 1;
/// And of what stands around a scalar load ([`crate::low`]).
const AROUND: u32 = u32::MAX - 2;

/// And of copies that stand for a read of the title's.
const COPIES: u32 = u32::MAX - 3;

/// And of what stands for a dot product.
const DOT: u32 = u32::MAX - 4;
const DOT_VGPRS: u16 = 3;

/// A loop of the title's over a tree's nodes, known by its bytes from `back` before its node test to `on` from its start.
struct Walk {
    back: usize,
    on: usize,
    key: u64,
    shape: usize,
}

/// What [`NODE_JOINED`] makes needless in a walk, by offsets from the node test.
struct Shape {
    /// Reads of what it has read, and what: below 28 the node's words from there on; from 32 a word of the last instance;
    /// [`BY_KIND`], [`TWO`], [`SECOND`].
    reads: &'static [(usize, u8)],
    /// Instructions that made addresses for them.
    gone: &'static [usize],
}

/// A triangle's own number: the node's word 13, or 14 for the second triangle.
const BY_KIND: u8 = 64;
/// The first word of a material, with its second behind it, which is read later: both at once.
const TWO: u8 = 65;
const SECOND: u8 = 66;

/// Where [`NODE_JOINED`] keeps word `k` of a node (12 and up), or of the last instance (from 32).
fn kept(k: u8) -> u16 {
    match k {
        12..16 => 48 + u16::from(k) - 12,
        16..28 => 28 + u16::from(k) - 16,
        44 => 52,
        45 => 53,
        _ => 54,
    }
}
/// And the node's kind, times 8; and two of its own that nothing needs behind it.
const KIND: u16 = 57;
const SPARE: u16 = 30;
/// Images may gather this many addresses in the first registers of our own without touching what is kept.
const GATHERED: usize = 14;

const VCC: u128 = 3 << 106;
const M0: u128 = 1 << 124;
const EXEC: u128 = 3 << 126;
const SGPRS: u128 = (1 << 106) - 1;

/// `s_waitcnt_depctr` for the scalar registers vector memory instructions read, and for EXEC.
const WAIT_READ: u32 = 0xBFA3_FFE3;
const WAIT_EXEC: u32 = 0xBFA3_FFFE;
/// `s_mov_b32 null, 0`.
const SCALAR: u32 = 0xBEFD_0380;
/// `s_waitcnt_vscnt null, 0`.
const WAIT_STORES: u32 = 0xBBFD_0000;
/// `v_mov_b32 v0, v0`.
const VECTOR: u32 = 0x7E00_0300;
const NOP: u32 = 0xBF80_0000;
pub const CODE_END: u32 = 0xBF9F_0000;

/// A program for this card.
#[derive(Clone, Debug)]
pub struct Code {
    pub words: Vec<u32>,
    pub vgprs: u16,
    /// Scalar registers read before they are written on some way (bit n: sn).
    pub live: u128,
    /// Node tests put in.
    pub nodes: u32,
    /// Those of them that read a node once (`LGX_NODE_JOINED`).
    pub joins: u32,
    /// Instructions put in for the card's faults.
    pub waits: u32,
}

/// What an instruction is to the rules below.
#[derive(Clone, Default, Debug)]
pub(crate) struct Fx {
    valu: bool,
    salu: bool,
    smem: bool,
    vmem: bool,
    lds: bool,
    sopp: bool,
    permlane: bool,
    cmpx: bool,
    nop: bool,
    writelane: bool,
    /// An image with loose address registers.
    loose: bool,
    /// `s_waitcnt_vscnt null, 0`.
    stores_waited: bool,
    depctr: Option<u16>,
    pub(crate) read: u128,
    pub(crate) write: u128,
}

/// Where a branch goes: an instruction of the program by its offset, or one of the node test at the `n`th place.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Place {
    Title(usize),
    Node(u32, usize),
}

struct Item {
    at: Place,
    words: Vec<u32>,
    fx: Fx,
    to: Option<Place>,
    ends: bool,
}

pub(crate) fn bits(o: &Operand) -> u128 {
    match *o {
        Operand::Scalar { code, dwords } => (0..dwords).map(|k| code + k).filter(|&c| c < 128 && c != 125).fold(0, |m, c| m | 1 << c),
        _ => 0,
    }
}

fn unsupported(i: &Instruction) -> XlateError {
    XlateError::Unsupported { name: i.name().unwrap_or("?").to_string(), offset: i.offset }
}

pub(crate) fn effects(i: &Instruction, wave64: bool) -> R<Fx> {
    let name = i.name().ok_or_else(|| unsupported(i))?;
    let mut x = Fx::default();
    let all = |v: &[Operand]| v.iter().map(bits).fold(0, |a, b| a | b);
    let one = |o: &Option<Operand>| o.as_ref().map_or(0, bits);
    let f = i.fields(wave64);
    match (i.encoding, &f) {
        (Encoding::Sopp, Fields::Sopp { imm }) => {
            x.sopp = true;
            if name.starts_with("s_cbranch_exec") {
                x.read = EXEC;
            } else if name.starts_with("s_cbranch_vcc") {
                x.read = VCC;
            } else if name == "s_waitcnt_depctr" {
                x.depctr = Some(*imm);
            }
            if ["s_cbranch_i", "s_cbranch_g", "s_cbranch_cd", "s_sendmsg", "s_trap", "s_rfe", "s_endpgm_"].iter().any(|n| name.starts_with(n)) {
                return Err(unsupported(i));
            }
        }
        (_, Fields::Sop { dst, src, imm }) => {
            if ["s_movrel", "s_swappc", "s_call", "s_rfe", "s_subvector", "s_cbranch", "s_setvskip", "s_getreg"].iter().any(|n| name.starts_with(n)) {
                return Err(unsupported(i));
            }
            x.salu = !(name.starts_with("s_waitcnt") || name == "s_version");
            (x.read, x.write) = (all(src), one(dst));
            if ["s_cmov", "s_addk", "s_mulk", "s_bitset"].iter().any(|n| name.starts_with(n)) {
                x.read |= x.write;
            }
            if name.contains("saveexec") || name.contains("wrexec") {
                x.read |= EXEC;
                x.write |= EXEC;
            }
            if name.starts_with("s_cbranch_vcc") {
                x.read |= VCC;
            }
            x.stores_waited = name == "s_waitcnt_vscnt" && *imm == Some(0) && i.words[0] >> 16 & 0x7F == 125;
        }
        (_, Fields::Smem { data, base, soffset, .. }) => {
            x.smem = true;
            x.read = bits(base) | bits(soffset);
            if name.contains("store") || name.contains("atomic") {
                x.read |= one(data);
            } else {
                x.write = one(data);
            }
        }
        (_, Fields::Valu(v)) => {
            x.valu = true;
            x.cmpx = name.starts_with("v_cmpx");
            x.permlane = name.contains("permlane");
            x.nop = name == "v_nop";
            x.writelane = name == "v_writelane_b32";
            // (The one form the title uses is replaced, `dot`.)
            if name.starts_with("v_dot") && dot(i, 0).is_none() {
                return Err(unsupported(i));
            }
            x.read = all(&v.src);
            x.write = one(&v.dst) | one(&v.carry);
            if name.starts_with("v_div_fmas") {
                x.read |= VCC;
            }
            if name.starts_with("v_movrel") {
                x.read |= M0;
            }
            if x.cmpx {
                x.write = EXEC;
            }
        }
        (_, Fields::Vintrp { .. }) => {
            x.valu = true;
            x.read = M0;
        }
        (_, Fields::Ds { gds, .. }) => {
            if *gds {
                return Err(unsupported(i));
            }
            x.lds = true;
            x.read = EXEC;
        }
        (_, Fields::Buffer { rsrc, soffset, .. }) => {
            x.vmem = true;
            x.read = bits(rsrc) | bits(soffset) | EXEC;
        }
        (_, Fields::Image { rsrc, sampler, .. }) => {
            x.vmem = true;
            x.loose = i.words[0] >> 1 & 3 != 0;
            x.read = bits(rsrc) | one(sampler) | EXEC;
        }
        (Encoding::Global, Fields::Flat { saddr, .. }) => {
            x.vmem = true;
            x.read = one(saddr) | EXEC;
        }
        (_, Fields::Exp { .. }) => x.read = EXEC,
        _ => return Err(unsupported(i)),
    }
    Ok(x)
}

/// What went before an instruction, on any way to it.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
struct St {
    /// Scalar registers vector memory instructions read, with no vector instruction since.
    vector_read: u128,
    /// Scalar registers scalar loads read, with no scalar instruction since.
    scalar_read: u128,
    exec_read: bool,
    /// Bit 0 group memory, 1 other memory used; bits 2 and 3 the same, with a branch since.
    memory: u8,
    cmpx: bool,
    /// The instruction right before is a `v_writelane_b32`.
    writelane: bool,
}

impl St {
    fn join(self, o: St) -> St {
        St {
            vector_read: self.vector_read | o.vector_read,
            scalar_read: self.scalar_read | o.scalar_read,
            exec_read: self.exec_read | o.exec_read,
            memory: self.memory | o.memory,
            cmpx: self.cmpx | o.cmpx,
            writelane: self.writelane | o.writelane,
        }
    }
}

/// What has to go before an instruction, and the state after it.
fn hazards(mut s: St, x: &Fx, branch: bool, put: &mut Vec<u32>) -> St {
    if (x.salu || x.smem) && x.write & s.vector_read != 0 {
        put.push(WAIT_READ);
        s.vector_read = 0;
    }
    if x.valu && x.write & s.scalar_read != 0 {
        put.push(SCALAR);
        s.scalar_read = 0;
    }
    if x.valu && x.write & EXEC != 0 && s.exec_read {
        put.push(WAIT_EXEC);
        s.exec_read = false;
    }
    let kind = u8::from(x.lds) | u8::from(x.vmem) << 1;
    if kind != 0 {
        if s.memory >> 2 & !kind & 3 != 0 {
            put.push(WAIT_STORES);
            s.memory = 0;
        }
        s.memory |= kind;
    }
    if x.permlane && s.cmpx {
        put.push(VECTOR);
    }
    if x.loose && s.writelane && put.is_empty() {
        put.push(NOP);
    }
    // (What is none of these may be no instruction at all: it counts as nothing between.)
    if x.valu || x.salu || x.smem || x.vmem || x.lds || x.sopp {
        s.writelane = x.writelane;
    }
    if branch {
        s.memory |= (s.memory & 3) << 2;
    }
    if x.stores_waited {
        s.memory = 0;
    }
    if x.valu {
        s.vector_read = 0;
        s.cmpx = x.cmpx || s.cmpx && x.nop;
        if x.write & !EXEC != 0 {
            s.exec_read = false;
        }
    }
    if let Some(imm) = x.depctr {
        if imm & 0x1C == 0 {
            s.vector_read = 0;
        }
        s.exec_read &= imm & 1 != 0;
    }
    if x.salu {
        s.scalar_read = 0;
    }
    if x.vmem || x.lds {
        s.vector_read |= x.read;
    }
    if x.smem {
        s.scalar_read |= x.read;
    }
    if !x.valu && x.read & EXEC != 0 {
        s.exec_read = true;
    }
    s
}

/// Where the node test's registers lie at one place.
#[derive(Clone)]
struct Places {
    /// Operand codes of v0-v11: 256 and up vector registers, below constants.
    inputs: [u16; 12],
    /// The first of the four registers of the answer.
    answer: u16,
    /// The first of its own.
    own: u16,
    /// Codes of s0-s15 (s7: none free, 0).
    scalar: [u8; 16],
}

impl Places {
    fn v(&self, r: u16) -> u16 {
        match r {
            0..12 => self.inputs[usize::from(r)],
            12..16 => 256 + self.answer + r - 12,
            _ => 256 + self.own + r - NODE_OWN,
        }
    }

    /// `i` with its registers moved.
    fn moved(&self, i: &Instruction) -> R<Vec<u32>> {
        let mut w = i.words.clone();
        let field = |w: &mut u32, at: u32, len: u32, to: u32| *w = *w & !(((1 << len) - 1) << at) | to << at;
        let s = |c: u32| if c < 16 { u32::from(self.scalar[c as usize]) } else { c };
        // A source of nine bits; of eight: a scalar one.
        let src = |c: u32| if c >= 256 { u32::from(self.v(c as u16 - 256)) } else { s(c) };
        // A field that takes a vector register only.
        let v = |c: u32| -> R<u32> { u32::from(self.v(c as u16)).checked_sub(256).ok_or_else(|| XlateError::Registers("the node test reads a constant as a register".into())) };
        let get = |w: u32, at: u32, len: u32| w >> at & ((1 << len) - 1);
        match i.encoding {
            Encoding::Sopp => {}
            Encoding::Vop1 if i.name() == Some("v_nop") => {}
            Encoding::Sop1 | Encoding::Sop2 | Encoding::Sopc => {
                let c = get(w[0], 0, 8);
                field(&mut w[0], 0, 8, s(c));
                if i.encoding != Encoding::Sop1 {
                    let c = get(w[0], 8, 8);
                    field(&mut w[0], 8, 8, s(c));
                }
                if i.encoding != Encoding::Sopc {
                    let c = get(w[0], 16, 7);
                    field(&mut w[0], 16, 7, s(c));
                }
            }
            Encoding::Vop1 | Encoding::Vop2 | Encoding::Vopc => {
                let c = get(w[0], 0, 9);
                if c == 0xF9 {
                    let c = get(w[1], 0, 8);
                    field(&mut w[1], 0, 8, v(c)?);
                } else {
                    field(&mut w[0], 0, 9, src(c));
                }
                if i.encoding != Encoding::Vop1 {
                    let c = get(w[0], 9, 8);
                    field(&mut w[0], 9, 8, v(c)?);
                }
                if i.encoding != Encoding::Vopc {
                    let c = get(w[0], 17, 8);
                    field(&mut w[0], 17, 8, v(c)?);
                }
            }
            Encoding::Vop3 | Encoding::Vop3p => {
                let name = i.name().unwrap_or("");
                let c = get(w[0], 0, 8);
                let to = if name.starts_with("v_cmp") { s(c) } else { v(c)? };
                field(&mut w[0], 0, 8, to);
                if name.contains("_co_") {
                    let c = get(w[0], 8, 7);
                    field(&mut w[0], 8, 7, s(c));
                }
                for at in [0, 9, 18] {
                    let c = get(w[1], at, 9);
                    // (Fields an instruction does not use are 0, which reads as s0: they stay.)
                    if at / 9 < sources(name) {
                        field(&mut w[1], at, 9, src(c));
                    }
                }
            }
            Encoding::Global => {
                for at in [0, 24] {
                    let c = get(w[1], at, 8);
                    field(&mut w[1], at, 8, v(c)?);
                }
            }
            _ => return Err(unsupported(i)),
        }
        Ok(w)
    }
}

/// How many sources an instruction of the node test in the long form has.
fn sources(name: &str) -> u32 {
    if name.starts_with("v_cndmask") || name.starts_with("v_add_co_ci") {
        3
    } else if name.starts_with("v_cmp") || name.starts_with("v_add_co") {
        2
    } else {
        3
    }
}

fn node_code(code: &[u8]) -> R<Vec<Instruction>> {
    gfx10::decode(&[code, &0xBF81_0000u32.to_le_bytes()].concat()).map_err(|e| XlateError::Decode(e.to_string())).map(|mut v| {
        v.pop();
        v
    })
}

fn is_node_test(i: &Instruction) -> bool {
    matches!(i.name(), Some("image_bvh_intersect_ray" | "image_bvh64_intersect_ray"))
}

/// The walk around the node test at `at`, if it is one of [`walks`]. No code outside it jumps in but at its start.
fn walk_at(code: &[u8], at: usize) -> Option<&'static Shape> {
    let key = |b: &[u8]| b.iter().fold(0xCBF2_9CE4_8422_2325u64, |h, &x| (h ^ u64::from(x)).wrapping_mul(0x100_0000_01B3));
    walks::WALKS.iter().find(|w| at.checked_sub(w.back).and_then(|from| code.get(from..at + w.on)).is_some_and(|b| key(b) == w.key)).map(|w| &walks::SHAPES[w.shape])
}

/// `LGX_NODE_JOINED=1`.
fn joined() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LGX_NODE_JOINED").is_ok_and(|v| v.trim() == "1"))
}

/// Scalar registers the program never touches, in the places of the node test's s8-s15 (s8 and s9 a pair), and s7 if there is one more.
fn free_scalars(list: &[Instruction], wave64: bool) -> R<[u8; 16]> {
    let mut used = 0u128;
    for i in list {
        if let Fields::Image { rsrc, .. } = i.fields(wave64)
            && is_node_test(i)
        {
            used |= bits(&rsrc);
        } else if i.name() == Some("s_getpc_b64") {
            used |= 3 << (i.words[0] >> 16 & 0x7F);
        } else if i.name() != Some("s_setpc_b64") {
            let x = effects(i, wave64)?;
            used |= x.read | x.write;
        }
    }
    let free = |r: u8| used >> r & 1 == 0;
    let none = || XlateError::Registers("no scalar registers left for the node test".into());
    let pair = (0..106u8).step_by(2).find(|&r| free(r) && free(r + 1)).ok_or_else(none)?;
    let mut rest = (0..106u8).filter(|&r| free(r) && r != pair && r != pair + 1);
    let mut to = [0u8; 16];
    (to[8], to[9]) = (pair, pair + 1);
    for r in &mut to[10..] {
        *r = rest.next().ok_or_else(none)?;
    }
    to[7] = rest.next().unwrap_or(0);
    Ok(to)
}

pub(crate) fn target_of(i: &Instruction) -> usize {
    (i.offset as i64 + 4 + 4 * i64::from(i.words[0] as u16 as i16)) as usize
}

/// The far jump that `s_setpc_b64` at `k` ends: the offset it goes to, and the place of its `s_add_u32` or `s_sub_u32`.
pub(crate) fn far(list: &[Instruction], k: usize) -> Option<(usize, usize)> {
    let n = list[k].words[0] & 0xFF;
    let mut delta: Option<(i64, usize)> = None;
    for j in (k.saturating_sub(4)..k).rev() {
        let w = list[j].words[0];
        match list[j].name()? {
            op @ ("s_add_u32" | "s_sub_u32") if w >> 16 & 0x7F == n && w & 0xFF == n && w >> 8 & 0xFF == 0xFF && delta.is_none() => {
                let d = i64::from(list[j].words[1] as i32);
                delta = Some((if op == "s_add_u32" { d } else { -d }, j));
            }
            "s_getpc_b64" if w >> 16 & 0x7F == n => return delta.and_then(|(d, add)| Some((usize::try_from(list[j].offset as i64 + 4 + d).ok()?, add))),
            _ => {}
        }
    }
    None
}

/// Whether the far jump from `s_getpc_b64` at `list[pc]` to `list[jump]` can stay one with another distance: nothing but
/// the sum lies between, its upper half is as the sign asks, and nothing jumps into it.
fn stays_far(list: &[Instruction], pc: usize, add: usize, jump: usize, targets: &HashSet<usize>) -> bool {
    let n = list[jump].words[0] & 0xFF;
    let (sub, back) = (list[add].name() == Some("s_sub_u32"), list[add].words[1] >> 31 != 0);
    let (op, upper) = match (sub, back) {
        (false, false) => ("s_addc_u32", 0x80),
        (false, true) => ("s_addc_u32", 0xC1),
        (true, false) => ("s_subb_u32", 0x80),
        (true, true) => return false,
    };
    let carry = &list[add + 1];
    (add, jump) == (pc + 1, pc + 3)
        && list[pc..jump].windows(2).chain([&list[jump - 1..=jump]]).all(|w| w[0].offset + 4 * w[0].words.len() == w[1].offset)
        && carry.name() == Some(op)
        && carry.words[0] & 0x7F_FFFF == n + 1 << 16 | upper << 8 | n + 1
        && list[pc + 1..=jump].iter().all(|i| !targets.contains(&i.offset))
}

/// The console program `code` for this card. `vgprs`: what it uses. `high`: its scalar loads from the first 4 GiB go as many
/// times 4 GiB further up (1 to 63), where the layer shows those a second time without holes ([`crate::low`]).
pub fn translate(code: &[u8], wave64: bool, vgprs: u16, high: Option<u8>) -> R<Code> {
    translate_as(code, wave64, vgprs, high, joined())
}

/// As [`translate`]; `joined`: with the node test that reads a node once, where a walk is known. If that cannot be placed, without.
pub fn translate_as(code: &[u8], wave64: bool, vgprs: u16, high: Option<u8>, joined: bool) -> R<Code> {
    match joined.then(|| make(code, wave64, vgprs, high, true)) {
        Some(Ok(c)) => Ok(c),
        _ => make(code, wave64, vgprs, high, false),
    }
}

fn make(code: &[u8], wave64: bool, vgprs: u16, high: Option<u8>, joined: bool) -> R<Code> {
    // (The program's mark, in vector instructions that do nothing.)
    let start = code.chunks_exact(12).take_while(|c| c[2..4] == [0x80, 0xD5]).count() * 12;
    let code = &code[start..];
    let list = gfx10::decode(code).map_err(|e| XlateError::Decode(e.to_string()))?;
    if list.is_empty() {
        return Err(XlateError::Decode("no code".into()));
    }
    let end = |i: &Instruction| i.offset + 4 * i.words.len();
    // Where the first table's part of the program begins: behind the instruction before it. All from there on goes along.
    let mut data = code.len();
    let mut items: Vec<Item> = Vec::with_capacity(list.len() + 16);
    // The place of an `s_add_u32` that makes a table's address, with the offset that `s_getpc_b64` gives, and the table's.
    let mut tables: HashMap<usize, (usize, usize)> = HashMap::new();
    let mut jumps: HashSet<usize> = HashSet::new();
    // By the offset of an `s_setpc_b64`: the offsets of its jump's sum and `s_getpc_b64`, if it can stay a far one.
    let mut fars: HashMap<usize, (usize, usize)> = HashMap::new();
    let mut targets: HashSet<usize> = list.iter().filter(|i| i.encoding == Encoding::Sopp && i.name().is_some_and(|n| n == "s_branch" || n.starts_with("s_cbranch"))).map(target_of).collect();
    for k in 0..list.len() {
        if list[k].name() == Some("s_setpc_b64") {
            targets.insert(far(&list, k).ok_or_else(|| unsupported(&list[k]))?.0);
        }
    }
    for k in 0..list.len() {
        if list[k].name() == Some("s_setpc_b64") {
            let (_, add) = far(&list, k).ok_or_else(|| unsupported(&list[k]))?;
            jumps.insert(add);
            if k >= 3 && stays_far(&list, k - 3, add, k, &targets) {
                fars.insert(list[k].offset, (list[add].offset, list[k - 3].offset));
            }
        }
    }
    let own_scalars = if list.iter().any(is_node_test) { Some(free_scalars(&list, wave64)?) } else { None };
    let low = match high {
        Some(h) => low::plan(&list, &targets, wave64, h)?,
        None => low::Low::default(),
    };
    let node = node_code(NODE)?;
    let one = node_code(NODE_JOINED)?;
    let main = one.iter().position(|i| i.name() == Some("s_branch")).ok_or_else(|| XlateError::Feature("the node test's end".into()))?;
    let (mut own, mut nodes, mut joins) = (vgprs, 0, 0);
    // What the joined node test makes needless: by offset, what stands for it, with the registers of its place.
    let mut needless: HashMap<usize, (Option<u8>, Places)> = HashMap::new();
    let mut seldom: Vec<Item> = Vec::new();
    for (k, i) in list.iter().enumerate() {
        let name = i.name().ok_or_else(|| unsupported(i))?;
        let at = Place::Title(i.offset);
        let plain = |words: Vec<u32>, fx: Fx| Item { at, words, fx, to: None, ends: false };
        match name {
            "s_setpc_b64" => {
                let (to, _) = far(&list, k).ok_or_else(|| unsupported(i))?;
                let fx = Fx { sopp: true, ..Fx::default() };
                items.push(Item { at, words: vec![0xBF82_0000], fx, to: Some(Place::Title(to)), ends: true });
                continue;
            }
            "s_getpc_b64" => {
                let lo = i.words[0] >> 16 & 0x7F;
                let touches = |j: &Instruction| effects(j, wave64).map_or(true, |x| (x.read | x.write) >> lo & 1 != 0);
                let j = (k + 1..list.len().min(k + 12)).find(|&j| touches(&list[j])).ok_or_else(|| unsupported(i))?;
                let w = &list[j].words;
                if !jumps.contains(&j) {
                    if list[j].name() != Some("s_add_u32") || w.len() != 2 || w[0] & 0xFFFF != 0xFF00 | lo || w[0] >> 16 & 0x7F != lo {
                        return Err(unsupported(i));
                    }
                    let to = i.offset + 4 + w[1] as usize;
                    let before = end(&list[list.partition_point(|q| q.offset <= to) - 1]);
                    if to < before || to >= code.len() {
                        return Err(XlateError::Feature("a table inside an instruction or past the program".into()));
                    }
                    data = data.min(before);
                    tables.insert(list[j].offset, (i.offset, to));
                }
                let fx = Fx { salu: true, write: 3 << lo, ..Fx::default() };
                items.push(plain(i.words.clone(), fx));
                continue;
            }
            "s_setreg_imm32_b32" | "s_setreg_b32" => {
                // The mode; or the base of scratch memory, which nothing here uses.
                match i.words[0] & 0x3F {
                    1 => {}
                    20 | 21 if i.words.len() == 2 => {
                        items.push(plain(vec![NOP], Fx { sopp: true, ..Fx::default() }));
                        continue;
                    }
                    _ => return Err(unsupported(i)),
                }
            }
            "image_bvh_intersect_ray" | "image_bvh64_intersect_ray" => {
                let Fields::Image { data: Operand::Vector { reg: answer, .. }, addr, rsrc: Operand::Scalar { code: desc, .. }, a16: false, .. } = i.fields(wave64) else { return Err(unsupported(i)) };
                let regs: Vec<u16> = addr.iter().flat_map(|a| if let Operand::Vector { reg, dwords } = *a { (0..dwords).map(|k| 256 + u16::from(reg) + u16::from(k)).collect() } else { Vec::new() }).collect();
                let wide = name == "image_bvh64_intersect_ray";
                if wave64 || regs.len() < 11 + usize::from(wide) {
                    return Err(unsupported(i));
                }
                let mut inputs = [128u16; 12];
                inputs[0] = regs[0];
                inputs[if wide { 1 } else { 2 }..].copy_from_slice(&regs[1..11 + usize::from(wide)]);
                own = own.max(vgprs + NODE_VGPRS);
                let mut scalar = own_scalars.ok_or_else(|| unsupported(i))?;
                (scalar[0], scalar[1]) = (desc, desc + 1);
                let p = Places { inputs, answer: answer.into(), own: vgprs, scalar };
                items.push(plain(Vec::new(), Fx::default()));
                let shape = if joined && scalar[7] != 0 { walk_at(code, i.offset) } else { None };
                if let Some(s) = shape {
                    joins += 1;
                    needless.extend(s.reads.iter().map(|&(o, w)| (i.offset + o, (Some(w), p.clone()))));
                    needless.extend(s.gone.iter().map(|&o| (i.offset + o, (None, p.clone()))));
                }
                for (q, n) in if shape.is_some() { &one } else { &node }.iter().enumerate() {
                    if shape.is_some() && q == main {
                        continue;
                    }
                    let words = p.moved(n)?;
                    let fx = effects(&Instruction { offset: 0, encoding: n.encoding, opcode: n.opcode, words: words.clone() }, wave64)?;
                    let to = n.name().is_some_and(|m| m.starts_with("s_cbranch") || m == "s_branch").then(|| Place::Node(nodes, target_of(n)));
                    let ends = n.name() == Some("s_branch");
                    let item = Item { at: Place::Node(nodes, n.offset), words, fx, to, ends };
                    if shape.is_some() && q > main { seldom.push(item) } else { items.push(item) }
                }
                nodes += 1;
                continue;
            }
            _ => {}
        }
        if let Some((read, p)) = needless.get(&i.offset) {
            for (j, words) in stands_for(i, *read, p, wave64)?.into_iter().enumerate() {
                let fx = if words.is_empty() { Fx::default() } else { effects(&decoded(&words)?, wave64)? };
                items.push(Item { at: if j == 0 { at } else { Place::Node(COPIES, i.offset * 16 + j) }, words, fx, to: None, ends: false });
            }
            continue;
        }
        let mut i = i.clone();
        if let Some(&w) = low.words.get(&k) {
            i.words[0] = w;
        }
        let i = &i;
        // (What stands around a load: the first has its place, for branches to it.)
        let around = |j: usize, words: &Vec<u32>| -> R<Item> {
            let read = gfx10::decode(&words.iter().chain(&[0xBF81_0000]).flat_map(|w| w.to_le_bytes()).collect::<Vec<_>>()).map_err(|e| XlateError::Decode(e.to_string()))?;
            Ok(Item { at: if j == 0 { at } else { Place::Node(AROUND, i.offset * 16 + j) }, words: words.clone(), fx: effects(&read[0], wave64)?, to: None, ends: false })
        };
        let (put, after) = (low.before.get(&k), low.after.get(&k));
        if put.is_some() || after.is_some() {
            let put = put.map_or(&[][..], |p| p);
            for (j, w) in put.iter().enumerate() {
                items.push(around(j, w)?);
            }
            items.push(Item { at: if put.is_empty() { at } else { Place::Node(AROUND, i.offset * 16 + 8) }, words: i.words.clone(), fx: effects(i, wave64)?, to: None, ends: false });
            for (j, w) in after.into_iter().flatten().enumerate() {
                items.push(around(9 + j, w)?);
            }
            continue;
        }
        let mut fx = effects(i, wave64)?;
        let mut words = i.words.clone();
        if name == "s_clause" {
            // Images with loose addresses are not safe in a clause.
            let n = (words[0] & 0x3F) as usize + 1;
            if list[k + 1..].iter().take(n).any(|q| q.encoding == Encoding::Mimg && q.words[0] >> 1 & 3 != 0) {
                words[0] = NOP;
            }
            fx.salu = false;
        }
        if i.encoding == Encoding::Mimg && words[0] >> 1 & 3 > 1 {
            let Fields::Image { addr, .. } = i.fields(wave64) else { return Err(unsupported(i)) };
            for (j, a) in addr.iter().enumerate() {
                let Operand::Vector { reg, .. } = *a else { return Err(unsupported(i)) };
                items.push(Item { at: if j == 0 { at } else { Place::Node(u32::MAX, i.offset * 16 + j) }, words: vec![VECTOR | u32::from(vgprs) + (j as u32) << 17 | u32::from(reg)], fx: Fx { valu: true, ..Fx::default() }, to: None, ends: false });
            }
            if joins != 0 && addr.len() > GATHERED {
                return Err(XlateError::Registers("an image with too many addresses beside a joined node test".into()));
            }
            own = own.max(vgprs + addr.len() as u16);
            let fx = Fx { loose: false, ..fx };
            items.push(Item { at: Place::Node(u32::MAX, i.offset * 16 + 15), words: vec![words[0] & !6, words[1] & !0xFF | u32::from(vgprs)], fx, to: None, ends: false });
            continue;
        }
        if let Some(list) = dot(i, vgprs) {
            own = own.max(vgprs + DOT_VGPRS);
            for (j, words) in list.into_iter().enumerate() {
                let fx = effects(&decoded(&words)?, wave64)?;
                items.push(Item { at: if j == 0 { at } else { Place::Node(DOT, i.offset * 16 + j) }, words, fx, to: None, ends: false });
            }
            continue;
        }
        let branch = name == "s_branch" || name.starts_with("s_cbranch");
        items.push(Item { at, words, fx, to: branch.then(|| Place::Title(target_of(i))), ends: name == "s_branch" || name == "s_endpgm" });
    }
    items.append(&mut seldom);
    if own > 256 {
        return Err(XlateError::Registers(format!("{own} vector registers")));
    }
    let too_far = || XlateError::Feature("a branch too far".into());
    let mut steps = 0;
    let (index, before, padded, pos, size, live, waits) = 'steps: loop {
        let index: HashMap<Place, usize> = items.iter().enumerate().map(|(k, i)| (i.at, k)).collect();
        let to: Vec<Option<usize>> = items.iter().map(|i| i.to.map(|p| index.get(&p).copied().ok_or_else(|| XlateError::Feature("a branch into nothing".into()))).transpose()).collect::<R<_>>()?;
        let next = |k: usize| [(!items[k].ends).then_some(k + 1), to[k]].into_iter().flatten();
        // The state before each instruction; and what is written on every way to it.
        let mut states: Vec<Option<St>> = vec![None; items.len()];
        let mut written: Vec<Option<u128>> = vec![None; items.len()];
        let mut live = 0u128;
        (states[0], written[0]) = (Some(St::default()), Some(0));
        let mut todo = vec![0usize];
        while let Some(k) = todo.pop() {
            let (Some(s), Some(w)) = (states[k], written[k]) else { continue };
            let x = &items[k].fx;
            let (s, w2) = (hazards(s, x, to[k].is_some(), &mut Vec::new()), w | x.write);
            live |= x.read & !w & SGPRS;
            for n in next(k) {
                let (a, b) = (states.get(n).copied().flatten(), written.get(n).copied().flatten());
                if n >= items.len() {
                    return Err(XlateError::Decode("the code runs past its end".into()));
                }
                let (a2, b2) = (a.map_or(s, |a| a.join(s)), b.map_or(w2, |b| b & w2));
                if a != Some(a2) || b != Some(b2) {
                    (states[n], written[n]) = (Some(a2), Some(b2));
                    todo.push(n);
                }
            }
        }
        let mut before: Vec<Vec<u32>> = vec![Vec::new(); items.len()];
        let mut waits = 0;
        for (k, i) in items.iter().enumerate() {
            if let Some(s) = states[k] {
                hazards(s, &i.fx, to[k].is_some(), &mut before[k]);
                waits += before[k].len() as u32;
            }
        }
        // Places; a branch by 0x3F dwords is one the card gets wrong.
        let mut padded = vec![false; items.len()];
        loop {
            let mut at = 0i64;
            let pos: Vec<i64> = (0..items.len())
                .map(|k| {
                    let here = at;
                    at += (before[k].len() + items[k].words.len() + usize::from(padded[k])) as i64;
                    here
                })
                .collect();
            let mut again = false;
            let mut step = None;
            for k in 0..items.len() {
                let Some(t) = to[k] else { continue };
                let off = pos[t] - (pos[k] + before[k].len() as i64) - 1;
                if off == 0x3F && !padded[k] {
                    (padded[k], again) = (true, true);
                }
                let Ok(off) = i16::try_from(off) else {
                    let Place::Title(o) = items[k].at else { return Err(too_far()) };
                    let Some(&(add, pc)) = fars.get(&o) else {
                        // One step on the way: a branch of its own, behind an instruction nothing goes on from.
                        let (near, there) = (pos[k], pos[t]);
                        let on_the_way = |j: &usize| items[*j].ends && (near - pos[*j]).abs() < 0x7F00 && (there - pos[*j]).abs() + 0x400 < (there - near).abs();
                        let e = (k.min(t)..k.max(t)).filter(on_the_way).min_by_key(|&j| (there - pos[j]).abs()).ok_or_else(too_far)?;
                        let at = Place::Node(STEP, steps);
                        let to = items[k].to.replace(at);
                        step = Some((e + 1, Item { at, words: vec![0xBF82_0000], fx: Fx { sopp: true, ..Fx::default() }, to, ends: true }));
                        steps += 1;
                        break;
                    };
                    let (a, p) = (index[&Place::Title(add)], index[&Place::Title(pc)]);
                    let by = 4 * (pos[t] - (pos[p] + before[p].len() as i64 + 1));
                    // (A sum with a carry below, a difference: the way it goes is the title's, as the order is.)
                    let sub = items[a].words[0] >> 23 & 0x7F == 1;
                    items[a].words[1] = if sub { -by } else { by } as u32;
                    items[k].words[0] = 0xBE80_2000 | items[a].words[0] & 0xFF;
                    continue;
                };
                let op = if items[k].words[0] >> 23 == 0x17F { items[k].words[0] & 0xFFFF_0000 } else { 0xBF82_0000 };
                items[k].words[0] = op | u32::from(off as u16);
            }
            if let Some((k, i)) = step {
                items.insert(k, i);
                continue 'steps;
            }
            if !again {
                break 'steps (index, before, padded, pos, at, live, waits);
            }
        }
    };
    let tail = (size as usize).next_multiple_of(64);
    for (add, (pc, to)) in &tables {
        let (a, p) = (index[&Place::Title(*add)], index[&Place::Title(*pc)]);
        items[a].words[1] = (4 * tail + to - data - 4 * (pos[p] as usize + before[p].len() + 1)) as u32;
    }
    let mut words = Vec::with_capacity(tail + (code.len() - data) / 4);
    for (k, i) in items.iter().enumerate() {
        words.extend_from_slice(&before[k]);
        words.extend_from_slice(&i.words);
        if padded[k] {
            words.push(NOP);
        }
    }
    if !tables.is_empty() {
        words.resize(tail, CODE_END);
        words.extend(code[data..].chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().expect("4 bytes"))));
    }
    Ok(Code { words, vgprs: own, live, nodes, joins, waits })
}

/// What stands for a `v_dot4_i32_i8` without modifiers: the products of its bytes, with a sign, one after the other added to its
/// third source. `own`: the first of [`DOT_VGPRS`] registers to use (the sources may be the result's register).
fn dot(i: &Instruction, own: u16) -> Option<Vec<Vec<u32>>> {
    // (opsel_hi is set for all three; no clamp, no neg.)
    if i.name() != Some("v_dot4_i32_i8") || i.words[0] >> 8 & 0xFF != 0x40 || i.words[1] >> 27 != 3 {
        return None;
    }
    let [a, b, c] = [0, 9, 18].map(|at| i.words[1] >> at & 0x1FF);
    let literal = i.words.get(2).copied();
    let [left, right, sum] = [0, 1, 2].map(|k| u32::from(own) + k);
    // The byte `k` of a source as a number: a register's goes to `to` first, a literal's is a literal (-16 to 64: an inline constant).
    let byte = |list: &mut Vec<Vec<u32>>, source: u32, k: u32, to: u32| match literal {
        Some(l) if source == 255 => {
            let n = i32::from((l >> (8 * k)) as u8 as i8);
            match n {
                0..=64 => (128 + n as u32, None),
                -16..=-1 => ((192 - n) as u32, None),
                _ => (255, Some(n as u32)),
            }
        }
        _ => {
            // v_bfe_i32 to, source, 8 * k, 8
            list.push(vec![0xD549_0000 | to, source | (128 + 8 * k) << 9 | 136 << 18]);
            (256 + to, None)
        }
    };
    let mut list = Vec::new();
    // (A literal as the sum goes first, as one instruction holds one.)
    let mut so_far = c;
    if c == 255 {
        list.push(vec![VECTOR & !0x1FF | sum << 17 | 255, literal?]);
        so_far = 256 + sum;
    }
    for k in 0..4 {
        let (x, l) = byte(&mut list, a, k, left);
        let (y, m) = byte(&mut list, b, k, right);
        if l.is_some() && m.is_some() {
            return None;
        }
        // v_mad_i32_i24
        let to = if k == 3 { i.words[0] & 0xFF } else { sum };
        list.push([0xD542_0000 | to, x | y << 9 | so_far << 18].into_iter().chain(l).chain(m).collect());
        so_far = 256 + sum;
    }
    Some(list)
}

fn decoded(words: &[u32]) -> R<Instruction> {
    let bytes: Vec<u8> = words.iter().chain(&[0xBF81_0000]).flat_map(|w| w.to_le_bytes()).collect();
    Ok(gfx10::decode(&bytes).map_err(|e| XlateError::Decode(e.to_string()))?.swap_remove(0))
}

/// What stands for the title's instruction `i` behind a [`NODE_JOINED`]: copies of what that has read; nothing for one that made
/// an address.
fn stands_for(i: &Instruction, read: Option<u8>, p: &Places, wave64: bool) -> R<Vec<Vec<u32>>> {
    let name = i.name().unwrap_or("");
    let Some(read) = read else {
        return if name.starts_with("v_") || name.starts_with("global_load") { Ok(vec![Vec::new()]) } else { Err(unsupported(i)) };
    };
    let (to, count) = match i.fields(wave64) {
        Fields::Flat { dst: Some(Operand::Vector { reg, dwords }), .. } if name.starts_with("global_load_dword") && read < TWO => (reg, dwords),
        Fields::Buffer { .. } if name == "buffer_load_dword" && read >= TWO => ((i.words[1] >> 8) as u8, 1),
        _ => return Err(unsupported(i)),
    };
    let copy = |to: u8, from: u16| vec![0x7E00_0200 | u32::from(to) << 17 | u32::from(p.v(from))];
    Ok(match read {
        BY_KIND => {
            // v_cmp_eq_u32 s8, 8, kind; v_cndmask_b32: word 13, or 14.
            let of = u32::from(p.scalar[8]);
            vec![vec![0xD4C2_0000 | of, 0x88 | u32::from(p.v(KIND)) << 9], vec![0xD501_0000 | u32::from(to), u32::from(p.v(kept(13))) | u32::from(p.v(kept(14))) << 9 | of << 18]]
        }
        TWO => {
            // (dwordx2, one opcode on. The title waits for it at once.)
            let words = vec![i.words[0] + (1 << 18), i.words[1] & !0xFF00 | u32::from(p.v(SPARE) - 256) << 8];
            vec![words, vec![0xBF8C_3F70], copy(to, SPARE)]
        }
        SECOND => vec![copy(to, SPARE + 1)],
        k => (0..count).map(|j| copy(to + j, kept(k + j))).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use larp_shader::native::{HwStage, native_programs};

    fn bytes(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    const END: u32 = 0xBF81_0000;

    /// Every `s_getpc_b64` of `code` with the sum behind it: the address it makes.
    fn addresses(code: &[u8]) -> Vec<usize> {
        let list = gfx10::decode(code).unwrap();
        let sums = list.windows(2).filter(|w| w[0].name() == Some("s_getpc_b64"));
        sums.map(|w| {
            let by = i64::from(w[1].words[1] as i32);
            (w[0].offset as i64 + 4 + if w[1].name() == Some("s_sub_u32") { -by } else { by }) as usize
        })
        .collect()
    }

    /// `our` form of `title` does the same: beside what is put in, the same instructions in the same order, branches to the
    /// same ones, and tables with the same words. Of a node test only its two ends are looked for.
    fn same(title: &[u8], our: &Code, vgprs: u16) {
        let start = title.chunks_exact(12).take_while(|c| c[2..4] == [0x80, 0xD5]).count() * 12;
        let title = &title[start..];
        let ours = bytes(&our.words);
        let (a, b) = (gfx10::decode(title).unwrap(), gfx10::decode(&ours).unwrap());
        let far_to = |l: &[Instruction], k: usize| if l[k].name() == Some("s_setpc_b64") { far(l, k).map(|f| f.0) } else { let n = l[k].name().unwrap(); (n == "s_branch" || n.starts_with("s_cbranch")).then(|| target_of(&l[k])) };
        let for_dot = |i: &Instruction| matches!(i.name(), Some("v_bfe_i32" | "v_mad_i32_i24")) && i.words[0] & 0xFF >= u32::from(vgprs);
        let put_in = |i: &Instruction| for_dot(i) || matches!(i.words[0], WAIT_READ | WAIT_EXEC | SCALAR | WAIT_STORES | VECTOR | NOP) || i.name() == Some("v_mov_b32") && i.words[0] >> 17 & 0xFF >= u32::from(vgprs);
        // For each of the title's: where a jump to it may land (behind the one before, past a no-op), and it.
        let (mut j, mut at) = (0, HashMap::new());
        let mut pairs = Vec::new();
        let ends = |i: &Instruction| matches!(i.name(), Some("s_branch" | "s_setpc_b64" | "s_endpgm"));
        let jumps = |i: &Instruction| i.name() == Some("s_branch");
        let gone = |l: &[Instruction]| l.iter().filter(|i| matches!(i.name(), Some("s_branch" | "s_setpc_b64"))).count();
        let count = gone(&b) - gone(&a);
        let mut steps = HashSet::new();
        for (k, i) in a.iter().enumerate() {
            // A step on a far way: behind an end, and no branch of the title's stands there.
            while steps.len() < count && b[..j].iter().rev().find(|q| !put_in(q)).is_some_and(&ends) && b.get(j).is_some_and(&jumps) && (!ends(i) || i.name() == Some("s_endpgm") || b.get(j + 1).is_some_and(&jumps)) {
                steps.insert(b[j].offset);
                j += 1;
            }
            let lands = j;
            if is_node_test(i) {
                while b[j].name() != Some("s_cselect_b32") {
                    assert!(put_in(&b[j]));
                    j += 1;
                }
                at.insert(i.offset, (lands, j));
                j += b[j..].iter().position(|q| q.name() == Some("s_cmp_lg_u32")).unwrap() + 1;
                for _ in 0..4 {
                    while b[j].words[0] == SCALAR {
                        j += 1;
                    }
                    assert!(b[j].name() == Some("v_mov_b32"));
                    j += 1;
                }
                continue;
            }
            let is = |q: &Instruction| {
                let (n, m) = (i.name().unwrap(), q.name().unwrap());
                n == m || n == "v_dot4_i32_i8" && m == "v_mad_i32_i24" || n == "s_setpc_b64" && m == "s_branch" || matches!(n, "s_setreg_imm32_b32" | "s_clause") && m == "s_nop"
            };
            while !(is(&b[j]) && (i.words == b[j].words || !put_in(&b[j]) || matches!(i.name(), Some("s_setreg_imm32_b32" | "s_clause")))) {
                assert!(put_in(&b[j]) && j + 1 < b.len(), "{i:x?} is {:x?}, {:x?} of {:x?}", b[j], pairs.last(), b.len());
                j += 1;
            }
            at.insert(i.offset, (lands, j));
            pairs.push((k, j));
            j += 1;
        }
        assert!(b[j..].iter().all(put_in) && steps.len() == count);
        for (k, j) in pairs {
            let (x, y) = (&a[k], &b[j]);
            match (far_to(&a, k), far_to(&b, j)) {
                (None, None) => {
                    let gathered = x.encoding == Encoding::Mimg && x.words[0] >> 1 & 3 > 1;
                    let sum = k > 0 && a[..k].iter().rev().take(12).any(|q| q.name() == Some("s_getpc_b64")) && x.words[0] >> 8 & 0xFF == 0xFF;
                    let dropped = y.words[0] == NOP;
                    let sums = x.name() == Some("v_dot4_i32_i8") && x.words[0] & 0xFF == y.words[0] & 0xFF;
                    assert!(x.words == y.words || sums || gathered || dropped || sum && x.words[0] == y.words[0], "{x:x?} is {y:x?}");
                }
                (Some(t), Some(mut u)) => {
                    while steps.contains(&u) {
                        u = target_of(&b[b.partition_point(|i| i.offset < u)]);
                    }
                    let (from, to) = at[&t];
                    let lands = b.partition_point(|i| i.offset < u);
                    assert!(b[lands].offset == u && (from..=to).contains(&lands) && b[from..lands].iter().all(|i| i.words[0] == NOP), "a branch from {:#x} to {t:#x} goes to {u:#x}", x.offset);
                }
                other => panic!("{x:x?} is {y:x?}: {other:x?}"),
            }
        }
        let code: HashSet<usize> = a.iter().map(|i| i.offset).collect();
        for (t, u) in addresses(title).into_iter().zip(addresses(&ours)).filter(|p| !code.contains(&p.0)) {
            assert!(title[t..] == ours[u..][..title.len() - t], "the table at {t:#x} is not at {u:#x}");
        }
        assert_eq!(addresses(title).len(), addresses(&ours).len());
    }

    /// An image with loose address registers never comes right behind a `v_writelane_b32`, by a branch either.
    #[test]
    fn nothing_loose_behind_a_lane_write() {
        const LANE: [u32; 2] = [0xD761_0005, 0x0001_0080]; // v_writelane_b32 v5, 0, 0
        const LOOSE: [u32; 3] = [0xF080_0F0A, 0x0040_0800, 0x0000_0009]; // image_sample v[8:11], [v0, v9], s[0:7], s[8:11]
        const PLAIN: [u32; 2] = [0xF080_0F08, 0x0040_0800];
        let waits = |parts: &[&[u32]]| translate_as(&bytes(&[&parts.concat()[..], &[END]].concat()), false, 16, None, false).unwrap();
        let code = waits(&[&LANE, &LOOSE]);
        assert_eq!((code.waits, code.words[2]), (1, NOP));
        assert_eq!(waits(&[&LANE, &PLAIN]).waits, 0);
        assert_eq!(waits(&[&LANE, &[VECTOR], &LOOSE]).waits, 0);
        // s_cbranch_scc0 over the instruction between.
        let code = waits(&[&LANE, &[0xBF84_0001], &[VECTOR], &LOOSE]);
        assert_eq!(code.waits, 0);
        // A loop whose last instruction writes a lane and whose first is the image, entered past it.
        assert_eq!(waits(&[&[VECTOR], &LOOSE, &LANE, &LOOSE]).waits, 1);
    }

    /// What stands for a dot product makes the same number: run here, as the three instructions are.
    #[test]
    fn a_dot_product_of_bytes() {
        fn run(list: &[Vec<u32>], v: &mut [u32; 32], s: &[u32; 8]) {
            for w in list {
                let get = |v: &[u32; 32], c: u32| match c {
                    0..8 => s[c as usize],
                    128..=192 => c - 128,
                    193..=208 => 192u32.wrapping_sub(c),
                    255 => *w.last().unwrap(),
                    _ => v[c as usize - 256],
                };
                if w[0] >> 25 == 0x3F {
                    assert_eq!(w[0] >> 9 & 0xFF, 1);
                    v[(w[0] >> 17 & 0xFF) as usize] = get(v, w[0] & 0x1FF);
                    continue;
                }
                let [a, b, c] = [0, 9, 18].map(|at| get(v, w[1] >> at & 0x1FF));
                let signed = |x: u32| (x << 8) as i32 >> 8;
                v[(w[0] & 0xFF) as usize] = match decoded(w).unwrap().name() {
                    Some("v_bfe_i32") => ((a >> b) << (32 - c)) as i32 >> (32 - c),
                    Some("v_mad_i32_i24") => signed(a).wrapping_mul(signed(b)).wrapping_add(c as i32),
                    other => panic!("{other:?}"),
                } as u32;
            }
        }
        let mut x = 1u32;
        let mut next = || {
            x = x.wrapping_mul(0x0019_660D).wrapping_add(0x3C6E_F35F);
            x ^ x >> 15
        };
        // (result, sources): registers of both kinds, a literal at each place, an inline constant; the result's register among them.
        for (to, a, b, c) in [(4, 256, 1, 2), (0, 256, 1, 2), (1, 256, 257, 258), (4, 256, 255, 3), (0, 256, 255, 3), (5, 255, 257, 2), (2, 256, 1, 258), (4, 256, 257, 255), (4, 1, 256, 196), (2, 255, 256, 258)] {
            for _ in 0..200 {
                let (mut v, mut s) = ([0; 32], [0; 8]);
                v[..8].fill_with(&mut next);
                s.fill_with(&mut next);
                let l = next();
                let get = |c: u32| match c { 0..8 => s[c as usize], 196 => -4i32 as u32, 255 => l, _ => v[c as usize - 256] };
                let bytes = |x: u32| x.to_le_bytes().map(|b| i32::from(b as i8));
                let want = bytes(get(a)).iter().zip(bytes(get(b))).fold(get(c) as i32, |t, (x, y)| t.wrapping_add(x * y)) as u32;
                let mut words = vec![0xCC16_4000 | to, a | b << 9 | c << 18 | 3 << 27];
                if [a, b, c].contains(&255) {
                    words.push(l);
                }
                let i = decoded(&words).unwrap();
                run(&dot(&i, 16).unwrap(), &mut v, &s);
                assert_eq!(v[to as usize], want, "{words:x?}");
            }
        }
        assert!(dot(&decoded(&[0xCC16_C004, 256 | 1 << 9 | 2 << 18 | 3 << 27]).unwrap(), 16).is_none());
    }

    /// A branch over more than one reaches goes by a step behind an end on its way, forward and back.
    #[test]
    fn a_branch_too_far_takes_a_step() {
        // Images with loose addresses grow in ours: 4 words of the title's to 9.
        let grown = [0xF088_072Cu32, 0x00E5_3134, 0x3237_3635, 0x0000_3031]; // image_sample_d v[49:51], 7 addresses
        let half: Vec<u32> = std::iter::repeat_n(grown, 3_000).flatten().collect();
        // Over both halves; over the first.
        let mut title = vec![0xBF84_0000 | (2 * half.len() as u32 + 2), 0xBF84_0000 | (half.len() as u32 + 1)];
        title.extend(&half);
        title.push(0xBF82_0000 | half.len() as u32); // over the other half
        title.extend(&half);
        title.extend([0xBF85_0000 | (-(2 * half.len() as i32 + 3)) as u32 & 0xFFFF, END]); // back to the second word
        let c = translate(&bytes(&title), false, 60, None).unwrap();
        assert!(c.words.len() > 0x8000);
        same(&bytes(&title), &c, 60);
    }

    /// A program changed after it was compiled goes on behind its tables.
    #[test]
    fn a_table_between_two_parts_of_the_code() {
        #[rustfmt::skip]
        let title = [
            0xBE82_1F00, 0x8002_FF02, 24, 0x8203_8003, // s_getpc_b64 s[2:3], s_add_u32, s_addc_u32: the table
            0xF400_0101, 0xFA00_0000, // s_load_dword s4, s[2:3]
            0xBF82_0003, // s_branch, past the table
            0x1111_1111, 0x2222_2222, 0x3333_3333,
            END,
        ];
        // The sum's distance counts from behind s_getpc_b64.
        let c = translate(&bytes(&title), false, 4, None).unwrap();
        same(&bytes(&title), &c, 4);
        let to = addresses(&bytes(&c.words))[0] / 4;
        assert_eq!(c.words[to..to + 3], title[7..10]);
        // Not a table: inside the load.
        let mut inside = title;
        inside[2] = 16;
        assert!(translate(&bytes(&inside), false, 4, None).is_err());
    }

    /// Jumps no branch reaches stay the title's, forward and back, and count anew.
    #[test]
    fn far_jumps_stay_far() {
        const GAP: usize = 40_000;
        // s_cbranch_scc0 into the gap; s_getpc_b64 s[2:3], a sum or difference, s_setpc_b64 s[2:3].
        let jump = |sub: bool, by: i64| if sub { [0xBE82_1F00, 0x8082_FF02, -by as u32, 0x8283_8003, 0xBE80_2002] } else { [0xBE82_1F00, 0x8002_FF02, by as u32, if by < 0 { 0x8203_C103 } else { 0x8203_8003 }, 0xBE80_2002] };
        for sub in [false, true] {
            let mut title = vec![0xBF84_0006];
            title.extend(jump(false, 4 * (4 + GAP as i64)));
            title.push(END); // word 6
            title.extend(std::iter::repeat_n(0x7E00_0300, GAP - 1)); // v_mov_b32 v0, v0: no pad
            let words = title.len() as i64;
            title.extend(jump(sub, 4 * (6 - words - 1)));
            if sub {
                let at = title.len() - 4;
                title[at] = 0x8082_FF02;
            }
            let c = translate(&bytes(&title), false, 4, None).unwrap();
            assert_eq!(c.words.iter().filter(|w| **w == 0xBE80_2002).count(), 2);
            same(&bytes(&title), &c, 4);
        }
    }

    /// The joined node test's ways: all but the main one stand behind the first `s_branch`, and each comes back.
    #[test]
    fn the_joined_node_test_comes_back() {
        let code = node_code(NODE_JOINED).unwrap();
        let main = code.iter().position(|i| i.name() == Some("s_branch")).unwrap();
        let behind = code[main + 1].offset;
        let jumps = |i: &&Instruction| i.name().is_some_and(|n| n.starts_with("s_cbranch") || n == "s_branch");
        assert!(code[main + 1..].iter().filter(jumps).all(|i| i.name() == Some("s_branch") && target_of(i) < behind));
        assert_eq!(code[main + 1..].iter().filter(jumps).count(), 2);
        assert_eq!(code.last().unwrap().name(), Some("s_branch"));
        assert!(code[..main].iter().filter(jumps).all(|i| target_of(i) > i.offset));
    }

    /// Offsets of a walk's data lie in it, in order, each once.
    #[test]
    fn the_walks_data() {
        for w in &walks::WALKS {
            let s = &walks::SHAPES[w.shape];
            let mut all: Vec<usize> = s.reads.iter().map(|r| r.0).chain(s.gone.iter().copied()).collect();
            all.sort_unstable();
            assert!(all.windows(2).all(|p| p[0] < p[1]) && all[0] > 0 && *all.last().unwrap() < w.on);
            assert!(s.reads.iter().all(|r| matches!(r.1, 12..28 | 44 | 45 | 47 | BY_KIND | TWO | SECOND)));
        }
    }

    /// The title's programs that walk ray trees, with the joined node test: every known walk is found, and what is not of a node
    /// test or its reads is the title's, in order. Skipped without this PC's cache.
    #[test]
    fn the_titles_walks_joined() {
        let Some(cache) = std::env::var("LOCALAPPDATA").ok().and_then(|p| std::fs::read(std::path::Path::new(&p).join(r"larp\cache\pipelines\created-shaders.bin")).ok()) else { return };
        let mut rest = cache.strip_prefix(b"VICPSHD1").unwrap();
        let (mut seen, mut joins) = (HashSet::new(), Vec::new());
        while let Some((n, tail)) = rest.split_first_chunk::<4>() {
            let Some((c, next)) = tail.split_at_checked(u32::from_le_bytes(*n) as usize) else { break };
            rest = next;
            let Ok(c) = larp_shader::Container::parse(c) else { continue };
            for p in c.parts.iter().filter_map(|p| native_programs(p.data).ok()).flatten().filter(|p| p.stage == HwStage::Cs) {
                let title = p.patched_code();
                if !seen.insert(blake3::hash(&title)) || !gfx10::decode(&title).is_ok_and(|l| l.iter().any(is_node_test)) {
                    continue;
                }
                let (Ok(old), Ok(new)) = (translate_as(&title, p.wave64, p.vgprs, None, false), translate_as(&title, p.wave64, p.vgprs, None, true)) else { continue };
                assert_eq!((old.nodes, old.joins, old.live, old.vgprs), (new.nodes, 0, new.live, new.vgprs));
                if new.joins != 0 {
                    joins.push((blake3::hash(&title).to_hex()[..16].to_string(), new.nodes, new.joins, old.words.len(), new.words.len()));
                } else {
                    assert_eq!(old.words, new.words);
                }
            }
        }
        println!("{} programs with rays; joined: {joins:#?}", seen.len());
        assert!(joins.iter().all(|j| j.1 == j.2));
    }

    /// Every compute program of the title that this PC's cache has. Skipped without one.
    #[test]
    fn the_titles_programs() {
        let Some(cache) = std::env::var("LOCALAPPDATA").ok().and_then(|p| std::fs::read(std::path::Path::new(&p).join(r"larp\cache\pipelines\created-shaders.bin")).ok()) else { return };
        let mut rest = cache.strip_prefix(b"VICPSHD1").unwrap();
        let (mut seen, mut made, mut changed) = (HashSet::new(), 0, 0);
        let mut left: Vec<String> = Vec::new();
        while let Some((n, tail)) = rest.split_first_chunk::<4>() {
            let Some((c, next)) = tail.split_at_checked(u32::from_le_bytes(*n) as usize) else { break };
            rest = next;
            let Ok(c) = larp_shader::Container::parse(c) else { continue };
            for p in c.parts.iter().filter_map(|p| native_programs(p.data).ok()).flatten().filter(|p| p.stage == HwStage::Cs) {
                let title = p.patched_code();
                if !seen.insert(blake3::hash(&title)) {
                    continue;
                }
                let mut other = title.clone();
                larp_shader::emit::read_room_cells_together(&mut other);
                larp_shader::emit::cheaper_light(&mut other, larp_shader::emit::Cheaper { gather_half: true, fog_steps: 20, near_rays: true });
                for code in [Some(&title), (other != title).then_some(&other)].into_iter().flatten() {
                    match translate(code, p.wave64, p.vgprs, None) {
                        Ok(c) => {
                            made += 1;
                            changed += u32::from(code != &title);
                            same(code, &c, p.vgprs);
                        }
                        Err(e) => left.push(format!("{} {e}", &blake3::hash(code).to_hex()[..16])),
                    }
                }
            }
        }
        println!("{made} made, {changed} of them changed ones; left: {left:#?}");
        assert!(left.iter().all(|l| l.contains("image_bvh64") || l.contains("registers")), "{left:#?}");
    }
}
