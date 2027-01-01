//! What programs for Vulkan do to memory: small programs of the console's instructions are translated, and the finished SPIR-V is
//! run for one lane, with every address it reads and writes noted.
//!
//! What is asked of them is the console's rule (AMD's manuals for its instructions): a load of dwords is bounded dword by dword,
//! a typed load and an atomic as a whole, an element at an offset the code fixes by its number; what is outside reads 0 and is
//! not written.

use std::collections::HashMap;

use crate::emit::half_check::reference;
use crate::emit::vulkan::{SINK, Target, ZEROS, tests::with_target};
use crate::native::{ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource};

/// The slot the programs take their descriptor from: 32 bytes on a slot's boundary.
const TABLE: u32 = 0x9000_0100;

// ---- the run ----

#[derive(Debug, Clone, Copy, PartialEq)]
enum Ptr {
    Memory(u64),
    Pushed(u32),
    Slot { set: u32, index: u32 },
    Texel { set: u32, index: u32, at: [u32; 3] },
    Given,
}

#[derive(Debug, Clone)]
enum Val {
    N(Vec<u64>),
    P(Ptr),
}

/// What a run did.
#[derive(Debug, Default, Clone, PartialEq)]
struct Done {
    /// Address and bytes of each read behind the descriptor.
    read: Vec<(u64, u64)>,
    /// Address, bytes and value of each store and atomic (of these the operand).
    written: Vec<(u64, u64, u64)>,
    /// What was done with a view: the instruction, its set, slot and texel, and what was stored.
    views: Vec<(u32, u32, u32, [u32; 3], Vec<u64>)>,
}

/// What the title's memory holds at `at`; the pages of zeros hold none.
fn held(at: u64) -> u32 {
    if (ZEROS..ZEROS + 0x2000).contains(&at) { 0 } else { (at as u32).wrapping_mul(0x9E37_79B1) | 1 }
}

/// What a texel reads as, in each channel.
fn texel(at: [u32; 3], channel: u32) -> u32 {
    (at[0].wrapping_mul(31) ^ at[1].wrapping_mul(1009)).wrapping_add(channel) | 0x100
}

fn fields(words: &[u32]) -> Vec<&[u32]> {
    let (mut all, mut at) = (Vec::new(), 5);
    while at < words.len() {
        let n = (words[at] >> 16) as usize;
        all.push(&words[at..at + n]);
        at += n;
    }
    all
}

struct Types<'a>(HashMap<u32, &'a [u32]>);

impl Types<'_> {
    /// The width of a number of type `t`, and how many a vector has.
    fn shape(&self, t: u32) -> (u32, usize) {
        let i = self.0[&t];
        match i[0] & 0xFFFF {
            20 => (1, 1),
            21 | 22 => (i[2], 1),
            23 => (self.shape(i[2]).0, i[3] as usize),
            other => panic!("the shape of type instruction {other}"),
        }
    }
}

fn mask(width: u32) -> u64 {
    if width >= 64 { u64::MAX } else { (1 << width) - 1 }
}

fn signed(x: u64, width: u32) -> i64 {
    ((x << (64 - width)) as i64) >> (64 - width)
}

/// Runs the module `words` with `pushed` and the descriptors `slots` (a dword at an address).
fn run(words: &[u32], pushed: &[u32], slots: &HashMap<u64, u32>) -> Done {
    let all = fields(words);
    let (mut types, mut vals, mut set_of) = (Types(HashMap::new()), HashMap::<u32, Val>::new(), HashMap::new());
    let (mut blocks, mut entry) = (HashMap::new(), None);
    for (n, i) in all.iter().enumerate() {
        match i[0] & 0xFFFF {
            19..=33 => drop(types.0.insert(i[1], i)),
            71 if i[2] == 34 => drop(set_of.insert(i[1], i[3])),
            248 => {
                blocks.insert(i[1], n);
                entry.get_or_insert(n);
            }
            _ => {}
        }
    }
    let mut done = Done::default();
    let in_slot = |at: u64| (u64::from(TABLE)..u64::from(TABLE) + 32).contains(&at);
    let dword = |at: u64| slots.get(&at).copied().unwrap_or_else(|| held(at));
    let bytes = |at: u64, n: u64| (0..n).fold(0u64, |x, k| x | u64::from(dword((at + k) & !3) >> (8 * ((at + k) & 3)) & 0xFF) << (8 * k));
    let (mut at, mut from, mut here, mut steps) = (0, 0, 0, 0);
    let entry = entry.expect("a block");
    loop {
        steps += 1;
        assert!(steps < 100_000, "no end");
        let i = all[at];
        let op = i[0] & 0xFFFF;
        let num = |id: u32| match &vals[&id] {
            Val::N(x) => x.clone(),
            p => panic!("{p:?} taken for a number"),
        };
        let ptr = |id: u32| match &vals[&id] {
            Val::P(p) => *p,
            n => panic!("{n:?} taken for a pointer"),
        };
        let mut next = at + 1;
        let mut made = None;
        // (Module scope lies before the entry block, whose label ends the walk over it.)
        match op {
            1 | 46 if i.len() == 3 => {
                let t = types.0[&i[1]];
                if matches!(t[0] & 0xFFFF, 20..=23) {
                    made = Some(Val::N(vec![0; types.shape(i[1]).1]));
                }
            }
            41 | 42 => made = Some(Val::N(vec![u64::from(op == 41)])),
            43 | 50 => made = Some(Val::N(vec![u64::from(i[3]) | u64::from(i.get(4).copied().unwrap_or(0)) << 32])),
            44 | 80 if matches!(types.0[&i[1]][0] & 0xFFFF, 23) => made = Some(Val::N(i[3..].iter().flat_map(|&x| num(x)).collect())),
            59 => {
                made = Some(Val::P(match i[3] {
                    0 => Ptr::Slot { set: set_of[&i[2]], index: u32::MAX },
                    9 => Ptr::Pushed(u32::MAX),
                    1 => Ptr::Given,
                    class => panic!("a variable of class {class}"),
                }));
            }
            // What needs nothing done: names, types, and what is said of values.
            1..=40 | 44 | 46 | 54 | 56 | 71 | 72 | 246 | 247 | 248 | 330 | 332 if op != 12 => {
                if op == 248 {
                    here = i[1];
                }
            }
            12 => 'glsl: {
                let (w, _) = types.shape(i[1]);
                let a: Vec<Vec<u64>> = i[5..].iter().map(|&x| num(x)).collect();
                let f = |k: usize| f32::from_bits(a[k][0] as u32);
                made = Some(Val::N(vec![match i[4] {
                    38 => a[0][0].min(a[1][0]),
                    41 => a[0][0].max(a[1][0]),
                    39 => signed(a[0][0], w).min(signed(a[1][0], w)) as u64 & mask(w),
                    42 => signed(a[0][0], w).max(signed(a[1][0], w)) as u64 & mask(w),
                    37 | 79 => u64::from(f(0).min(f(1)).to_bits()),
                    40 | 80 => u64::from(f(0).max(f(1)).to_bits()),
                    75 => u64::from(31u32.wrapping_sub((a[0][0] as u32).leading_zeros())),
                    62 => {
                        made = Some(Val::N([0, 16].map(|k| u64::from(float_of((a[0][0] >> k) as u16).to_bits())).to_vec()));
                        break 'glsl;
                    }
                    other => panic!("GLSL's function {other}"),
                }]));
            }
            61 => {
                made = Some(match ptr(i[3]) {
                    Ptr::Pushed(w) => Val::N(vec![u64::from(pushed.get(w as usize).copied().unwrap_or(0))]),
                    Ptr::Given => Val::N(vec![0; types.shape(i[1]).1]),
                    Ptr::Memory(a) => {
                        let (w, n) = types.shape(i[1]);
                        let size = u64::from(w / 8);
                        if !in_slot(a) {
                            done.read.push((a, size * n as u64));
                        }
                        Val::N((0..n as u64).map(|k| bytes(a + k * size, size)).collect())
                    }
                    view => Val::P(view),
                });
            }
            62 => {
                let Ptr::Memory(a) = ptr(i[1]) else { panic!("a store to what is no memory") };
                let w = types.shape(ty_of(&all, i[2])).0;
                for (k, x) in (0u64..).zip(num(i[2])) {
                    done.written.push((a + k * u64::from(w / 8), u64::from(w / 8), x));
                }
            }
            65 => {
                let last = num(*i.last().unwrap())[0] as u32;
                made = Some(Val::P(match ptr(i[3]) {
                    Ptr::Pushed(_) => Ptr::Pushed(last),
                    Ptr::Slot { set, .. } => Ptr::Slot { set, index: last },
                    Ptr::Memory(a) => {
                        assert_eq!(last, 0, "a member behind the first");
                        Ptr::Memory(a)
                    }
                    other => other,
                }));
            }
            60 => {
                let Ptr::Slot { set, index } = ptr(i[3]) else { panic!("a texel of what is no view") };
                made = Some(Val::P(Ptr::Texel { set, index, at: place(&num(i[4])) }));
            }
            81 => made = Some(Val::N(vec![num(i[3])[i[4] as usize]])),
            95 | 98 | 99 => {
                let k = if op == 99 { 1 } else { 3 };
                let Ptr::Slot { set, index } = ptr(i[k]) else { panic!("a texel of what is no view") };
                let to = place(&num(i[k + 1]));
                let stored = if op == 99 { num(i[3]) } else { Vec::new() };
                done.views.push((op, set, index, to, stored));
                if op != 99 {
                    made = Some(Val::N((0..4).map(|c| u64::from(texel(to, c))).collect()));
                }
            }
            120 => made = Some(Val::P(Ptr::Memory(num(i[3])[0]))),
            83 | 124 => made = Some(vals[&i[3]].clone()),
            229..=242 => {
                let w = types.shape(i[1]).0;
                let x = num(*(if op == 230 { &i[7] } else { &i[6] }))[0];
                match ptr(i[3]) {
                    Ptr::Memory(a) => {
                        done.written.push((a, u64::from(w / 8), x));
                        made = Some(Val::N(vec![bytes(a, u64::from(w / 8))]));
                    }
                    Ptr::Texel { set, index, at } => {
                        done.views.push((op, set, index, at, vec![x]));
                        made = Some(Val::N(vec![u64::from(texel(at, 0))]));
                    }
                    p => panic!("an atomic on {p:?}"),
                }
            }
            245 => {
                // (All of a block's at once.)
                let mut joined = Vec::new();
                let mut k = at;
                while all[k][0] & 0xFFFF == 245 {
                    let edge = all[k][3..].chunks(2).find(|e| e[1] == from).expect("a value for the way taken");
                    joined.push((all[k][2], vals[&edge[0]].clone()));
                    k += 1;
                }
                vals.extend(joined);
                next = k;
            }
            249 | 250 => {
                let to = match op {
                    249 => i[1],
                    _ if num(i[1])[0] & 1 != 0 => i[2],
                    _ => i[3],
                };
                (from, next) = (here, blocks[&to]);
            }
            253 => return done,
            109..=115 | 126..=200 => {
                let (w, n) = types.shape(i[1]);
                let a: Vec<Vec<u64>> = i[3..].iter().map(|&x| num(x)).collect();
                if op == 115 {
                    // (To nearest even, with small halves and NaNs kept: only where the module says so.)
                    let says = |mode: u32| all.iter().any(|m| m[0] & 0xFFFF == 16 && m[2..] == [mode, 16]);
                    assert!(w == 16 && [4459, 4461, 4462].into_iter().all(says), "a conversion whose rounding is not said");
                }
                let of = types.shape(ty_of(&all, i[if op == 169 { 4 } else { 3 }])).0;
                made = Some(Val::N((0..n).map(|k| plain(op, w, of, &a.iter().map(|x| x[k.min(x.len() - 1)]).collect::<Vec<_>>())).collect()));
            }
            other => panic!("instruction {other} is not one a run knows"),
        }
        if let Some(v) = made {
            vals.insert(i[2], v);
        }
        at = if next < entry && next + 1 == entry { entry } else { next };
    }
}

fn place(at: &[u64]) -> [u32; 3] {
    std::array::from_fn(|k| at.get(k).map_or(0, |&x| x as u32))
}

/// The type of the value `id`.
fn ty_of(all: &[&[u32]], id: u32) -> u32 {
    all.iter().find(|i| matches!(i[0] & 0xFFFF, 1 | 12 | 41..=61 | 65 | 80..=245) && i.len() > 2 && i[2] == id).expect("a value")[1]
}

/// An operation on numbers of `of` bits that gives one of `w`.
fn plain(op: u32, w: u32, of: u32, a: &[u64]) -> u64 {
    let f = |k: usize| f32::from_bits(a[k] as u32);
    let s = |k: usize| signed(a[k], of);
    let b = |x: bool| u64::from(x);
    let r = match op {
        109 => f(0) as u32 as u64,
        110 => f(0) as i32 as u32 as u64,
        111 => u64::from((s(0) as f32).to_bits()),
        112 => u64::from((a[0] as f32).to_bits()),
        113 => a[0],
        115 => u64::from(reference(a[0] as u32, false)),
        114 => s(0) as u64,
        126 => a[0].wrapping_neg(),
        127 => u64::from((-f(0)).to_bits()),
        128 => a[0].wrapping_add(a[1]),
        129 => u64::from((f(0) + f(1)).to_bits()),
        130 => a[0].wrapping_sub(a[1]),
        131 => u64::from((f(0) - f(1)).to_bits()),
        132 => a[0].wrapping_mul(a[1]),
        133 => u64::from((f(0) * f(1)).to_bits()),
        134 => a[0] / a[1],
        136 => u64::from((f(0) / f(1)).to_bits()),
        137 => a[0] % a[1],
        164 | 170 => b(a[0] == a[1]),
        165 | 171 => b(a[0] != a[1]),
        166 | 197 => a[0] | a[1],
        167 | 199 => a[0] & a[1],
        168 => b(a[0] == 0),
        169 => if a[0] & 1 != 0 { a[1] } else { a[2] },
        172 => b(a[0] > a[1]),
        173 => b(s(0) > s(1)),
        174 => b(a[0] >= a[1]),
        175 => b(s(0) >= s(1)),
        176 => b(a[0] < a[1]),
        177 => b(s(0) < s(1)),
        178 => b(a[0] <= a[1]),
        179 => b(s(0) <= s(1)),
        180 => b(f(0) == f(1)),
        184 => b(f(0) < f(1)),
        186 => b(f(0) > f(1)),
        194 | 195 | 196 if a[1] >= u64::from(of) => panic!("a shift by {}", a[1]),
        194 => a[0] >> a[1],
        195 => (s(0) >> a[1]) as u64,
        196 => a[0] << a[1],
        198 => a[0] ^ a[1],
        200 => !a[0],
        other => panic!("operation {other} is not one a run knows"),
    };
    r & mask(w)
}

// ---- the programs ----

const IDXEN: u32 = 1 << 13;
const OFFEN: u32 = 1 << 12;
const GLC: u32 = 1 << 14;

/// An access of the buffer in `s[8:11]` at `v1` (and `v2`), of `v<data>` on.
fn mubuf(op: u32, bits: u32, data: u32) -> [u32; 2] {
    [0x38 << 26 | op << 18 | bits, 0x80 << 24 | 2 << 16 | data << 8 | 1]
}

/// A typed load of it through `format`.
fn mtbuf(op: u32, format: u32, bits: u32, data: u32) -> [u32; 2] {
    [0x3A << 26 | format << 19 | op << 16 | bits, 0x80 << 24 | 2 << 16 | data << 8 | 1]
}

/// A scalar load of it to `s<to>` on, at `fixed` and what `from` has (0x7D: nothing).
fn smem(op: u32, to: u32, fixed: u32, from: u32) -> [u32; 2] {
    [0x3D << 26 | op << 18 | to << 6 | 4, from << 25 | fixed]
}

/// Where a program's descriptor comes from.
#[derive(Debug, Clone, Copy, PartialEq)]
enum From {
    /// A slot, from its first half or its second.
    Slot { second: bool },
    /// The code makes it around an address in `s[6:7]`, with these words behind.
    Code { bits: u32, words: [u32; 2] },
}

/// A program for one lane that has `s0..s3` in `v1..v4` and its descriptor in `s[8:11]` (an image's in `s[8:15]`).
struct Program {
    from: From,
    kind: ResourceType,
    stride: u32,
    image: bool,
}

const SLOT: Program = Program { from: From::Slot { second: false }, kind: ResourceType::Uav, stride: 0, image: false };

impl Program {
    fn made(&self, body: &[u32]) -> Vec<u32> {
        self.made_for(Target::RX_5000, body)
    }

    fn made_for(&self, target: Target, body: &[u32]) -> Vec<u32> {
        // s_mov_b32 s5, 0
        let mut words = vec![0xBE85_0380];
        match self.from {
            // s_load_dwordx4 (x8) s[8:11], s[4:5], 0 or 16
            From::Slot { second } => words.extend([0x3D << 26 | (2 + u32::from(self.image)) << 18 | 8 << 6 | 2, 0x7D << 25 | 16 * u32::from(second)]),
            // s_mov_b32 s8, s6; s_or_b32 s9, s7, bits (s_mov_b32 where there are none); s_mov_b32 s10 and s11, the words
            From::Code { bits, words: [a, b] } => {
                words.push(0xBE88_0306);
                if bits == 0 { words.push(0xBE89_0307) } else { words.extend([0x8809_FF07, bits]) }
                words.extend([0xBE8A_03FF, a, 0xBE8B_03FF, b]);
            }
        }
        words.extend((0..4).map(|k| 0x7E00_0200 | (k + 1) << 17 | k));
        words.extend(body);
        words.push(0xBF81_0000);
        let param = |root, sgprs, user_data, slot| RootParam { root, table_offset_dwords: 0, sgprs, base_register: 0, user_data, slot };
        let (root, user_data, slot) = match self.from {
            From::Slot { .. } => (RootType::Table, 4, 1),
            From::Code { .. } => (RootType::Descriptor, 6, 2),
        };
        let native = NativeProgram {
            stage: HwStage::Cs,
            wave64: false,
            vgprs: 16,
            layout: vec![param(RootType::Constants, 4, 0, 0), param(RootType::Table, 1, 4, 1), param(RootType::Descriptor, 2, 6, 2)],
            used: vec![UsedResource {
                kind: self.kind,
                root,
                table_offset_dwords: 0,
                lower_bound: 0,
                stride: self.stride,
                dwords: if self.image { 8 } else { 4 },
                user_data,
                slot,
            }],
            io: StageIo::Cs(ComputeIo { rsrc2: 8 << 1, threads: [1, 1, 1] }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let out = with_target(target, || {
            let p = crate::ir::build(&native.code, native.wave64, native.vgprs).unwrap();
            let st = crate::structure::structure(&p).unwrap();
            let res = crate::resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
            let io = crate::io::raise(&p, &native).unwrap();
            let c = crate::Container { digest: [0; 16], version: (0, 0), size: 0, parts: Vec::new(), raw: &[] };
            crate::emit::emit(&c, &native, &p, &st, &io, &res).unwrap().dxil
        });
        let words: Vec<u32> = out.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
        let first = words.iter().position(|&w| w == 0x0723_0203).unwrap_or_else(|| panic!("{}", String::from_utf8_lossy(&out)));
        words[first..].to_vec()
    }
}

fn ran(module: &[u32], constants: [u32; 4], buffer: &Buf) -> Done {
    let slots = (0u64..).step_by(4).zip(buffer.slot()).map(|(k, w)| (u64::from(TABLE) + k, w)).collect();
    run(module, &[constants[0], constants[1], constants[2], constants[3], TABLE, 0, buffer.base as u32, (buffer.base >> 32) as u32], &slots)
}

/// How a descriptor's word 2 counts.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Counts {
    /// `lgx_vk::desc::Descriptors::structured`: elements, bounded by their number.
    Elements,
    /// `in_bytes`: bytes, though the descriptor has a stride.
    Bytes,
}

#[derive(Debug, Clone, Copy)]
struct Buf {
    base: u64,
    stride: u32,
    elements: u32,
    counts: Counts,
}

impl Buf {
    fn good(&self) -> bool {
        (0x40_0000_0000..0x80_0000_0000).contains(&self.base) || (0x8000_0000..0x1_0000_0000).contains(&self.base)
    }
    /// The bytes the console finds in it: none where the title has no memory.
    fn bytes(&self) -> u64 {
        if self.good() { u64::from(self.elements) * u64::from(self.stride.max(1)) } else { 0 }
    }
    /// The 32 bytes of its slot, as the layer writes them (`lgx_vk::desc::with_plain`).
    fn slot(&self) -> [u32; 8] {
        let bytes = self.elements * self.stride.max(1);
        let (count, by) = match self.counts {
            Counts::Elements => (self.elements, 1),
            Counts::Bytes => (bytes, 3),
        };
        let high = (self.base >> 32) as u32;
        let first = [self.base as u32, high | self.stride << 16, count, by << 28 | 0x0001_6FAC];
        let second = if bytes == 0 { [0; 4] } else { [self.base as u32, high, bytes, 3 << 28 | 0x0001_6FAC] };
        std::array::from_fn(|k| if k < 4 { first[k] } else { second[k - 4] })
    }
    /// Dword `k` of an access at `byte`; `element`: bounded by that element's number.
    fn holds(&self, byte: u32, k: u32, element: Option<u32>) -> bool {
        match element {
            Some(i) => self.good() && i < self.elements,
            None => u64::from(byte) + u64::from(4 * k) + 4 <= self.bytes(),
        }
    }
    /// Every address `done` read is the buffer's or on the page of zeros, every one it wrote is the buffer's. A load of `n`
    /// dwords that begins within the buffer may read on behind it, which the program does not see.
    fn kept(&self, done: &Done, n: u64, what: &str) {
        let end = self.base + self.bytes();
        for &(at, size) in &done.read {
            let zeros = (ZEROS..ZEROS + 0x2000).contains(&at) && at + size <= ZEROS + 0x2000;
            // (A place outside is read at the first byte of a buffer that names memory.)
            let first = self.good() && at == self.base;
            let inside = self.good() && at >= self.base && at < end && at + size <= end + 4 * (n - 1);
            assert!(zeros || first || inside, "{what}: read {at:#x}, {size} bytes, of {:#x}..{end:#x}", self.base);
        }
        for &(at, size, _) in &done.written {
            let inside = self.good() && at >= self.base && at + size <= end;
            assert!(inside || at == SINK, "{what}: wrote {at:#x}, {size} bytes, of {:#x}..{end:#x}", self.base);
        }
    }
}

/// Buffers in both parts of the title's memory, at their ends, empty, and where it has none; in both ways to count.
fn buffers() -> Vec<Buf> {
    let all = [
        (0x41_2345_6700u64, 0u32, 64u32), (0x8000_0100, 0, 64), (0x7F_0000_0000, 16, 4), (0x41_0000_0000, 12, 5), (0x41_0000_0000, 0, 8), (0x41_0000_0000, 4, 0),
        (0x40_0000_0000, 32, 3), (0xFFFF_0000, 16, 4), (0x41_0000_0000, 24, 10),
        (0x7000_0000, 0, 64), (0x90_0000_0000, 16, 4), (0x7FFF_FFFF, 0, 64), (0x3F_FFFF_FF00, 0, 64), (0x80_0000_0000, 16, 4), (0x1_0000_0000, 0, 64), (0, 0, 64), (0, 0, 0),
    ];
    all.iter()
        .flat_map(|&(base, stride, elements)| [Counts::Elements, Counts::Bytes].map(|counts| Buf { base, stride, elements, counts }))
        .collect()
}

const NEAR: [u32; 16] = [0, 4, 8, 12, 16, 20, 48, 52, 56, 60, 64, 236, 240, 1000, 0xFFFF_FFF0, 0xFFFF_FFFC];
const PLACES: [u32; 13] = [0, 1, 2, 3, 4, 5, 6, 9, 10, 63, 64, 0x0FFF_FFFF, 0xFFFF_FFFF];

/// A program that loads to `v5` on and stores each of the `n` dwords at a group's own place: to the sink of the run, which is the
/// buffer's first dword, one program for each.
fn loads(program: &Program, load: [u32; 2], n: u32) -> Vec<Vec<u32>> {
    (0..n).map(|k| program.made(&[&load[..], &mubuf(0x1C, 0, 5 + k)[..]].concat())).collect()
}

/// What a program of [`loads`] shows of its dword (`None`: the buffer has no first dword to show it in).
fn shown(done: &Done, b: &Buf) -> Option<u32> {
    if b.bytes() < 4 {
        assert!(done.written.is_empty(), "{b:?}: {:x?}", done.written);
        return None;
    }
    let [(at, 4, x)] = done.written[..] else { panic!("{b:?}: {:x?}", done.written) };
    assert_eq!(at, b.base);
    Some(x as u32)
}

/// Loads of bytes and dwords by element, by offset and by both, from slots that count elements and slots that count bytes, and from
/// the plain second half of a slot: each dword is the buffer's where the buffer has it, and 0 elsewhere.
#[test]
fn loads_end_where_the_buffer_does() {
    // The instruction, its dwords (0: a byte), how it is addressed, the offset in the code.
    let kinds = [
        (0xC, 1, IDXEN, 4), (0xC, 1, OFFEN, 0), (0xD, 2, OFFEN, 0), (0xF, 3, OFFEN, 4), (0xE, 4, OFFEN, 0), (0xE, 4, IDXEN, 0), (0xC, 1, IDXEN | OFFEN, 0),
        (0xE, 4, IDXEN | OFFEN, 0), (0x8, 0, OFFEN, 0), (0xC, 1, 0, 60), (0xE, 4, 0, 56),
    ];
    let mut cases = 0;
    for (op, count, how, fixed) in kinds {
        for known in [0, 12, 16, 24, 32] {
            for second in [false, true] {
                let program = Program { from: From::Slot { second }, stride: known, ..SLOT };
                let modules = loads(&program, mubuf(op, how | fixed, 5), count.max(1));
                // (A list that names a stride is of buffers that have it. The second half has none: an element's number
                // says nothing of it without the list.)
                for b in buffers().iter().filter(|b| if known == 0 { !second || how & IDXEN == 0 } else { b.stride == known }) {
                    for &x in if how & IDXEN != 0 { &PLACES[..] } else if how == OFFEN { &NEAR[..] } else { &NEAR[..1] } {
                        for &y in if how == IDXEN | OFFEN { &NEAR[..6] } else { &NEAR[..1] } {
                            let index = if how & IDXEN != 0 { x } else { 0 };
                            let off = if how == OFFEN { x } else if how & OFFEN != 0 { y } else { 0 };
                            let byte = index.wrapping_mul(b.stride).wrapping_add(off).wrapping_add(fixed);
                            // (A fixed offset past the element is no access to it.)
                            let element = (how == IDXEN && fixed + 4 * count <= known).then_some(x);
                            for (k, m) in (0..).zip(&modules) {
                                let what = format!("{b:x?} (known stride {known}, second half {second}), load {op:#x} {how:#x} at {x:#x}, {y:#x}, dword {k}");
                                let done = ran(m, [x, y, 0, 0], b);
                                b.kept(&done, u64::from(count.max(1)), &what);
                                let at = b.base.wrapping_add(u64::from(byte.wrapping_add(4 * k)));
                                let want = match count {
                                    0 if u64::from(byte) < b.bytes() => held(at & !3) >> (8 * (at & 3)) & 0xFF,
                                    0 => 0,
                                    _ if b.holds(byte, k, element) => held(at),
                                    _ => 0,
                                };
                                if let Some(got) = shown(&done, b) {
                                    assert_eq!(got, want, "{what}");
                                }
                                cases += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(cases > 10_000, "{cases}");
}

/// A slot whose first half counts bytes though it has a stride holds no more elements than one that counts elements.
#[test]
fn a_stride_does_not_make_bytes_more() {
    let b = Buf { base: 0x41_0000_0000, stride: 24, elements: 10, counts: Counts::Bytes };
    assert_eq!(b.slot()[2], 240);
    for stride in [0, 24] {
        let m = &loads(&Program { stride, ..SLOT }, mubuf(0xC, IDXEN, 5), 1)[0];
        for i in 0..300 {
            let want = if i < 10 { held(b.base + 24 * u64::from(i)) } else { 0 };
            assert_eq!(shown(&ran(m, [i, 0, 0, 0], &b), &b), Some(want), "element {i} (known stride {stride})");
        }
    }
}

/// Scalar loads from a buffer: each dword by itself, at an offset in the code and at one in a register; a constant buffer's too.
#[test]
fn scalar_loads_end_where_the_buffer_does() {
    for (op, n) in [(8, 1), (9, 2), (10, 4), (11, 8)] {
        for (fixed, from) in [(0, 0x7D), (20, 0x7D), (56, 0x7D), (240, 0x7D), (248, 0x7D), (0, 0), (8, 0)] {
            for (kind, known) in [(ResourceType::Srv, 0), (ResourceType::Srv, 12), (ResourceType::Srv, 32), (ResourceType::Cbv, 0)] {
                let constants = kind == ResourceType::Cbv;
                // v_mov_b32 v5, s<16 + k>, and its store.
                let program = Program { kind, stride: known, ..SLOT };
                let modules: Vec<_> = (0..n)
                    .map(|k| program.made(&[&smem(op, 16, fixed, from)[..], &[0x7E0A_0200 | (16 + k)], &mubuf(0x1C, 0, 5)[..]].concat()))
                    .collect();
                // (The length of a constant buffer is a multiple of 256, and rows are read from their start.)
                let mut all = buffers();
                if constants {
                    all = [(0x41_0000_0100, 16), (0x8000_1000, 32), (0x7000_0000, 16), (0, 0)]
                        .iter()
                        .flat_map(|&(base, elements)| [Counts::Elements, Counts::Bytes].map(|counts| Buf { base, stride: 16, elements, counts }))
                        .collect();
                }
                for b in all.iter().filter(|b| known == 0 || b.stride == known) {
                    for &x in if from == 0 { &NEAR[..] } else { &NEAR[..1] } {
                        let byte = if from == 0 { x & !3 } else { 0 }.wrapping_add(fixed);
                        if constants && from == 0 && byte % 16 != 0 {
                            continue;
                        }
                        for (k, m) in (0..).zip(&modules) {
                            let what = format!("{b:x?} ({kind:?}, known stride {known}), scalar load {op} at {x:#x} + {fixed}, dword {k}");
                            let done = ran(m, [x, 0, 0, 0], b);
                            b.kept(&done, 4, &what);
                            let want = if b.holds(byte, k, None) { held(b.base + u64::from(byte) + u64::from(4 * k)) } else { 0 };
                            if let Some(got) = shown(&done, b) {
                                assert_eq!(got, want, "{what}");
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Descriptors the code makes around an address: word 2 by each kind of bounds, and sizes far past the title's memory.
#[test]
fn a_wrong_size_does_not_leave_the_titles_memory() {
    let m = |bits, words| loads(&Program { from: From::Code { bits, words }, kind: ResourceType::Srv, ..SLOT }, mubuf(0xC, OFFEN, 5), 1).remove(0);
    for base in [0x7F_FFFF_F000u64, 0xFFFF_F000, 0x41_0000_0000, 0x7000_0000] {
        let b = Buf { base, stride: 0, elements: 0x1000, counts: Counts::Bytes };
        let near_end = base & 0xFFFF_FFFF == 0xFFFF_F000;
        // Stride, word 2, how it is bounded; the bytes that makes.
        for (stride, count, by, bytes) in [
            (0u32, u32::MAX, 3u32, u64::from(u32::MAX)), (16, u32::MAX, 1, u64::from(u32::MAX)), (16, 0x1000_0001, 1, u64::from(u32::MAX)), (16, 4, 1, 64), (16, 64, 3, 64),
            (16, 4, 0, 64), (0, 64, 1, 64), (16, 1, 2, u64::from(u32::MAX)), (16, 0, 2, 0), (0, 0, 3, 0),
        ] {
            let module = m(stride << 16, [count, by << 28 | 0x0001_6FAC]);
            let bytes = if !b.good() { 0 } else if near_end { bytes.min(0x1000) } else { bytes };
            for x in [0u32, 60, 64, 0xFFC, 0x1000, 0x10_0000, 0x7FFF_FFF0, 0xFFFF_FFF0] {
                let done = ran(&module, [x, 0, 0, 0], &b);
                let inside = u64::from(x) + 4 <= bytes;
                let what = format!("{base:#x}, {count:#x} of {stride} bounded by {by}, at {x:#x}");
                let end = if base < 1 << 32 { 1 << 32 } else { 0x80_0000_0000 };
                for &(at, n) in &done.read {
                    assert!((ZEROS..ZEROS + 0x2000).contains(&at) || b.good() && at >= base && at + n <= end, "{what}: read {at:#x}");
                }
                match done.written[..] {
                    [] => assert!(bytes < 4, "{what}"),
                    [(at, 4, got)] => {
                        assert_eq!((at, got as u32), (base, if inside { held(base + u64::from(x)) } else { 0 }), "{what}");
                    }
                    ref w => panic!("{what}: {w:x?}"),
                }
            }
        }
    }
}

/// Stores: each dword the buffer holds, at the title's address, and nothing else.
#[test]
fn stores_end_where_the_buffer_does() {
    for (op, count, size) in [(0x1C, 1, 4), (0x1D, 2, 4), (0x1F, 3, 4), (0x1E, 4, 4), (0x18, 1, 1), (0x1A, 1, 2)] {
        for (how, known) in [(OFFEN, 0), (IDXEN, 0), (IDXEN, 12), (IDXEN, 16)] {
            // (The values: s1, s2, s3 from v2 on; the fourth is what v5 is given, s0.)
            let body = [&[0x7E0A_0200][..], &mubuf(op, how, 2)[..]].concat();
            let m = Program { stride: known, ..SLOT }.made(&body);
            for b in buffers().iter().filter(|b| known == 0 || b.stride == known) {
                for &x in if how == OFFEN { &NEAR[..] } else { &PLACES[..] } {
                    let byte = if how == OFFEN { x } else { x.wrapping_mul(b.stride) };
                    let element = (how == IDXEN && 4 * count <= known).then_some(x);
                    let what = format!("{b:x?} (known stride {known}), store {op:#x} {how:#x} at {x:#x}");
                    let values = [0xA1B2_C3D4, 0x1111_2222, 0x3333_4444, x];
                    let done = ran(&m, [x, values[0], values[1], values[2]], b);
                    b.kept(&done, 1, &what);
                    let held = |k: u32| if size < 4 { u64::from(byte) < b.bytes() } else { b.holds(byte, k, element) };
                    let want: Vec<_> = (0..count)
                        .filter(|&k| held(k))
                        .map(|k| (b.base + u64::from(byte) + u64::from(4 * k), size, u64::from(values[k as usize]) & mask(8 * size as u32)))
                        .collect();
                    assert_eq!(done.written, want, "{what}");
                }
            }
        }
    }
}

/// Atomics go as a whole, where the buffer has the dword; a lane outside gets 0 back and changes nothing.
#[test]
fn atomics_end_where_the_buffer_does() {
    // The console's number, SPIR-V's, and what goes into it of v2 (s1).
    let all = [
        (0x30, 229), (0x31, 230), (0x32, 234), (0x33, 234), (0x35, 236), (0x36, 237), (0x37, 238), (0x38, 239), (0x39, 240), (0x3A, 241), (0x3B, 242),
    ];
    for (op, spirv) in all {
        let m = SLOT.made(&[&mubuf(op, OFFEN | GLC, 2)[..], &mubuf(0x1C, 0, 2)[..]].concat());
        assert!(fields(&m).iter().any(|i| i[0] & 0xFFFF == spirv), "atomic {op:#x}");
        for b in buffers() {
            for x in NEAR {
                let what = format!("{b:x?}, atomic {op:#x} at {x:#x}");
                let done = ran(&m, [x, 77, 99, 0], &b);
                b.kept(&done, 1, &what);
                if b.bytes() < 4 {
                    assert!(done.written.is_empty(), "{what}");
                    continue;
                }
                let inside = b.holds(x, 0, None);
                let given = if op == 0x33 { 77u32.wrapping_neg() } else { 77 };
                let mut want = Vec::new();
                if inside {
                    want.push((b.base + u64::from(x), 4, u64::from(given)));
                }
                want.push((b.base, 4, if inside { u64::from(held(b.base + u64::from(x))) } else { 0 }));
                assert_eq!(done.written, want, "{what}");
            }
        }
    }
}

/// Typed loads through a format in the code: a whole element or nothing, every number the console's, 1 for an alpha there is not.
#[test]
fn typed_loads_give_the_consoles_numbers() {
    let norm = |x: u32, bits: u32| (f64::from(x) / f64::from((1u32 << bits) - 1)) as f32;
    let snorm = |x: u32, bits: u32| (f64::from(signed(u64::from(x), bits) as i32) / f64::from((1u32 << (bits - 1)) - 1)).max(-1.0) as f32;
    let one = 1.0f32.to_bits();
    // Formats by their numbers (`super::super::buffer_format`): bytes, channels, and the channels of an element's first dword.
    type Of = Box<dyn Fn(u32, u32) -> [u32; 4]>;
    let kinds: Vec<(u32, u32, Of)> = vec![
        // 8_8_8_8 unorm, snorm, uint; 16_16 unorm, snorm, uint; 10_10_10_2 unorm; 32_32 float; 32_32_32 float; 8 unorm; 16 uint.
        (56, 4, Box::new(move |a, _| std::array::from_fn(|k| norm(a >> (8 * k) & 0xFF, 8).to_bits()))),
        (57, 4, Box::new(move |a, _| std::array::from_fn(|k| snorm(a >> (8 * k) & 0xFF, 8).to_bits()))),
        (60, 4, Box::new(|a, _| std::array::from_fn(|k| a >> (8 * k) & 0xFF))),
        (23, 4, Box::new(move |a, _| [norm(a & 0xFFFF, 16).to_bits(), norm(a >> 16, 16).to_bits(), 0, one])),
        (24, 4, Box::new(move |a, _| [snorm(a & 0xFFFF, 16).to_bits(), snorm(a >> 16, 16).to_bits(), 0, one])),
        (27, 4, Box::new(|a, _| [a & 0xFFFF, a >> 16, 0, 1])),
        (50, 4, Box::new(move |a, _| [norm(a & 0x3FF, 10), norm(a >> 10 & 0x3FF, 10), norm(a >> 20 & 0x3FF, 10), norm(a >> 30, 2)].map(f32::to_bits))),
        (64, 8, Box::new(move |a, b| [a, b, 0, one])),
        (1, 1, Box::new(move |a, _| [norm(a & 0xFF, 8).to_bits(), 0, 0, one])),
        (11, 2, Box::new(|a, _| [a & 0xFFFF, 0, 0, 1])),
    ];
    for (format, size, of) in kinds {
        let modules: Vec<_> = (0..4).map(|k| SLOT.made(&[&mtbuf(3, format, OFFEN, 5)[..], &mubuf(0x1C, 0, 5 + k)[..]].concat())).collect();
        for b in buffers() {
            for x in NEAR {
                let inside = u64::from(x) + u64::from(size) <= b.bytes();
                let (a, next) = if inside { (held(b.base + u64::from(x)), held(b.base + u64::from(x) + 4)) } else { (0, 0) };
                let want = of(a, next);
                for (k, m) in modules.iter().enumerate() {
                    let what = format!("{b:x?}, format {format} at {x:#x}, channel {k}");
                    let done = ran(m, [x, 0, 0, 0], &b);
                    b.kept(&done, 1, &what);
                    if let Some(got) = shown(&done, &b) {
                        assert_eq!(got, want[k], "{what}: {} for {}", f32::from_bits(got), f32::from_bits(want[k]));
                    }
                }
            }
        }
    }
}

/// Typed buffers and images go through the view in their own slot, at the element or texel the code says: the card bounds them by the
/// console's own descriptor.
#[test]
fn views_go_by_their_slots() {
    const AT: u32 = (TABLE & 0x7FFF_FFFF) / 32;
    let b = Buf { base: 0x41_0000_0000, stride: 16, elements: 4, counts: Counts::Elements };
    // buffer_load_format_x and buffer_store_format_xyzw, from either half of a slot.
    for second in [false, true] {
        let program = Program { from: From::Slot { second }, ..SLOT };
        for x in PLACES {
            let done = ran(&program.made(&mubuf(7, IDXEN, 2)), [x, 2, 3, 4], &b);
            assert_eq!(done.views.iter().map(|v| (v.0, v.1, v.2, v.3[0])).collect::<Vec<_>>(), [(99, u32::from(second), AT, x)]);
            assert!(done.written.is_empty());
            let load = [&mubuf(0, IDXEN, 5)[..], &mubuf(7, IDXEN, 5)[..]].concat();
            let done = ran(&program.made(&load), [x, 0, 0, 0], &b);
            let (first, last) = (&done.views[0], done.views.last().unwrap());
            assert_eq!((first.1, first.2, first.3[0]), (u32::from(second), AT, x));
            assert!(matches!(first.0, 95 | 98) && last.4[0] == u64::from(texel([x, 0, 0], 0)), "{done:?}");
        }
    }
    // image_load v[5:8] and image_store of them, 2D; image_atomic_add of v5.
    let mimg = |op: u32, mask: u32, data: u32| [0x3C << 26 | op << 18 | mask << 8 | 1 << 3 | 1 << 12, 2 << 16 | data << 8 | 1];
    let image = Program { image: true, ..SLOT };
    let done = ran(&image.made(&[&mimg(0, 15, 5)[..], &mimg(8, 15, 5)[..]].concat()), [7, 9, 0, 0], &b);
    let (first, last) = (&done.views[0], done.views.last().unwrap());
    assert_eq!((first.1, first.2, first.3), (0, AT, [7, 9, 0]));
    assert_eq!((last.0, last.2, last.3), (99, AT, [7, 9, 0]));
    assert_eq!(last.4, (0..4).map(|c| u64::from(texel([7, 9, 0], c))).collect::<Vec<_>>());
    let done = ran(&image.made(&mimg(0x11, 1, 3)), [7, 9, 5, 0], &b);
    assert_eq!(done.views, [(234, 0, AT, [7, 9, 0], vec![5])]);
}

/// The float a half stands for.
fn float_of(h: u16) -> f32 {
    let (sign, e, m) = (if h >> 15 != 0 { -1.0 } else { 1.0 }, i32::from(h >> 10 & 31), f32::from(h & 0x3FF));
    match e {
        0 => sign * m * 2f32.powi(-24),
        31 if m != 0.0 => f32::from_bits(u32::from(h) << 16 | 0x7F80_0000 | u32::from(h & 0x3FF) << 13),
        31 => sign * f32::INFINITY,
        _ => sign * (1.0 + m / 1024.0) * 2f32.powi(e - 15),
    }
}

/// Halves of floats are the console's to the bit, to nearest even and toward zero, on the bits and by the card's conversion.
#[test]
fn halves_are_the_consoles() {
    // v_cvt_f16_f32 v5, v1; v_cvt_pkrtz_f16_f32 v6, v1, v2; buffer_store_dwordx2 v[5:6]
    let store = mubuf(0x1D, 0, 5);
    let body = [0x7E00_0000 | 5 << 17 | 0x0A << 9 | 0x101, 0x2F << 25 | 6 << 17 | 2 << 9 | 0x101, store[0], store[1]];
    let by_card = Target { keep_nans: 3, keep_denormals: 1, flush_denormals: 2, to_nearest: 1, ..Target::RX_5000 };
    let (long, short) = (SLOT.made(&body), SLOT.made_for(by_card, &body));
    let converts = |words: &[u32]| fields(words).iter().filter(|i| i[0] & 0xFFFF == 115).count();
    assert_eq!((converts(&long), converts(&short)), (0, 3));
    assert!(short.len() + 200 < long.len(), "{} and {} words", short.len(), long.len());
    let b = Buf { base: 0x41_0000_0000, stride: 16, elements: 4, counts: Counts::Elements };
    for e in [0, 1, 50, 254, 255].into_iter().chain(98..146) {
        for m in [0, 1, 0xFFF, 0x1000, 0x1001, 0x1FFF, 0x2000, 0x2FFF, 0x3000, 0x3001, 0x40_0000, 0x40_0001, 0x55_5555, 0x7F_EFFF, 0x7F_F000, 0x7F_FFFF] {
            let x: u32 = e << 23 | m;
            let y = x | 1 << 31;
            for words in [&long, &short] {
                for (x, y) in [(x, y), (y, x)] {
                    let done = ran(words, [x, y, 0, 0], &b);
                    let mut got = [0u32; 2];
                    for &(at, size, v) in &done.written {
                        assert_eq!(size, 4);
                        got[((at - b.base) / 4) as usize] = v as u32;
                    }
                    let want = [u32::from(reference(x, false)), u32::from(reference(x, true)) | u32::from(reference(y, true)) << 16];
                    assert_eq!([got[0] & 0xFFFF, got[1]], want, "{x:#x}, {y:#x}");
                }
            }
        }
    }
}
