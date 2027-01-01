//! Tests: one lane's run through a [`Module`], as the list of what it does to the outside.
//!
//! What a module computes itself (integers, 32-bit floats, booleans, its own memory) is
//! computed. What it asks the outside for (inputs, constants, reads, samples) is a value made
//! from the operation's name and operands, so two modules that ask the same are told the
//! same; or what the caller's `input` says. A wave is taken to be this lane alone. Two
//! translations of a program do the same in a lane exactly where their lists are equal.

use super::*;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
enum Val {
    /// A number of any type, by its bits.
    N(u64),
    /// A struct made from this.
    Made(u64),
    Parts(Vec<Val>),
}

/// How a lane's run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    Returned,
    /// It came to one block more often than `most`: a loop without an end for these inputs.
    Stuck,
}

thread_local! {
    /// Raw buffers give each dword by its place alone, whatever the load it is read in.
    pub(crate) static BY_PLACE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(crate) static CONSTANT_WORD: std::cell::Cell<Option<(u32, u32)>> = const { std::cell::Cell::new(None) };
}

fn mix(h: u64, x: u64) -> u64 {
    let mut z = (h ^ x).wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn hash_of(v: &Val) -> u64 {
    match v {
        Val::N(n) => mix(1, *n),
        Val::Made(h) => mix(2, *h),
        Val::Parts(all) => all.iter().fold(3, |h, v| mix(h, hash_of(v))),
    }
}

/// The 32-bit float of a 16-bit one, by bits.
fn half_bits(h: u16) -> u32 {
    let (sign, exp, frac) = (u32::from(h >> 15) << 31, u32::from(h >> 10 & 31), u32::from(h & 0x3FF));
    match (exp, frac) {
        (0, f) => sign | (f as f32 / 16_777_216.0).to_bits(),
        (31, 0) => sign | 0x7F80_0000,
        (31, f) => sign | 0x7FC0_0000 | f << 13,
        (e, f) => sign | (e + 112) << 23 | f << 13,
    }
}

/// The lanes of one wave, run one after the other: what only the lane itself has is made for each,
/// all else is the same for them, and a wave operation gives what it gave the first lane that came
/// to it (by instruction and the round of each loop around it). `reads` are looked at: the operand is to be
/// what the first lane had there.
#[derive(Default)]
pub(crate) struct Together {
    pub reads: Vec<u32>,
    lane: u64,
    given: HashMap<(u32, u64), Val>,
    operands: HashMap<(u32, u64), u64>,
    /// The loops: header, blocks, the round this lane is in.
    loops: Vec<(usize, Vec<bool>, u64)>,
    /// Operands compared; those that differed, by read.
    pub compared: u64,
    pub differ: Vec<u32>,
}

impl Together {
    pub fn looking_at(m: &Module, reads: &[u32]) -> Self {
        let loops = super::lanes::loops_of(m).into_iter().map(|(h, holds)| (h, holds, 0)).collect();
        Together { reads: reads.to_vec(), loops, ..Self::default() }
    }

    /// One more lane of the wave through `m`, for made-up inputs `seed`.
    pub fn run(&mut self, m: &Module, seed: u64, most: u32) -> End {
        self.lane += 1;
        m.run_lane(seed, most, &|_, _| None, Some(self)).1
    }

    /// Whether the operation `name` gives a lane something of its own.
    fn own(name: &str) -> bool {
        ["loadInput", "threadId", "flattenedThreadId", "coverage", "sampleIndex", "primitiveID", "vertexID", "evalSnapped", "evalCentroid",
         "evalSample", "attributeAtVertex", "innerCoverage", "waveGetLaneIndex", "wavePrefix", "waveIsFirstLane", "quad", "deriv"]
            .iter()
            .any(|n| name.starts_with(n))
    }
}

struct Run<'a> {
    m: &'a Module,
    vals: HashMap<u32, Val>,
    memory: HashMap<u64, Val>,
}

impl Module {
    fn bits_of(&self, t: Ty) -> u32 {
        match &self.types[t.0 as usize] {
            TypeDef::Int(n) => *n,
            TypeDef::Half => 16,
            TypeDef::Double => 64,
            _ => 32,
        }
    }

    /// Whether a block that can be reached calls the function `name`.
    pub(crate) fn calls(&self, name: &str) -> bool {
        let reached = self.reached();
        let mut run = (0..self.blocks.len()).filter(|&b| reached[b]).flat_map(|b| &self.blocks[b].body);
        run.any(|&i| matches!(&self.insts[i as usize].op, Op::Call(f, _) if self.funcs[*f as usize].name == name))
    }

    fn is_float(&self, t: Ty) -> bool {
        self.types[t.0 as usize] == TypeDef::Float
    }

    /// A value of type `t` from the hash `h`: small numbers often, and floats near one, so
    /// that both sides of the tests on them are taken.
    fn made(&self, t: Ty, h: u64) -> Val {
        match &self.types[t.0 as usize] {
            TypeDef::Int(1) => Val::N(h & 1),
            TypeDef::Int(8) => Val::N(h & 0xFF),
            TypeDef::Int(n) => {
                let x = if h & 3 == 0 { h >> 8 & 3 } else { h >> 8 };
                Val::N(if *n >= 64 { x } else { x & ((1 << n) - 1) })
            }
            TypeDef::Float => {
                let f = if h & 3 == 0 { (h >> 8 & 3) as f32 - 1.0 } else { (h >> 8 & 0xFFFF) as f32 / 16384.0 - 2.0 };
                Val::N(u64::from(f.to_bits()))
            }
            TypeDef::Half | TypeDef::Double => Val::N(h & 0x3FFF),
            _ => Val::Made(h),
        }
    }

    /// The run of one lane. `input` answers for an operation (its name and its operands'
    /// bits) with the bits of its result, or of the result's first part; `None` leaves the
    /// answer to the hash with `seed`.
    pub(crate) fn trace(&self, seed: u64, most: u32, input: &dyn Fn(&str, &[u64]) -> Option<u64>) -> (Vec<u64>, End) {
        self.run_lane(seed, most, input, None)
    }

    fn run_lane(
        &self,
        seed: u64,
        most: u32,
        input: &dyn Fn(&str, &[u64]) -> Option<u64>,
        mut wave: Option<&mut Together>,
    ) -> (Vec<u64>, End) {
        let mut r = Run { m: self, vals: HashMap::new(), memory: HashMap::new() };
        let mut out = Vec::new();
        let mut visits = vec![0u32; self.blocks.len()];
        let (mut from, mut at) = (usize::MAX, 0);
        loop {
            visits[at] += 1;
            if visits[at] > most {
                return (out, End::Stuck);
            }
            let round = wave.as_mut().map_or(0, |w| {
                for (h, holds, n) in &mut w.loops {
                    if *h == at {
                        *n = if from != usize::MAX && holds[from] { *n + 1 } else { 0 };
                    }
                }
                w.loops.iter().filter(|l| l.1[at]).fold(0, |k, l| mix(k, l.2))
            });
            let block = &self.blocks[at];
            let joined: Vec<(u32, Val)> = block
                .phis
                .iter()
                .map(|&i| {
                    let Op::Phi(edges) = &self.insts[i as usize].op else { panic!("a phi") };
                    let v = edges.iter().find(|e| e.1 == from).expect("an edge for the way taken").0;
                    (i, r.get(v))
                })
                .collect();
            r.vals.extend(joined);
            for &i in &block.body {
                let inst = &self.insts[i as usize];
                let mut seed = seed;
                let mut same = false;
                if let (Some(w), Op::Call(f, args)) = (&mut wave, &inst.op) {
                    let name = &self.funcs[*f as usize].name;
                    let name = name.strip_prefix("dx.op.").unwrap_or(name);
                    if Together::own(name) {
                        seed = mix(seed, w.lane);
                    } else {
                        same = name.starts_with("wave");
                    }
                    if w.reads.contains(&i) {
                        let x = r.num(args[1]);
                        w.compared += 1;
                        if *w.operands.entry((i, round)).or_insert(x) != x {
                            w.differ.push(i);
                        }
                    }
                }
                let mut v = r.step(inst, seed, &mut out, input);
                if same && let Some(w) = &mut wave {
                    v = w.given.entry((i, round)).or_insert(v).clone();
                }
                r.vals.insert(i, v);
            }
            from = at;
            at = match block.term.expect("a closed block") {
                Term::Br(t) => t,
                Term::CondBr(c, t, f) => if r.num(c) & 1 != 0 { t } else { f },
                Term::Ret => return (out, End::Returned),
            };
        }
    }
}

impl Run<'_> {
    fn constant(&self, id: u32) -> Val {
        let (t, c) = &self.m.consts[id as usize];
        let bits = self.m.bits_of(*t);
        match c {
            Const::Int(v) => Val::N(if bits >= 64 { *v as u64 } else { *v as u64 & ((1 << bits) - 1) }),
            Const::Float(b) => Val::N(u64::from(*b)),
            Const::Undef => match self.m.types[t.0 as usize] {
                TypeDef::Struct(..) | TypeDef::Array(..) => Val::Made(0),
                _ => Val::N(0),
            },
            Const::Aggregate(all) => Val::Parts(all.iter().map(|&e| self.constant(e)).collect()),
        }
    }

    fn get(&self, v: V) -> Val {
        match v {
            V::Const(c) => self.constant(c),
            V::Inst(i) => self.vals.get(&i).cloned().expect("a value before its use"),
            V::Global(g) => Val::N(mix(77, u64::from(g))),
            V::Func(f) => Val::N(u64::from(f)),
        }
    }

    fn num(&self, v: V) -> u64 {
        match self.get(v) {
            Val::N(n) => n,
            v => hash_of(&v),
        }
    }

    fn step(&mut self, inst: &Inst, seed: u64, out: &mut Vec<u64>, input: &dyn Fn(&str, &[u64]) -> Option<u64>) -> Val {
        let m = self.m;
        let bits = m.bits_of(inst.ty);
        let keep = |x: u64| Val::N(if bits >= 64 { x } else { x & ((1 << bits) - 1) });
        let signed = |x: u64, bits: u32| if bits >= 64 { x as i64 } else { ((x << (64 - bits)) as i64) >> (64 - bits) };
        match &inst.op {
            Op::Bin(op, a, b) => {
                let (x, y) = (self.num(*a), self.num(*b));
                if m.is_float(inst.ty) {
                    let (x, y) = (f32::from_bits(x as u32), f32::from_bits(y as u32));
                    let r = match op {
                        Bin::Add => x + y,
                        Bin::Sub => x - y,
                        Bin::Mul => x * y,
                        _ => x / y,
                    };
                    return Val::N(u64::from(r.to_bits()));
                }
                if !matches!(m.types[inst.ty.0 as usize], TypeDef::Int(_)) {
                    return keep(mix(mix(*op as u64, x), y));
                }
                let (sx, sy) = (signed(x, bits), signed(y, bits));
                let by = y & u64::from(bits - 1);
                keep(match op {
                    Bin::Add => x.wrapping_add(y),
                    Bin::Sub => x.wrapping_sub(y),
                    Bin::Mul => x.wrapping_mul(y),
                    Bin::UDiv => x.checked_div(y).unwrap_or(0),
                    Bin::SDiv => sx.checked_div(sy).unwrap_or(0) as u64,
                    Bin::URem => x.checked_rem(y).unwrap_or(0),
                    Bin::Shl => x << by,
                    Bin::LShr => x >> by,
                    Bin::AShr => (sx >> by) as u64,
                    Bin::And => x & y,
                    Bin::Or => x | y,
                    Bin::Xor => x ^ y,
                })
            }
            Op::Cast(op, v) => {
                let x = self.num(*v);
                let from = m.type_of(*v);
                let wide = m.bits_of(from);
                match op {
                    Cast::Trunc | Cast::ZExt | Cast::Bitcast => keep(x),
                    Cast::SExt => keep(signed(x, wide) as u64),
                    Cast::UiToFp if m.is_float(inst.ty) => Val::N(u64::from((x as f32).to_bits())),
                    Cast::SiToFp if m.is_float(inst.ty) => Val::N(u64::from((signed(x, wide) as f32).to_bits())),
                    Cast::FpToUi if m.is_float(from) => keep(f32::from_bits(x as u32) as u64),
                    Cast::FpToSi if m.is_float(from) => keep(f32::from_bits(x as u32) as i64 as u64),
                    _ => m.made(inst.ty, mix(*op as u64 + 100, x)),
                }
            }
            Op::Cmp(p, a, b) => {
                let (x, y) = (self.num(*a), self.num(*b));
                let t = m.type_of(*a);
                let wide = m.bits_of(t);
                let (sx, sy) = (signed(x, wide), signed(y, wide));
                use std::cmp::Ordering::{Equal, Greater, Less};
                let r = match *p {
                    pred::EQ => x == y,
                    pred::NE => x != y,
                    pred::IUGT => x > y,
                    pred::IUGE => x >= y,
                    pred::IULT => x < y,
                    pred::IULE => x <= y,
                    pred::SGT => sx > sy,
                    pred::SGE => sx >= sy,
                    pred::SLT => sx < sy,
                    pred::SLE => sx <= sy,
                    p => {
                        // (bits of a float predicate: equal, greater, less, unordered)
                        let order = if m.is_float(t) {
                            f32::from_bits(x as u32).partial_cmp(&f32::from_bits(y as u32))
                        } else {
                            Some(x.cmp(&y))
                        };
                        let bit = match order {
                            Some(Equal) => 1,
                            Some(Greater) => 2,
                            Some(Less) => 4,
                            None => 8,
                        };
                        p & bit != 0
                    }
                };
                Val::N(u64::from(r))
            }
            Op::Select(c, a, b) => self.get(if self.num(*c) & 1 != 0 { *a } else { *b }),
            Op::Extract(v, k) => match self.get(*v) {
                Val::Parts(all) => all[*k as usize].clone(),
                v => m.made(inst.ty, mix(hash_of(&v), u64::from(*k))),
            },
            Op::Gep(_, p, at) => {
                let h = at.iter().fold(self.num(*p), |h, &v| mix(h, self.num(v)));
                Val::N(h)
            }
            Op::Load(p) => {
                let p = self.num(*p);
                self.memory.get(&p).cloned().unwrap_or_else(|| m.made(inst.ty, mix(seed, p)))
            }
            Op::Store(p, v) => {
                let (p, v) = (self.num(*p), self.get(*v));
                out.push(mix(p, hash_of(&v)));
                self.memory.insert(p, v);
                Val::N(0)
            }
            Op::AtomicRmw(op, p, v) => {
                let (p, v) = (self.num(*p), self.get(*v));
                let h = mix(mix(*op as u64, p), hash_of(&v));
                out.push(h);
                m.made(inst.ty, mix(seed, h))
            }
            Op::CmpXchg(p, a, b) => {
                let h = [a, b].iter().fold(self.num(*p), |h, v| mix(h, self.num(**v)));
                out.push(h);
                Val::Made(mix(seed, h))
            }
            Op::Phi(_) => unreachable!("a phi in a body"),
            Op::Call(f, args) => {
                let f = &m.funcs[*f as usize];
                // (the first operand of a `dx.op` is its number)
                let all: Vec<Val> = args.iter().skip(1).map(|&a| self.get(a)).collect();
                let nums: Vec<u64> = all.iter().map(|v| if let Val::N(n) = v { *n } else { hash_of(v) }).collect();
                let name = f.name.strip_prefix("dx.op.").unwrap_or(&f.name);
                let h = name.bytes().fold(5, |h, b| mix(h, u64::from(b)));
                let h = all.iter().fold(h, |h, v| mix(h, hash_of(v)));
                let wave = name.starts_with("wave") || name.starts_with("quad");
                if !wave && !matches!(f.attr, Some(Attr::ReadNone | Attr::ReadOnly)) {
                    out.push(h);
                }
                // Test input for a particular word of the compute constants. The normal
                // input callback supplies only component zero of a structured result.
                if name == "cbufferLoadLegacy.i32" && let Some((word, value)) = CONSTANT_WORD.get()
                    && nums.get(1) == Some(&u64::from(word / 4))
                {
                    let mut parts = vec![Val::N(0); 4];
                    parts[(word % 4) as usize] = Val::N(u64::from(value));
                    return Val::Parts(parts);
                }
                // (handle, byte, no element, mask, alignment)
                if name.starts_with("rawBufferLoad") && BY_PLACE.get()
                    && let TypeDef::Struct(_, parts) = &m.types[inst.ty.0 as usize]
                {
                    let place = |k: usize| mix(mix(seed, nums[0]), (nums[1] + 4 * k as u64) & 0xFFFF_FFFF);
                    let part = |(k, &t): (usize, &Ty)| if nums[3] >> k & 1 != 0 { m.made(t, place(k)) } else { Val::N(0) };
                    return Val::Parts(parts.iter().enumerate().map(part).collect());
                }
                #[cfg(feature = "spirv")]
                if let Some(x) = super::spirv::tests::answered(self.num(args[0]), name, &nums) {
                    return if let [x] = x[..] { Val::N(x) } else { Val::Parts(x.into_iter().map(Val::N).collect()) };
                }
                if let Some(x) = input(name, &nums) {
                    return match m.types[inst.ty.0 as usize].clone() {
                        TypeDef::Struct(_, parts) => Val::Parts(
                            parts.iter().enumerate().map(|(k, &t)| if k == 0 { Val::N(x) } else { m.made(t, mix(h, k as u64)) }).collect(),
                        ),
                        _ => keep(x),
                    };
                }
                let base = name.split('.').next().unwrap_or(name);
                match base {
                    "waveReadLaneFirst" | "waveReadLaneAt" | "quadReadLaneAt" | "quadOp" | "waveActiveOp" | "waveActiveBit"
                    | "waveAnyTrue" | "waveAllTrue" | "waveAllBitCount" => return keep(nums[0]),
                    "waveGetLaneIndex" | "wavePrefixOp" | "wavePrefixBitCount" => return keep(0),
                    // (exact: the low sixteen bits as a half)
                    "legacyF16ToF32" => return Val::N(u64::from(half_bits(nums[0] as u16))),
                    // (exact: a loop over the bits of a word ends when they are gone)
                    "unaryBits" if name == "unaryBits.i32" => match self.get(args[0]) {
                        Val::N(31) => return Val::N(u64::from((nums[0] as u32).count_ones())),
                        Val::N(32) if nums[0] as u32 == 0 => return Val::N(0xFFFF_FFFF),
                        Val::N(32) => return Val::N(u64::from((nums[0] as u32).trailing_zeros())),
                        _ => {}
                    },
                    // (exact: the maximum and minimum of two native halves, of which one that is no number gives the other)
                    "binary" if name == "binary.f16" => {
                        let (x, y) = (f32::from_bits(half_bits(nums[0] as u16)), f32::from_bits(half_bits(nums[1] as u16)));
                        let first = match self.get(args[0]) {
                            Val::N(35) => Some(x >= y),
                            Val::N(36) => Some(x < y),
                            _ => None,
                        };
                        if let Some(first) = first {
                            return keep(if y.is_nan() || !x.is_nan() && first { nums[0] } else { nums[1] });
                        }
                    }
                    "waveIsFirstLane" => return keep(1),
                    "waveGetLaneCount" => return keep(32),
                    "waveActiveBallot" => {
                        return Val::Parts(vec![Val::N(nums[0] & 1), Val::N(0), Val::N(0), Val::N(0)]);
                    }
                    _ => {}
                }
                m.made(inst.ty, mix(seed, h))
            }
        }
    }
}
