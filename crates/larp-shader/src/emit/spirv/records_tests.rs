//! The programs of `records.rs` and `rect.rs`, run as they are written: word by word, over made-up memory.

use std::collections::HashMap;
use std::io::Write as _;
use std::process::{Command, Stdio};

use super::*;
use crate::dxbc::Container;


/// What the validator has against a module; `Err`: there is no validator.
fn faults(words: &[u32]) -> Result<Option<String>, ()> {
    let sdk = std::env::var_os("VULKAN_SDK").map(|d| std::path::PathBuf::from(d).join("Bin/spirv-val.exe"));
    let tool = sdk.filter(|p| p.exists()).unwrap_or_else(|| "spirv-val".into());
    let run = Command::new(tool).args(["--target-env", "vulkan1.3", "-"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let mut run = run.map_err(|_| ())?;
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let _ = run.stdin.take().unwrap().write_all(&bytes);
    let out = run.wait_with_output().unwrap();
    Ok((!out.status.success()).then(|| String::from_utf8_lossy(&[out.stderr, out.stdout].concat()).trim().to_owned()))
}

fn valid(words: &[u32]) {
    match faults(words) {
        Ok(None) => {}
        Ok(Some(f)) => panic!("{f}"),
        Err(()) => eprintln!("no spirv-val on this PC (Vulkan SDK): not validated"),
    }
}

/// A value: a scalar's bits, or its parts.
#[derive(Debug, Clone, PartialEq)]
enum Val {
    U(u64),
    All(Vec<Val>),
    /// A variable and the way into it.
    Var(u32, Vec<u64>),
    /// The title's memory.
    At(u64),
}

impl Val {
    fn u(&self) -> u64 {
        match self {
            Val::U(u) => *u,
            v => panic!("no scalar: {v:?}"),
        }
    }

    fn f(&self) -> f32 {
        f32::from_bits(self.u() as u32)
    }

    fn part(&mut self, way: &[u64]) -> &mut Val {
        way.iter().fold(self, |v, &k| match v {
            Val::All(all) => &mut all[k as usize],
            v => panic!("no parts: {v:?}"),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum Name {
    BuiltIn(u32),
    /// Location, component.
    At(u32, u32),
}

/// What a run gave: each output at each vertex emitted (or at the end), and where strips ended.
#[derive(Default)]
struct Ran {
    vertices: Vec<HashMap<Name, Val>>,
    strips: Vec<usize>,
}

struct Machine<'a> {
    push: &'a [u32],
    memory: &'a mut HashMap<u64, u32>,
    given: HashMap<Name, Val>,
}

fn half(bits: u64) -> f32 {
    let (sign, e, m) = (bits >> 15 & 1, (bits >> 10 & 31) as i32, (bits & 1023) as f32);
    let v = if e == 0 { m / 1024.0 * 2f32.powi(-14) } else { (1.0 + m / 1024.0) * 2f32.powi(e - 15) };
    if sign != 0 { -v } else { v }
}

/// The half that stands for `x`, which one does.
fn narrowed(x: f32) -> u32 {
    (0..0x1_0000).find(|&h| half(h).to_bits() == x.to_bits() && h & 0x7C00 != 0x7C00).expect("a value halves have") as u32
}

impl Machine<'_> {
    fn load(&self, at: u64) -> u64 {
        assert_eq!(at % 4, 0);
        u64::from(*self.memory.get(&at).unwrap_or_else(|| panic!("nothing was written at {at:#x}")))
    }

    fn run(&mut self, words: &[u32]) -> Ran {
        let mut all: Vec<&[u32]> = Vec::new();
        let mut at = 5;
        while at < words.len() {
            let n = (words[at] >> 16) as usize;
            all.push(&words[at..at + n]);
            at += n;
        }
        let code = |i: &[u32]| i[0] & 0xFFFF;
        let types: HashMap<u32, &[u32]> = all.iter().filter(|i| matches!(code(i), 19..=33)).map(|i| (i[1], *i)).collect();
        let mut marks: HashMap<u32, Name> = HashMap::new();
        for i in all.iter().filter(|i| code(i) == 71) {
            match (i[2], marks.get(&i[1]).copied()) {
                (11, _) => drop(marks.insert(i[1], Name::BuiltIn(i[3]))),
                (30, Some(Name::At(_, c))) => drop(marks.insert(i[1], Name::At(i[3], c))),
                (30, _) => drop(marks.insert(i[1], Name::At(i[3], 0))),
                (31, Some(Name::At(l, _))) => drop(marks.insert(i[1], Name::At(l, i[3]))),
                (31, _) => drop(marks.insert(i[1], Name::At(0, i[3]))),
                _ => {}
            }
        }
        let labels: HashMap<u32, usize> = all.iter().enumerate().filter(|(_, i)| code(i) == 248).map(|(k, i)| (i[1], k)).collect();
        fn empty(types: &HashMap<u32, &[u32]>, v: &HashMap<u32, Val>, ty: u32) -> Val {
            let t = types[&ty];
            match t[0] & 0xFFFF {
                23 => Val::All(vec![empty(types, v, t[2]); t[3] as usize]),
                28 => Val::All(vec![empty(types, v, t[2]); v[&t[3]].u() as usize]),
                30 => Val::All(t[2..].iter().map(|&m| empty(types, v, m)).collect()),
                _ => Val::U(0xDEAD_BEEF),
            }
        }
        let width = |ty: u32| if code(types[&ty]) == 20 { 1 } else { types[&ty][2] };
        let cut = |ty: u32, x: u64| match width(ty) {
            64 => x,
            n => x & ((1 << n) - 1),
        };
        let (mut v, mut vars) = (HashMap::<u32, Val>::new(), HashMap::<u32, Val>::new());
        let (mut ran, mut pc, mut from, mut here) = (Ran::default(), 0, 0, 0);
        let mut told: Vec<u32> = Vec::new();
        loop {
            let i = all[pc];
            pc += 1;
            let f = |b: bool| Val::U(u64::from(b));
            let float = |x: f32| Val::U(u64::from(x.to_bits()));
            let value = match code(i) {
                17 | 10 | 11 | 14..=16 | 19..=33 | 3..=7 | 71 | 72 | 54..=56 | 246 | 247 | 224 | 225 => continue,
                1 => empty(&types, &v, i[1]),
                41 => f(true),
                42 => f(false),
                43 => Val::U(i[3..].iter().rev().fold(0, |x, &w| x << 32 | u64::from(w))),
                44 | 80 => Val::All(i[3..].iter().map(|k| v[k].clone()).collect()),
                46 => match empty(&types, &v, i[1]) {
                    Val::All(all) => Val::All(vec![Val::U(0); all.len()]),
                    _ => Val::U(0),
                },
                59 => {
                    let ty = types[&i[1]][3];
                    let was = match marks.get(&i[2]).and_then(|n| self.given.get(n)) {
                        Some(given) => given.clone(),
                        // (Push constants: a structure of an array.)
                        None if i[3] == 9 => Val::All(vec![Val::All(self.push.iter().map(|&w| Val::U(w.into())).collect())]),
                        None => i.get(4).map_or_else(|| empty(&types, &v, ty), |first| v[first].clone()),
                    };
                    if i[3] == 1 {
                        assert!(self.given.contains_key(&marks[&i[2]]), "an input nobody gives: {:?}", marks[&i[2]]);
                    }
                    if i[3] == 3 {
                        told.push(i[2]);
                    }
                    vars.insert(i[2], was);
                    Val::Var(i[2], Vec::new())
                }
                61 => match v[&i[3]].clone() {
                    Val::Var(x, way) => vars.get_mut(&x).unwrap().part(&way).clone(),
                    Val::At(at) => {
                        let t = types[&i[1]];
                        if code(t) == 23 { Val::All((0..u64::from(t[3])).map(|k| Val::U(self.load(at + 4 * k))).collect()) } else { Val::U(self.load(at)) }
                    }
                    p => panic!("a load from {p:?}"),
                },
                62 => {
                    match (v[&i[1]].clone(), v[&i[2]].clone()) {
                        (Val::Var(x, way), what) => *vars.get_mut(&x).unwrap().part(&way) = what,
                        (Val::At(at), Val::All(parts)) => parts.iter().zip(0..).for_each(|(p, k)| { self.memory.insert(at + 4 * k, p.u() as u32); }),
                        (Val::At(at), one) => { self.memory.insert(at, one.u() as u32); },
                        (p, _) => panic!("a store to {p:?}"),
                    }
                    continue;
                }
                65 => match v[&i[3]].clone() {
                    Val::Var(x, mut way) => {
                        way.extend(i[4..].iter().map(|k| v[k].u()));
                        Val::Var(x, way)
                    }
                    // (Of a block of one member, maybe an array of dwords.)
                    Val::At(at) => Val::At(at + i[5..].iter().map(|k| 4 * v[k].u()).sum::<u64>()),
                    p => panic!("a way into {p:?}"),
                },
                81 => {
                    let way: Vec<u64> = i[4..].iter().map(|&k| k.into()).collect();
                    v[&i[3]].clone().part(&way).clone()
                }
                83 => v[&i[3]].clone(),
                113 | 124 => Val::U(v[&i[3]].u()),
                114 => Val::U(cut(i[1], v[&i[3]].u() as u32 as i32 as i64 as u64)),
                109 => Val::U(u64::from(v[&i[3]].f() as u32)),
                112 => float(v[&i[3]].u() as f32),
                120 => Val::At(v[&i[3]].u()),
                12 => {
                    let a: Vec<Val> = i[5..].iter().map(|k| v[k].clone()).collect();
                    match i[4] {
                        58 => {
                            let Val::All(two) = &a[0] else { panic!("no pair") };
                            Val::U((narrowed(two[0].f()) | narrowed(two[1].f()) << 16).into())
                        }
                        62 => Val::All(vec![float(half(a[0].u() & 0xFFFF)), float(half(a[0].u() >> 16 & 0xFFFF))]),
                        38 => Val::U(a[0].u().min(a[1].u())),
                        41 => Val::U(a[0].u().max(a[1].u())),
                        n => panic!("function {n} is not known here"),
                    }
                }
                127 => float(-v[&i[3]].f()),
                126 => Val::U(cut(i[1], v[&i[3]].u().wrapping_neg())),
                200 => Val::U(cut(i[1], !v[&i[3]].u())),
                205 => Val::U(v[&i[3]].u().count_ones().into()),
                168 => f(v[&i[3]].u() == 0),
                169 => v[&i[if v[&i[3]].u() != 0 { 4 } else { 5 }]].clone(),
                op @ (128..=137 | 164..=167 | 170..=191 | 194..=199) => {
                    let (x, y) = (&v[&i[3]], &v[&i[4]]);
                    let (a, b) = (x.u(), y.u());
                    let (sa, sb) = (a as u32 as i32, b as u32 as i32);
                    match op {
                        128 => Val::U(cut(i[1], a.wrapping_add(b))),
                        129 => float(x.f() + y.f()),
                        130 => Val::U(cut(i[1], a.wrapping_sub(b))),
                        131 => float(x.f() - y.f()),
                        132 => Val::U(cut(i[1], a.wrapping_mul(b))),
                        133 => float(x.f() * y.f()),
                        134 => Val::U(a / b),
                        137 => Val::U(a % b),
                        164 | 170 => f(a == b),
                        165 | 171 => f(a != b),
                        166 | 197 => Val::U(a | b),
                        167 | 199 => Val::U(a & b),
                        172 => f(a > b),
                        173 => f(sa > sb),
                        174 => f(a >= b),
                        175 => f(sa >= sb),
                        176 => f(a < b),
                        177 => f(sa < sb),
                        178 => f(a <= b),
                        179 => f(sa <= sb),
                        180 => f(x.f() == y.f()),
                        186 => f(x.f() > y.f()),
                        194 => Val::U(a >> b),
                        195 => Val::U(cut(i[1], (sa >> b) as u32 as u64)),
                        196 => Val::U(cut(i[1], a << b)),
                        198 => Val::U(a ^ b),
                        op => panic!("operation {op} is not known here"),
                    }
                }
                // One lane is a wave of its own: what it says for all is its own, and it is the first.
                333 => f(true),
                337 | 338 => v[&i[4]].clone(),
                // (Scope and whether over the whole wave come first.)
                349..=364 => {
                    assert_eq!(i[4], 0);
                    v[&i[5]].clone()
                }
                339 => Val::All(vec![Val::U(v[&i[4]].u() << self.given[&Name::BuiltIn(LANE)].u()), Val::U(0), Val::U(0), Val::U(0)]),
                239 => {
                    let Val::At(at) = v[&i[3]] else { panic!("an atomic elsewhere") };
                    let was = self.load(at);
                    self.memory.insert(at, was.max(v[&i[6]].u()) as u32);
                    Val::U(was)
                }
                245 => i[3..].chunks_exact(2).find(|c| c[1] == from).map(|c| v[&c[0]].clone()).expect("a way in"),
                218 => {
                    ran.vertices.push(told.iter().map(|x| (marks[x], vars[x].clone())).collect());
                    continue;
                }
                219 => {
                    ran.strips.push(ran.vertices.len());
                    continue;
                }
                248 => {
                    here = i[1];
                    continue;
                }
                249 | 250 => {
                    from = here;
                    let to = if code(i) == 249 || v[&i[1]].u() != 0 { i[if code(i) == 249 { 1 } else { 2 }] } else { i[3] };
                    pc = labels[&to];
                    continue;
                }
                253 => break,
                op => panic!("operation {op} is not known here"),
            };
            v.insert(i[2], value);
        }
        if ran.vertices.is_empty() {
            ran.vertices.push(told.iter().map(|x| (marks[x], vars[x].clone())).collect());
        }
        ran
    }
}

fn element(name: &str, kind: u8, row: u32, col: u8, cols: u8) -> SigElement {
    SigElement { name: name.into(), index: 0, kind, comp: 9, interp: 2, row: Some(row), col, cols, usage: 15, half: false }
}

const HALF: u64 = 0x12_3456_0000;

/// Three vertices of each of the `prims` primitives of `groups`, drawn.
fn drawn(words: &[u32], memory: &mut HashMap<u64, u32>, groups: std::ops::Range<u32>, prims: u32) -> Vec<HashMap<Name, Val>> {
    let push = [HALF as u32, (HALF >> 32) as u32];
    let mut out = Vec::new();
    for (group, vertex) in groups.flat_map(|g| (0..3 * prims).map(move |v| (g, v))) {
        let given = HashMap::from([(Name::BuiltIn(VERTEX_INDEX), Val::U(vertex.into())), (Name::BuiltIn(INSTANCE_INDEX), Val::U(group.into()))]);
        out.extend(Machine { push: &push, memory, given }.run(words).vertices);
    }
    out
}

/// Each value comes back to the place the pixel program reads it at: those of vertices, halves among them, and of primitives,
/// and what the rasterizer takes. Of a culled primitive no vertex is read, and nothing it holds comes out.
#[test]
fn made_up_records_come_back() {
    // Position, two clip distances and a cull distance, four floats, and a pair of halves; a layer and a value of the primitive's.
    let outputs = [
        element("SV_Position", 3, 0, 0, 4),
        element("SV_ClipDistance", 6, 1, 0, 2),
        element("SV_CullDistance", 7, 1, 2, 1),
        element("UNREAD", 0, 2, 0, 2),
        element("COLOUR", 0, 3, 0, 4),
        SigElement { half: true, ..element("NORMAL", 0, 4, 0, 2) },
    ];
    let prims = [element("SV_RenderTargetArrayIndex", 4, 0, 0, 1), element("MATERIAL", 0, 1, 0, 1)];
    let inputs = [element("normal", 0, 1, 0, 2), element("COLOUR", 0, 2, 0, 3), element("MATERIAL", 0, 5, 0, 1), element("NOWHERE", 0, 6, 0, 1)];
    let link = Link::of(&outputs, &prims, &inputs);
    let pairs = [(MeshRecordLayout::component(4, 0), MeshRecordLayout::component(4, 1))];
    let layout = MeshRecordLayout::with_halves(&outputs, &prims, 5, 3, &pairs).unwrap();
    assert!(layout.holds(link.kept()));
    let kept = layout.clone().keeping(link.kept());
    // What nobody reads is left out: the two of UNREAD, and the colour's fourth.
    assert_eq!((layout.stream_vertex(), kept.stream_vertex()), (14, 11));
    for layout in [layout, kept] {
        assert_eq!(layout.stream_primitive(), 3);
        let words = layout.stream_program(&link, &Target::RX_5000).unwrap();
        valid(&words);
        let (vertex, at) = (layout.stream_vertex(), 12);
        let bytes = 4 * (at + 5 * vertex).next_multiple_of(4);
        assert_eq!((layout.stream_vertices_at(), layout.stream_bytes()), (at, bytes));
        let corners = [[[4, 0, 2], [0, 0, 0], [1, 2, 3]], [[0, 0, 0], [3, 4, 0], [0, 0, 0]]];
        let of = |g: u32, v: u32, c: u32| (1000 * g + 100 * v + c) as f32;
        let mut memory = HashMap::new();
        for g in 0..2 {
            let record = HALF + u64::from(g * bytes);
            let mut put = |dword: u32, x: u32| { memory.insert(record + 4 * u64::from(dword), x); };
            let mut used = [false; 5];
            for (p, c) in corners[g as usize].iter().enumerate() {
                let p = p as u32;
                put(3 * p, c[0] | c[1] << 10 | c[2] << 20);
                put(3 * p + 1, 7 + p);
                put(3 * p + 2, of(g, p, 77).to_bits());
                if *c != [0; 3] {
                    c.iter().for_each(|&v| used[v as usize] = true);
                }
            }
            for v in (0..5).filter(|&v| used[v as usize]) {
                for component in 0..32 {
                    match layout.place_of(false, component) {
                        Some((plane, None)) => put(at + v * vertex + plane, of(g, v, component).to_bits()),
                        // 1 + v/1024 and -(2 + g/512), as halves.
                        Some((plane, Some(_))) => put(at + v * vertex + plane, 0x3C00 + v | (0xC000 + g) << 16),
                        None => {}
                    }
                }
            }
        }
        let all = drawn(&words, &mut memory, 0..2, 3);
        for (k, out) in all.iter().enumerate() {
            let (g, p, c) = ((k / 9) as u32, k / 3 % 3, k % 3);
            let corner = corners[g as usize][p];
            let floats = |name: Name| match &out[&name] {
                Val::All(all) => all.iter().map(Val::f).collect(),
                one => vec![one.f()],
            };
            if corner == [0; 3] {
                assert_eq!(floats(Name::BuiltIn(0)), [2.0, 2.0, 2.0, 1.0]);
                assert_eq!(out[&Name::BuiltIn(9)], Val::U(0));
                continue;
            }
            let v = corner[c];
            let row = |r: u32, n: u32| (0..n).map(|c| of(g, v, 4 * r + c)).collect::<Vec<_>>();
            assert_eq!(floats(Name::BuiltIn(0)), row(0, 4));
            assert_eq!(floats(Name::BuiltIn(3)), row(1, 2));
            assert_eq!(floats(Name::BuiltIn(4)), [of(g, v, 6)]);
            assert_eq!(out[&Name::BuiltIn(9)], Val::U(7 + p as u64));
            // The rows the pixel program reads, without the one that nothing feeds.
            assert_eq!(floats(Name::At(0, 0)), [1.0 + v as f32 / 1024.0]);
            assert_eq!(floats(Name::At(0, 1)), [-(2.0 + g as f32 / 512.0)]);
            for c in 0..3 {
                assert_eq!(floats(Name::At(1, c)), [of(g, v, 12 + c)]);
            }
            assert_eq!(floats(Name::At(2, 0)), [of(g, p as u32, 77)]);
            // Position, clip, cull, layer, and six values.
            assert_eq!(out.len(), 10);
        }
    }
}

/// What the console's own pixel code reads: two rows of halves in one attribute, two floats, a half alone in its dword, something
/// nobody gives, and an attribute it has but does not read. The vertex program's exports, in its dwords as they are.
#[test]
fn the_consoles_code_finds_its_attributes() {
    use crate::dxbc::{FourCC, Part};
    use crate::emit::vulkan::{Attribute, Drawn, drawing};
    use crate::native::{NativeProgram, PsInput, StageIo, Usage, VsOutput};
    const DWORDS: [u32; 5] = [0xC000_3C01, 0x7BFF_0001, 0x3F80_0000, 0x1234_5678, 0x3555];
    let mov = |to: u32, x: u32| [0x7E00_02FF | to << 17, x];
    let export = |target: u32, v: [u32; 2]| [0xF800_0003 | target << 4, v[0] | v[1] << 8];
    let words = [
        &[0x7E00_0280][..], // v_mov_b32 v0, 0
        &[0, 1, 2, 3, 4].map(|k| mov(1 + k, DWORDS[k as usize])).concat(),
        &export(32, [1, 2]),
        &export(33, [3, 4]),
        &export(34, [5, 0]),
        &[0xF800_08CF, 0, 0xBF81_0000], // exp pos0, done
    ]
    .concat();
    let gives = |row, param, fp16, pack2| VsOutput { usage: Usage::Generic, row, param, fp16, pack2 };
    let outputs = vec![gives(1, 0, true, true), gives(3, 1, false, false), gives(4, 2, true, false)];
    let native = NativeProgram {
        stage: crate::HwStage::Vs,
        wave64: false,
        vgprs: 8,
        layout: Vec::new(),
        used: Vec::new(),
        io: StageIo::Vs { inputs: Vec::new(), outputs },
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    };
    // A name's place, index, value, type (3: a float, 6: one of 16 bits), row, masks; A, B and D are in rows 1, 2 and 4; C in 3.
    let names = b"SV_Position\0A\0B\0C\0D\0";
    let mut signature = vec![5u32, 8];
    for (name, kind, row, mask, half) in [(0, 1, 0, 15, false), (12, 0, 1, 3, true), (14, 0, 2, 3, true), (16, 0, 3, 3, false), (18, 0, 4, 1, true)] {
        signature.extend([0, 8 + 5 * 32 + name, 0, kind, if half { 6 } else { 3 }, row, mask, 0]);
    }
    let data: Vec<u8> = signature.iter().flat_map(|w| w.to_le_bytes()).chain(*names).collect();
    let c = Container { digest: [0; 16], version: (0, 0), size: 0, parts: vec![Part { fourcc: FourCC::OSG1, offset: 0, data: &data }], raw: &[] };
    let outputs = crate::emit::signature(&data).unwrap();
    assert!(outputs.iter().map(|e| e.half).eq([false, true, true, false, true]));

    // The pixel program has them in other rows, and one more.
    let element = |name: &str, row, cols, half| SigElement { half, ..element(name, 0, row, 0, cols) };
    let inputs = [element("D", 1, 1, true), element("A", 2, 2, true), element("B", 3, 2, true), element("E", 4, 4, false), element("C", 5, 2, false)];
    let takes = |attr, row, row2, flat, fp16| PsInput { usage: Usage::Generic, row, mask: 3, attr, flat, fp16, pack2: row2 != 0, row2 };
    let io = |inputs| StageIo::Ps { inputs, input_addr: 2, db_shader_control: 0, patches: Vec::new() };
    let entries = vec![takes(0, 2, 3, false, true), takes(1, 4, 0, false, false), takes(2, 5, 0, true, false), takes(3, 1, 0, false, true)];
    let of = |read| Link::of_attributes(&outputs, &[], &inputs, &io(entries.clone()), read);
    let (link, attributes) = of(0b1111).unwrap();
    let at = |location, flat, half, second_half| Attribute { location, flat, half, second_half };
    assert_eq!(attributes, [at(Some(0), false, true, true), at(None, false, false, false), at(Some(1), true, false, false), at(Some(2), false, true, false)]);
    assert_eq!(link.locations(), 3);
    assert!(of(0b1_0000).is_err(), "nothing is said of attribute 4");
    let (less, attributes) = of(0b1001).unwrap();
    assert_eq!((less.locations(), attributes[2].location, attributes[3].location), (2, None, Some(1)));

    let [a, b, x, y, d] = DWORDS;
    let all = [[a, b, 0, 0], [x, y, 0, 0], [d, 0, 0, 0]];
    let bits = |v: &Val| match v {
        Val::All(all) => all.iter().map(|x| x.u() as u32).collect::<Vec<_>>(),
        v => panic!("no vector: {v:?}"),
    };
    let vertex = crate::emit::vulkan::tests::with(|| drawing(&Drawn { link: link.clone(), ..Drawn::default() }, || {
        let p = crate::ir::build(&native.code, native.wave64, native.vgprs).unwrap();
        let st = crate::structure::structure(&p).unwrap();
        let res = crate::resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
        let io = crate::io::raise(&p, &native).unwrap();
        crate::emit::vulkan::opened(&crate::emit::emit(&c, &native, &p, &st, &io, &res).unwrap().dxil).unwrap().3
    }));
    valid(&vertex);
    let ran = Machine { push: &[0; 64], memory: &mut HashMap::new(), given: HashMap::new() }.run(&vertex);
    for (location, want) in (0..).zip(&all) {
        assert_eq!(bits(&ran.vertices[0][&Name::At(location, 0)]), want, "location {location}");
    }

    // The same from a mesh program's records: A lies there as a pair of halves, B and D as floats.
    let pairs = [(MeshRecordLayout::component(1, 0), MeshRecordLayout::component(1, 1))];
    let layout = MeshRecordLayout::with_halves(&outputs, &[], 3, 1, &pairs).unwrap().keeping(link.kept());
    let words = layout.stream_program(&link, &Target::RX_5000).unwrap();
    valid(&words);
    let whole = |h: u32| half(h.into()).to_bits();
    let values = [(4, a), (8, whole(b & 0xFFFF)), (9, whole(b >> 16)), (12, x), (13, y), (16, whole(d)), (0, 0), (1, 0), (2, 0), (3, 0)];
    let mut memory = HashMap::from([(HALF, 1 << 10 | 2 << 20)]);
    for vertex in 0..3 {
        for (component, value) in values {
            let (plane, _) = layout.place_of(false, component).unwrap();
            memory.insert(HALF + 4 * u64::from(layout.stream_vertices_at() + vertex * layout.stream_vertex() + plane), value);
        }
    }
    for out in drawn(&words, &mut memory, 0..1, 1) {
        for (location, want) in (0..).zip(&all) {
            assert_eq!(bits(&out[&Name::At(location, 0)]), want, "location {location}");
        }
    }
}

/// Of a wave.
const LANE: u32 = 41;

/// A console mesh program of 5 vertices and 3 primitives a group, the second of them culled: written by our translator, run lane by
/// lane for two groups behind three others in the stream, then drawn from the same memory.
#[test]
fn what_a_mesh_program_exports_is_drawn() {
    use crate::dxbc::{FourCC, Part};
    use crate::native::{MeshIo, NativeProgram, StageIo, Usage, VsOutput};
    let (vop1, vop2) = (|op: u32, d: u32, s: u32| 0x7E00_0000 | d << 17 | op << 9 | s, |op: u32, d: u32, s: u32, v: u32| op << 25 | d << 17 | v << 9 | s);
    let export = |target: u32, en: u32, v: [u32; 4]| [0xF800_0000 | u32::from(target != 32) << 11 | target << 4 | en, v[0] | v[1] << 8 | v[2] << 16 | v[3] << 24];
    let (add, shl, or, float, v) = (0x25, 0x1A, 0x1C, 6, 256);
    let words = [
        // s_mov_b32 m0, 3 << 12 | 5; s_sendmsg GS_ALLOC_REQ; the lane in v0, the group's first number in s20
        &[0xBEFC_03FF, 3 << 12 | 5, 0xBF90_0009, 0xD765_0000, 193 | 128 << 9, vop1(2, 20, v + 5)][..],
        // v3: corners lane, lane + 1, lane + 2, and bit 31 (culled) in odd lanes
        &[vop2(add, 1, 129, 0), vop2(shl, 1, 138, 1), vop2(add, 2, 130, 0), vop2(shl, 2, 148, 2), vop2(shl, 3, 159, 0)],
        &[vop2(or, 3, v, 3), vop2(or, 3, v + 1, 3), vop2(or, 3, v + 2, 3)],
        &[vop1(float, 4, v), vop1(float, 6, 20)],
        &export(20, 1, [3, 0, 0, 0]),
        &export(12, 15, [4, 6, 6, 4]),
        &export(32, 3, [6, 4, 0, 0]),
        &[0xBF81_0000],
    ]
    .concat();
    let io = MeshIo {
        outputs: vec![VsOutput { usage: Usage::Generic, row: 1, param: 0, fp16: false, pack2: false }],
        clip_cntl: 0,
        threads: 32,
        max_vertices: 5,
        max_primitives: 3,
        topology: 2,
        lds_bytes: 0,
    };
    let native = NativeProgram {
        stage: crate::HwStage::Ms,
        wave64: false,
        vgprs: 8,
        layout: Vec::new(),
        used: Vec::new(),
        io: StageIo::Ms(io.clone()),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    };
    // SV_Position in row 0, COLOR.xy in row 1: a name's place, index, value, type, row, masks, whole precision.
    let mut signature = vec![2u32, 8];
    for (name, kind, row, mask) in [(72, 1, 0, 15), (84, 0, 1, 3)] {
        signature.extend([0, name, 0, kind, 3, row, mask, 0]);
    }
    let data: Vec<u8> = signature.iter().flat_map(|w| w.to_le_bytes()).chain(*b"SV_Position\0COLOR\0\0\0").collect();
    let c = Container { digest: [0; 16], version: (0, 0), size: 0, parts: vec![Part { fourcc: FourCC::OSG1, offset: 0, data: &data }], raw: &[] };
    let outputs = crate::emit::signature(&data).unwrap();
    let compute = crate::emit::vulkan::tests::with(|| {
        let p = crate::ir::build(&native.code, native.wave64, native.vgprs).unwrap();
        let st = crate::structure::structure(&p).unwrap();
        let res = crate::resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
        let io = crate::io::raise(&p, &native).unwrap();
        let shader = crate::emit::with_mesh_records(|| crate::emit::emit(&c, &native, &p, &st, &io, &res)).unwrap();
        assert!(shader.dxil.starts_with(b"SPIR"), "{}", String::from_utf8_lossy(&shader.dxil));
        // (What `vulkan::written` puts in front.)
        shader.dxil[4 + 5 * 4..].chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect::<Vec<u32>>()
    });
    valid(&compute);
    let layout = MeshRecordLayout::of(&io, &native.io, &outputs, &[]).unwrap();
    let link = Link::of(&outputs, &[], &outputs);
    let vertex = layout.stream_program(&link, &Target::RX_5000).unwrap();
    valid(&vertex);

    const PLACE: u64 = 0x12_9000_0010;
    const FIRST: u32 = 3;
    let draw = PLACE - u64::from(MeshRecordLayout::VERTICES_BEFORE_FIRST);
    let mut memory = HashMap::from([(draw, 0), (PLACE, FIRST)]);
    let mut push = [0; 64];
    for (word, at) in [(Target::RX_5000.records_word, HALF), (Target::RX_5000.place_word, PLACE)] {
        push[word as usize] = at as u32;
        push[word as usize + 1] = (at >> 32) as u32;
    }
    for (group, lane) in (0..2).flat_map(|g| (0..32).map(move |l| (g, l))) {
        let three = |x: u64| Val::All(vec![Val::U(x), Val::U(0), Val::U(0)]);
        // The group; a lane in it, by its number and as three; of all; lanes of a wave, its lane and its number.
        let given = [(26, three(group)), (29, Val::U(lane)), (27, three(lane)), (28, three(32 * group + lane)), (36, Val::U(32)), (LANE, Val::U(lane)), (40, Val::U(0))];
        let given = given.into_iter().map(|(n, v)| (Name::BuiltIn(n), v)).collect();
        Machine { push: &push, memory: &mut memory, given }.run(&compute);
    }
    // As far as the third primitive, and nothing beyond the two records.
    assert_eq!(memory[&draw], 9);
    let records = HALF + u64::from(FIRST * layout.stream_bytes())..HALF + u64::from((FIRST + 2) * layout.stream_bytes());
    assert!(memory.keys().all(|at| records.contains(at) || [draw, PLACE].contains(at)));
    for (k, out) in drawn(&vertex, &mut memory, FIRST..FIRST + 2, 3).iter().enumerate() {
        let (group, prim, corner) = (k / 9, k / 3 % 3, k % 3);
        let Val::All(position) = &out[&Name::BuiltIn(0)] else { panic!() };
        let position: Vec<f32> = position.iter().map(Val::f).collect();
        if prim == 1 {
            assert_eq!(position, [2.0, 2.0, 2.0, 1.0]);
            continue;
        }
        // (A group's number comes times the largest of its lanes, vertices and primitives.)
        let (vertex, first) = ((prim + corner) as f32, (32 * group) as f32);
        assert_eq!(position, [vertex, first, first, vertex]);
        assert_eq!([0, 1].map(|c| out[&Name::At(0, c)].f()), [first, vertex]);
    }
}

/// A program with a position alone, as one for depth.
#[test]
fn records_without_a_pixel_program() {
    let outputs = [element("SV_Position", 3, 0, 0, 4), element("UNREAD", 0, 1, 0, 4)];
    let layout = MeshRecordLayout::with_halves(&outputs, &[], 64, 126, &[]).unwrap().keeping(Link::default().kept());
    assert_eq!((layout.stream_primitive(), layout.stream_vertex(), layout.stream_bytes()), (1, 4, 4 * 128 + 16 * 64));
    valid(&layout.stream_program(&Link::default(), &Target::RX_5000).unwrap());
    assert!(MeshRecordLayout::with_halves(&outputs[1..], &[], 3, 1, &[]).unwrap().stream_program(&Link::default(), &Target::RX_5000).is_err());
}

/// The corner between the two others is found at each place, and the fourth is opposite of it; what is no rectangle stays a triangle.
#[test]
fn rectangles_have_four_corners() {
    let outputs = [element("SV_Position", 3, 0, 0, 4), element("TEXCOORD", 0, 1, 0, 2)];
    let link = Link::of(&outputs, &[], &[element("TEXCOORD", 0, 0, 0, 2)]);
    let words = rectangles_of(&link, &outputs);
    valid(&words);
    let run = |at: [[f32; 2]; 3], w: f32| {
        let float = |x: f32| Val::U(x.to_bits().into());
        let given = HashMap::from([
            (Name::BuiltIn(0), Val::All(at.iter().map(|p| Val::All([p[0], p[1], 0.5, w].map(float).to_vec())).collect())),
            (Name::At(0, 0), Val::All(at.iter().map(|p| float(10.0 + p[0])).collect())),
            (Name::At(0, 1), Val::All(at.iter().map(|p| float(20.0 - p[1])).collect())),
            (Name::BuiltIn(7), Val::U(5)),
        ]);
        let ran = Machine { push: &[], memory: &mut HashMap::new(), given }.run(&words);
        assert_eq!((ran.vertices.len(), &ran.strips[..]), (6, &[3, 6][..]));
        let mut out = Vec::new();
        for v in ran.vertices {
            let Val::All(p) = &v[&Name::BuiltIn(0)] else { panic!() };
            let (x, y) = (p[0].f(), p[1].f());
            assert_eq!((p[2].f(), p[3].f()), (0.5, w));
            assert_eq!((v[&Name::At(0, 0)].f(), v[&Name::At(0, 1)].f()), (10.0 + x, 20.0 - y));
            assert_eq!(v[&Name::BuiltIn(7)], Val::U(5));
            out.push([x, y]);
        }
        out
    };
    let twice = |t: &[[f32; 2]]| ((t[1][0] - t[0][0]) * (t[2][1] - t[0][1]) - (t[2][0] - t[0][0]) * (t[1][1] - t[0][1])).abs();
    let corners = [[-1.0, -1.0], [3.0, -1.0], [3.0, 1.0], [-1.0, 1.0]];
    for (a, b, c) in (0..64).map(|k| (k / 16, k / 4 % 4, k % 4)).filter(|(a, b, c)| a != b && b != c && a != c) {
        let given = [corners[a], corners[b], corners[c]];
        let out = run(given, 1.0);
        assert_eq!((out[0], out[3]), (given[0], given[0]), "flat values are the first vertex's");
        // Two halves of 4 x 2 that share the line between two opposite corners and have the four corners.
        assert_eq!((twice(&out[..3]), twice(&out[3..])), (8.0, 8.0), "{given:?} {out:?}");
        assert!(corners.iter().all(|c| out.contains(c)));
        let opposite = |t: &[[f32; 2]]| (0..3).find(|&k| t[k][0] != t[(k + 1) % 3][0] && t[k][1] != t[(k + 1) % 3][1]).map(|k| [t[k], t[(k + 1) % 3]]).unwrap();
        let (mut one, mut other) = (opposite(&out[..3]), opposite(&out[3..]));
        one.sort_by(|a, b| a.partial_cmp(b).unwrap());
        other.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert_eq!(one, other);
    }
    for (given, w) in [([[0.0, 0.0], [1.0, 2.0], [3.0, 1.0]], 1.0), ([[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]], -1.0), ([[1.0, 1.0], [1.0, 1.0], [2.0, 1.0]], 1.0)] {
        let out = run(given, w);
        assert_eq!(out[..3], given);
        assert_eq!(twice(&out[3..]), 0.0);
    }
}

fn rectangles_of(link: &Link, outputs: &[SigElement]) -> Vec<u32> {
    super::super::rectangles::rectangles(link, outputs).unwrap()
}

/// The vertex programs for the title's mesh programs (`LARP_SHADER_CORPUS`): with a pixel program that reads all there is, and with
/// none, each passes the validator. Says what the records take.
#[test]
fn the_titles_mesh_programs_are_drawn() {
    let Some(path) = std::env::var_os("LARP_SHADER_CORPUS") else { return eprintln!("LARP_SHADER_CORPUS names no programs: skipped") };
    // A tag, then each container behind its length.
    let bytes = std::fs::read(path).unwrap();
    let mut rest = &bytes[8..];
    let mut all = std::collections::BTreeSet::new();
    while let Some((len, more)) = rest.split_first_chunk::<4>() {
        let Some((one, more)) = more.split_at_checked(u32::from_le_bytes(*len) as usize) else { break };
        all.insert(one);
        rest = more;
    }
    let mut modules = std::collections::BTreeSet::new();
    let (mut programs, mut sums) = (0, [0u64; 5]);
    for c in all {
        let Ok(native) = Container::parse(c).and_then(|c| crate::emit::translated_program(&c)) else { continue };
        if native.stage != crate::HwStage::Ms {
            continue;
        }
        programs += 1;
        let whole = super::super::mesh_record_layout(c).unwrap();
        let every = Link::of(&whole.outputs, &whole.prims, &[whole.outputs.clone(), whole.prims.clone()].concat());
        for (link, sum) in [(every, true), (Link::default(), false)] {
            let layout = super::super::with_records_keep(Some(link.kept()), || super::super::mesh_record_layout(c)).unwrap();
            if sum {
                for (s, x) in sums.iter_mut().zip([4 * layout.stream_vertex(), 4 * layout.stream_primitive(), layout.stream_bytes(), layout.max_vertices, layout.max_primitives]) {
                    *s += u64::from(x);
                }
            }
            modules.insert(layout.stream_program(&link, &Target::RX_5000).unwrap());
        }
    }
    let modules: Vec<_> = modules.into_iter().collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let bad = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..16 {
            s.spawn(|| {
                while let Some(m) = modules.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    if let Some(f) = faults(m).expect("no validator") {
                        bad.lock().unwrap().push(f);
                    }
                }
            });
        }
    });
    let mean = sums.map(|s| s as f64 / f64::from(programs.max(1)));
    println!("{programs} mesh programs, {} vertex programs; a mean of {:.1} bytes a vertex, {:.1} a primitive, {:.0} a group of up to {:.0} and {:.0}", modules.len(), mean[0], mean[1], mean[2], mean[3], mean[4]);
    let bad = bad.into_inner().unwrap();
    assert!(bad.is_empty(), "{} of {}: {}", bad.len(), modules.len(), bad[0]);
}
