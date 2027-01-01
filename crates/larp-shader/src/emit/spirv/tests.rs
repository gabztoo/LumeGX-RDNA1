use super::flow::Counts;
use super::*;
use crate::HwStage;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::process::{Command, Stdio};

/// The Vulkan SDK's validator, if this PC has it.
fn validator() -> Option<&'static std::path::Path> {
    static FOUND: std::sync::LazyLock<Option<std::path::PathBuf>> = std::sync::LazyLock::new(|| {
        let sdk = std::env::var_os("VULKAN_SDK").map(|d| std::path::PathBuf::from(d).join("Bin/spirv-val.exe"));
        let found = sdk.filter(|p| p.exists()).unwrap_or_else(|| "spirv-val".into());
        Command::new(&found).arg("--version").output().is_ok_and(|o| o.status.success()).then_some(found)
    });
    let found = FOUND.as_deref();
    if found.is_none() {
        eprintln!("no spirv-val on this PC (Vulkan SDK): modules are not validated");
    }
    found
}

/// What the validator has against a module.
fn faults(words: &[u32]) -> Option<String> {
    let mut run = Command::new(validator()?)
        .args(["--target-env", "vulkan1.3", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let _ = run.stdin.take().unwrap().write_all(&bytes);
    let out = run.wait_with_output().unwrap();
    (!out.status.success()).then(|| {
        let all = [out.stderr, out.stdout].concat();
        String::from_utf8_lossy(&all).trim().to_owned()
    })
}

/// Gives a value nobody made for each call it is asked: the rest of the module is written as it is.
struct Holes(usize);

impl Holes {
    fn ty(w: &mut Writer, t: Ty) -> Id {
        match &w.module().types[t.0 as usize] {
            TypeDef::Struct(_, of) => {
                let of: Vec<Id> = of.iter().map(|&t| Self::ty(w, t)).collect();
                w.global(30, 0, &of)
            }
            TypeDef::Ptr(..) => w.int(32),
            _ => w.ty(t).unwrap(),
        }
    }
}

impl Outside for Holes {
    fn call(&mut self, w: &mut Writer, call: &Call) -> Result<(), Refused> {
        self.0 += 1;
        if call.result != 0 {
            let ty = Self::ty(w, call.ty);
            w.write(write::op::UNDEF, ty, call.result, &[]);
        }
        Ok(())
    }
}

/// A small module: blocks end as `ends` says. Each block notes that it was reached, with a value of its own and
/// one from each block that dominates it; and it has a phi of what the blocks before it made.
struct Made {
    m: Module,
    call: V,
}

fn void_main(m: &mut Module) {
    let void = m.void();
    let ty = m.func_ty(void, vec![]);
    m.ptr(ty);
    m.function("main", ty, None, true);
}

fn declare(m: &mut Module, name: &str, ret: Ty, params: Vec<Ty>, attr: Attr) -> V {
    let ty = m.func_ty(ret, params);
    m.ptr(ty);
    m.function(name, ty, Some(attr), false)
}

#[derive(Clone, Copy)]
enum End {
    To(usize),
    /// By a value asked anew each time.
    If(usize, usize),
    Ret,
}
use End::{If, Ret, To};

fn made(ends: &[End]) -> Made {
    let mut m = Module::default();
    void_main(&mut m);
    let (void, i32t, i1) = (m.void(), m.int(32), m.int(1));
    let note = declare(&mut m, "dx.op.note", void, vec![i32t, i32t, i32t], Attr::NoUnwind);
    let ask = declare(&mut m, "dx.op.ask", i32t, vec![i32t, i32t, i32t], Attr::ReadNone);
    for e in ends {
        let b = m.new_block();
        m.terminate(b, match *e {
            To(t) => Term::Br(t),
            If(t, f) => Term::CondBr(V::Const(0), t, f),
            Ret => Term::Ret,
        });
    }
    let (rpo, preds, idom) = m.analyze();
    let number = m.i32(1000);
    // A count that goes up on every way round, so that each question is a new one.
    let mut values: Vec<Option<V>> = vec![None; ends.len()];
    let mut phis = vec![];
    for &b in &rpo {
        let seen = if preds[b].is_empty() {
            m.i32(1)
        } else {
            let p = m.phi(b, i32t);
            phis.push((p, b));
            p
        };
        let k = m.i32(b as u32 + 2);
        let x = m.bin(b, Bin::Add, seen, k);
        let asked = m.call(b, ask, vec![number, x, k]);
        let x = m.bin(b, Bin::Xor, x, asked);
        values[b] = Some(x);
        m.call(b, note, vec![number, k, x]);
        let mut up = b;
        while up != 0 {
            up = idom[up];
            m.call(b, note, vec![number, k, values[up].unwrap()]);
        }
        if let Some(Term::CondBr(_, t, f)) = m.term(b) {
            let c = m.cast(b, Cast::Trunc, x, i1);
            m.terminate(b, Term::CondBr(c, t, f));
        }
    }
    for (p, b) in phis {
        let edges = preds[b].iter().map(|&u| (values[u].unwrap(), u)).collect();
        m.set_phi(p, edges);
    }
    Made { m, call: note }
}

/// What the module does for some made-up inputs.
fn runs(m: &Module) -> Vec<(Vec<u64>, trace::End)> {
    (0..64).map(|seed| m.trace(seed, 12, &|_, _| None)).collect()
}

/// The validator is asked, and answers: a branch without its merge block is a fault.
#[test]
fn a_fault_is_found() {
    if validator().is_none() {
        return;
    }
    let mut m = made(&[If(1, 2), To(3), To(3), Ret]).m;
    let mut shape = m.shape().unwrap();
    shape.merges.fill(Merge::None);
    let words = m.write_spirv(&shape, &Options::new(GROUP_OF_64), &mut Holes(0)).unwrap();
    assert!(faults(&words).is_some_and(|f| f.contains("Selection must be structured")));
}

/// Shapes a graph, and proves that the module does what it did and is valid.
fn shaped(ends: &[End]) -> Shape {
    let Made { mut m, .. } = made(ends);
    let before = runs(&m);
    assert!(before.iter().any(|r| r.1 == trace::End::Returned));
    let shape = m.shape().unwrap();
    assert!(runs(&m) == before, "it does something else");
    let words = m.write_spirv(&shape, &Options::new(Stage::Compute([8, 8, 1])), &mut Holes(0)).unwrap();
    assert_eq!(faults(&words), None);
    shape
}

#[test]
fn a_branch_whose_sides_meet() {
    let s = shaped(&[If(1, 2), To(3), To(3), Ret]);
    assert_eq!((s.counts.selections, s.counts.flags), (1, 0));
    // One side only.
    let s = shaped(&[If(1, 2), To(2), Ret]);
    assert_eq!((s.counts.selections, s.counts.flags), (1, 0));
    // Both ways to one block.
    let s = shaped(&[If(1, 1), Ret]);
    assert_eq!(s.counts.selections, 0);
}

#[test]
fn a_branch_into_a_join_that_others_share() {
    // `if (a || b) { 3 } else { 4 }`, then 5: the inner branch leaves for either.
    let s = shaped(&[If(3, 1), If(3, 4), Ret, To(5), To(5), Ret]);
    assert_eq!(s.counts.flags, 1);
    // Three places to go from two branches.
    let s = shaped(&[If(1, 2), If(3, 4), If(4, 5), To(6), To(6), To(6), Ret]);
    assert!(s.counts.flags >= 1);
    // A side that goes past the join of the branch around it.
    shaped(&[If(1, 2), If(3, 4), To(3), To(4), Ret]);
}

#[test]
fn loops_in_loops() {
    // 1: outer head, 2: inner head, 3: inner body, 4: the outer's way round.
    let s = shaped(&[To(1), If(2, 5), If(3, 4), To(2), To(1), Ret]);
    assert_eq!((s.counts.loops, s.counts.flags), (2, 0));
    // The inner loop goes round the outer from two places, and leaves both at once.
    let s = shaped(&[To(1), To(2), If(3, 4), If(1, 5), If(2, 1), If(2, 6), Ret]);
    assert_eq!(s.counts.loops, 2);
    // Three loops with one way out of all of them.
    shaped(&[To(1), To(2), To(3), If(4, 5), If(3, 8), If(2, 6), If(1, 7), To(8), Ret]);
}

#[test]
fn a_loop_that_ends_with_its_test_needs_no_more() {
    let s = shaped(&[To(1), If(1, 2), Ret]);
    assert_eq!((s.counts.loops, s.counts.selections, s.counts.flags), (1, 0, 0));
    // The entry block is a loop's head once the graph is written anew.
    let s = shaped(&[If(1, 2), If(1, 2), Ret]);
    assert_eq!(s.counts.loops, 1);
}

#[test]
fn a_loop_with_two_ways_out() {
    // To one place.
    let s = shaped(&[To(1), If(2, 4), If(3, 4), To(1), Ret]);
    assert_eq!((s.counts.loops, s.counts.flags), (1, 0));
    // To two, that meet later.
    let s = shaped(&[To(1), If(2, 4), If(3, 5), To(1), To(6), To(6), Ret]);
    assert_eq!((s.counts.loops, s.counts.flags), (1, 1));
}

#[test]
fn a_return_within_a_loop() {
    // One that does something: written after the loop.
    let s = shaped(&[To(1), If(2, 5), If(3, 4), Ret, To(1), Ret]);
    assert_eq!((s.counts.loops, s.counts.flags), (1, 1));
    // From within a branch in a loop in a loop.
    shaped(&[To(1), If(2, 8), If(3, 7), If(4, 5), If(6, 5), To(2), Ret, To(1), Ret]);
    // A bare one stays in the loop.
    let Made { mut m, call } = made(&[To(1), If(2, 5), If(3, 4), Ret, To(1), Ret]);
    m.blocks[3].body.clear();
    let before = runs(&m);
    let shape = m.shape().unwrap();
    assert_eq!(shape.counts.flags, 0);
    assert!(runs(&m) == before);
    assert!(matches!(call, V::Func(_)));
    let words = m.write_spirv(&shape, &Options::new(Stage::Compute([1, 1, 1])), &mut Holes(0)).unwrap();
    assert_eq!(faults(&words), None);
}

#[test]
fn a_loop_without_an_end() {
    let Made { mut m, .. } = made(&[If(1, 3), If(2, 1), To(1), Ret]);
    let before = runs(&m);
    let words = m.spirv(&Options::new(Stage::Compute([1, 1, 1])), &mut Holes(0)).unwrap();
    assert!(runs(&m) == before);
    assert_eq!(faults(&words), None);
}

#[test]
fn a_loop_with_two_ways_in_is_refused() {
    let Made { mut m, .. } = made(&[If(1, 2), If(2, 3), To(1), Ret]);
    assert!(matches!(m.shape(), Err(Refused::TwoWaysIntoALoop { .. })));
    let mut m = Module::default();
    m.new_block();
    assert_eq!(m.shape().err(), Some(Refused::Open { block: 0 }));
}

/// Every graph of a few blocks: refused if a loop has two ways in, else valid and the same.
#[test]
fn graphs_by_the_thousand() {
    let mut state = 1u64;
    let mut below = |n: usize| {
        state = state.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(0x1405_7B7E_F767_814F);
        (state >> 33) as usize % n
    };
    let (mut taken, mut refused, mut flags) = (0, 0, 0);
    for round in 0..6000 {
        let n = 3 + below(12);
        let ends: Vec<End> = (0..n)
            .map(|b| {
                // Mostly on, sometimes back; never to the entry block.
                let mut to = || if below(4) == 0 { 1 + below(n - 1) } else { (b + 1 + below(3)).min(n - 1) };
                let (t, f) = (to(), to());
                match below(8) {
                    _ if b == n - 1 => Ret,
                    0 => Ret,
                    1 | 2 => To(t),
                    _ => If(t, f),
                }
            })
            .collect();
        let Made { mut m, .. } = made(&ends);
        let before = runs(&m);
        let shape = match m.shape() {
            Ok(s) => s,
            Err(Refused::TwoWaysIntoALoop { .. }) => {
                refused += 1;
                continue;
            }
            Err(e) => panic!("{e}"),
        };
        taken += 1;
        flags += shape.counts.flags;
        assert!(runs(&m) == before, "graph {round} does something else");
        // (The validator is a program started anew each time.)
        if round % 8 == 0 {
            let words = m.write_spirv(&shape, &Options::new(Stage::Compute([1, 1, 1])), &mut Holes(0)).unwrap();
            assert_eq!(faults(&words), None, "graph {round}");
        }
    }
    println!("{taken} graphs written, {refused} refused, {flags} flags");
    assert!(taken > 2000 && refused > 100 && flags > 500);
}

/// Makes one block of what `f` puts there, and gives the module's words.
fn one_block(stage: Stage, f: impl FnOnce(&mut Module, usize)) -> Vec<u32> {
    let mut m = Module::default();
    void_main(&mut m);
    let b = m.new_block();
    f(&mut m, b);
    m.terminate(b, Term::Ret);
    m.spirv(&Options::new(stage), &mut Nothing).unwrap()
}

/// How often the instruction `op` is there.
fn count(words: &[u32], op: u32) -> usize {
    let (mut at, mut n) = (5, 0);
    while at < words.len() {
        n += usize::from(words[at] & 0xFFFF == op);
        at += (words[at] >> 16) as usize;
    }
    n
}

fn ask(m: &mut Module, b: usize, name: &str, ret: Ty, number: u32, args: &[V]) -> V {
    let i32t = m.int(32);
    let params = std::iter::once(i32t).chain(args.iter().map(|&a| m.type_of(a))).collect();
    let f = declare(m, &format!("dx.op.{name}.{}", ret.0), ret, params, Attr::ReadNone);
    let all = std::iter::once(m.i32(number)).chain(args.iter().copied()).collect();
    m.call(b, f, all)
}

const GROUP_OF_64: Stage = Stage::Compute([8, 8, 1]);

#[test]
fn every_operation_is_valid() {
    use write::op;
    let words = one_block(GROUP_OF_64, |m, b| {
        let (i1, i16t, i32t, i64t) = (m.int(1), m.int(16), m.int(32), m.int(64));
        let (half, f32t, double) = (m.half(), m.float(), m.double());
        let part = m.i32(1);
        let x = ask(m, b, "threadId", i32t, 93, &[part]);
        for t in [i16t, i32t, i64t] {
            let v = match t {
                t if t == i32t => x,
                t if t == i64t => m.cast(b, Cast::ZExt, x, t),
                t => m.cast(b, Cast::Trunc, x, t),
            };
            for o in [Bin::Add, Bin::Sub, Bin::Mul, Bin::UDiv, Bin::SDiv, Bin::URem, Bin::Shl, Bin::LShr, Bin::AShr, Bin::And, Bin::Or, Bin::Xor] {
                let two = m.int_const(t, 2);
                let y = m.bin(b, o, v, two);
                m.bin(b, o, y, v);
            }
            for p in pred::EQ..=pred::SLE {
                m.cmp(b, p, v, v);
            }
            let c = m.cast(b, Cast::Trunc, v, i1);
            m.cast(b, Cast::ZExt, c, t);
            m.cast(b, Cast::SExt, c, t);
        }
        m.cast(b, Cast::SExt, x, i64t);
        let c = m.cmp(b, pred::EQ, x, part);
        for o in [Bin::And, Bin::Or, Bin::Xor] {
            m.bin(b, o, c, c);
        }
        m.cmp(b, pred::EQ, c, c);
        m.cmp(b, pred::NE, c, c);
        for t in [half, f32t, double] {
            let v = m.cast(b, Cast::UiToFp, x, t);
            m.cast(b, Cast::SiToFp, x, t);
            m.cast(b, Cast::UiToFp, c, t);
            m.cast(b, Cast::SiToFp, c, t);
            m.cast(b, Cast::FpToUi, v, i32t);
            m.cast(b, Cast::FpToSi, v, i32t);
            for o in [Bin::Add, Bin::Sub, Bin::Mul, Bin::SDiv] {
                m.bin(b, o, v, v);
            }
            for p in pred::OEQ..=pred::UNE {
                m.cmp(b, p, v, v);
            }
            m.select(b, c, v, v);
            // (Those of GLSL's that are for 16 and 32 bits only have no doubles.)
            let all: &[u32] = if t == double { &[6, 7, 22, 24, 25, 26, 27, 28, 29] } else { &[6, 7, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29] };
            for &n in all {
                ask(m, b, "unary", t, n, &[v]);
            }
            for n in [8, 9] {
                ask(m, b, "special", i1, n, &[v]);
            }
            ask(m, b, "binary", t, 35, &[v, v]);
            ask(m, b, "binary", t, 36, &[v, v]);
            ask(m, b, "tertiary", t, 46, &[v, v, v]);
        }
        for n in 30..=34 {
            ask(m, b, "unaryBits", i32t, n, &[x]);
        }
        for n in 37..=40 {
            ask(m, b, "binaryInt", i32t, n, &[x, x]);
        }
        let f = m.cast(b, Cast::Bitcast, x, f32t);
        m.cast(b, Cast::FpTrunc, f, half);
        ask(m, b, "legacyF16ToF32", f32t, 131, &[x]);
        let d = ask(m, b, "makeDouble", double, 101, &[x, x]);
        let two = m.named_struct("dx.types.splitdouble", vec![i32t, i32t]);
        let s = ask(m, b, "splitDouble", two, 102, &[d]);
        m.extract(b, s, 1);
        for n in [94, 95] {
            ask(m, b, "ids", i32t, n, &[part]);
        }
        ask(m, b, "index", i32t, 96, &[]);
    });
    assert_eq!(faults(&words), None);
    // A distance that may be past the width is cut to it: three of each type's six.
    assert_eq!(count(&words, op::SHIFT_LEFT), 6);
    // What SPIR-V may join with another operation is told not to.
    assert!(count(&words, op::DECORATE) >= 12);
}

#[test]
fn waves_and_barriers_are_valid() {
    use write::op;
    let words = one_block(GROUP_OF_64, |m, b| {
        let (void, i1, i32t, i64t, f32t) = (m.void(), m.int(1), m.int(32), m.int(64), m.float());
        let x = ask(m, b, "lane", i32t, 111, &[]);
        ask(m, b, "lanes", i32t, 112, &[]);
        let zero = m.i32(0);
        let c = m.cmp(b, pred::EQ, x, zero);
        for n in [113, 114] {
            ask(m, b, "vote", i1, n, &[c]);
        }
        ask(m, b, "first", i1, 110, &[]);
        let four = m.named_struct("dx.types.fouri32", vec![i32t; 4]);
        let who = ask(m, b, "ballot", four, 116, &[c]);
        m.extract(b, who, 1);
        ask(m, b, "at", i32t, 117, &[x, x]);
        ask(m, b, "at", i32t, 117, &[x, zero]);
        let (f, wide) = (m.cast(b, Cast::UiToFp, x, f32t), m.cast(b, Cast::ZExt, x, i64t));
        for (t, v) in [(i32t, x), (f32t, f), (i64t, wide)] {
            ask(m, b, "readFirst", t, 118, &[v]);
            for kind in 0..4 {
                for sign in 0..2 {
                    let (kind, sign) = (m.i8(kind), m.i8(sign));
                    ask(m, b, "op", t, 119, &[v, kind, sign]);
                    ask(m, b, "prefix", t, 121, &[v, kind, sign]);
                }
            }
            let lane = m.i32(3);
            ask(m, b, "quadAt", t, 122, &[v, lane]);
            for way in 0..3 {
                let way = m.i8(way);
                ask(m, b, "quad", t, 123, &[v, way]);
            }
        }
        for kind in 0..3 {
            let kind = m.i8(kind);
            ask(m, b, "bits", i32t, 120, &[x, kind]);
        }
        for n in [135, 136] {
            ask(m, b, "count", i32t, n, &[c]);
        }
        for what in [1, 2, 8, 9, 11, 15] {
            let what = m.i32(what);
            ask(m, b, "barrier", void, 80, &[what]);
        }
    });
    assert_eq!(faults(&words), None);
    assert_eq!((count(&words, op::CONTROL_BARRIER), count(&words, op::MEMORY_BARRIER)), (4, 2));
}

#[test]
fn a_pixel_program_kills_lanes_and_goes_on() {
    use write::op;
    let mut m = Module::default();
    void_main(&mut m);
    let (void, i1, i32t, f32t) = (m.void(), m.int(1), m.int(32), m.float());
    let blocks: Vec<usize> = (0..4).map(|_| m.new_block()).collect();
    let x = ask(&mut m, 0, "lane", i32t, 111, &[]);
    let zero = m.i32(0);
    let c = m.cmp(0, pred::EQ, x, zero);
    m.terminate(0, Term::CondBr(c, 1, 2));
    // Two kills in one block, whose value a phi takes from the block after them.
    let never = m.bool(false);
    for k in [c, never, c] {
        ask(&mut m, 1, "discard", void, 82, &[k]);
    }
    let y = m.bin(1, Bin::Add, x, x);
    m.terminate(1, Term::Br(3));
    let always = m.bool(true);
    ask(&mut m, 2, "discard", void, 82, &[always]);
    m.terminate(2, Term::Br(3));
    let p = m.phi(blocks[3], i32t);
    m.set_phi(p, vec![(y, 1), (x, 2)]);
    let f = m.cast(3, Cast::Bitcast, p, f32t);
    for n in 83..=86 {
        ask(&mut m, 3, "deriv", f32t, n, &[f]);
    }
    ask(&mut m, 3, "helper", i1, 221, &[]);
    m.terminate(3, Term::Ret);
    let words = m.spirv(&Options { meet: true, keep_nans: 2, ..Options::new(Stage::Pixel) }, &mut Nothing).unwrap();
    assert_eq!(faults(&words), None);
    assert_eq!(count(&words, op::DEMOTE), 3);
}

#[test]
fn group_memory_is_read_and_written() {
    use write::op;
    let words = one_block(GROUP_OF_64, |m, b| {
        let i32t = m.int(32);
        let ty = m.array(256, i32t);
        let lds = m.global("lds", ty, 3);
        let index = ask(m, b, "index", i32t, 96, &[]);
        let at = m.element(b, lds, index);
        let x = m.load(b, at);
        m.store(b, at, index);
        for o in [Rmw::Xchg, Rmw::Add, Rmw::Sub, Rmw::And, Rmw::Or, Rmw::Xor, Rmw::Max, Rmw::Min, Rmw::UMax, Rmw::UMin] {
            m.atomic(b, o, at, x);
        }
        let old = m.cmpxchg(b, at, x, index);
        m.store(b, at, old);
        // A table of constants is read the same way.
        let all = [m.i32(5), m.i32(7)];
        let ty = m.array(2, i32t);
        let all = m.aggregate(ty, &all);
        let table = m.constant_global("code", all);
        let one = m.i32(1);
        let low = m.bin(b, Bin::And, index, one);
        let at = m.element(b, table, low);
        let y = m.load(b, at);
        m.bin(b, Bin::Add, y, x);
    });
    assert_eq!(faults(&words), None);
    assert_eq!((count(&words, op::VARIABLE), count(&words, op::ATOMIC_COMPARE_EXCHANGE)), (3, 1));
}

#[test]
fn what_part_2_writes_is_refused_by_name() {
    let mut m = Module::default();
    void_main(&mut m);
    let b = m.new_block();
    let i32t = m.int(32);
    let at = m.i32(16);
    ask(&mut m, b, "rawBufferLoad", i32t, 139, &[at]);
    m.terminate(b, Term::Ret);
    let e = m.spirv(&Options::new(GROUP_OF_64), &mut Nothing).unwrap_err();
    assert!(matches!(e, Refused::Outside { number: 139, .. }), "{e}");
}

/// The shader cache's key is made of the sources, but not of these: with them or without, it is the same.
#[test]
fn the_shader_caches_key_does_not_see_this() {
    use crate::src_hash::{canonical, digest};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let own = ["spirv.rs", "spirv/flow.rs", "spirv/write.rs", "spirv/tests.rs", "spirv/views.rs", "spirv/memory.rs", "spirv/vulkan.rs", "spirv/link.rs", "spirv/stages.rs"];
    let own = own.map(|f| format!("src/emit/{f}"));
    let own: Vec<&str> = own.iter().map(|f| &f[..]).collect();
    let rest = ["src/emit/bitcode.rs", "src/emit/shader.rs"];
    let paths = |all: &[&str]| all.iter().map(std::path::PathBuf::from).collect::<Vec<_>>();
    assert_eq!(digest(root, &paths(&[&own[..], &rest[..]].concat())).unwrap(), digest(root, &paths(&rest)).unwrap());
    let text = std::fs::read_to_string(root.join(rest[0])).unwrap();
    let line = "#[cfg(feature = \"spirv\")]\n#[path = \"spirv.rs\"]\npub mod spirv;\n";
    assert!(text.contains(line));
    assert_eq!(canonical(&text).unwrap(), canonical(&text.replace(line, "")).unwrap());
    // A statement and a field likewise, and nothing beside them.
    let with = "fn f() { #[cfg(feature = \"spirv\")] if a() { b(); } c(S { #[cfg(feature = \"spirv\")] x: y(1, 2), z: 3 }); }";
    assert_eq!(canonical(with).unwrap(), canonical("fn f() { c(S { z: 3 }); }").unwrap());
    assert_ne!(canonical(with).unwrap(), canonical("fn f() { c(S { z: 4 }); }").unwrap());
    // Any other feature's items count.
    assert_ne!(canonical("#[cfg(feature = \"host\")]\nfn f() {}").unwrap(), canonical("").unwrap());
}

type Look = Box<dyn FnMut(&mut Module)>;

thread_local! {
    /// While set: is shown each module a translation on this thread finished.
    static LOOK: RefCell<Option<Look>> = const { RefCell::new(None) };
}

impl Drop for Module {
    fn drop(&mut self) {
        // (Only a finished one has its entry point named.)
        if self.named.iter().any(|n| n.0 == "dx.entryPoints")
            && let Some(mut look) = LOOK.with(|l| l.borrow_mut().take())
        {
            look(self);
            LOOK.with(|l| *l.borrow_mut() = Some(look));
        }
    }
}

impl Module {
    fn kind(&self) -> &str {
        let node = &self.named.iter().find(|n| n.0 == "dx.shaderModel").unwrap().1[0];
        let MdDef::Node(all) = &self.mds[node.0 as usize] else { panic!() };
        let MdDef::Str(s) = &self.mds[all[0].unwrap().0 as usize] else { panic!() };
        s
    }
}

/// The title's programs (`LARP_SHADER_CORPUS`: a private folder of containers, or the list of them a cache keeps).
fn corpus() -> Option<Vec<Vec<u8>>> {
    let path = std::path::PathBuf::from(std::env::var_os("LARP_SHADER_CORPUS")?);
    if path.is_dir() {
        return Some(std::fs::read_dir(path).unwrap().map(|e| std::fs::read(e.unwrap().path()).unwrap()).collect());
    }
    // A tag, then each container behind its length.
    let bytes = std::fs::read(path).unwrap();
    let mut rest = &bytes[8..];
    let mut all = BTreeSet::new();
    while let Some((len, more)) = rest.split_first_chunk::<4>() {
        let Some((one, more)) = more.split_at_checked(u32::from_le_bytes(*len) as usize) else { break };
        all.insert(one.to_vec());
        rest = more;
    }
    Some(all.into_iter().collect())
}

/// By a module's kind: what came of it, and how often.
type Tally = BTreeMap<(String, String), usize>;

/// The loops of the console's code as one lane runs it, by [`crate::structure`].
fn loops_of(container: &[u8]) -> Option<usize> {
    use crate::structure::LaneExit;
    let c = crate::Container::parse(container).ok()?;
    let p = crate::spill::build(&crate::emit::translated_program(&c).ok()?).ok()?;
    let st = crate::structure::without_live_quads(|| crate::structure::structure(&p)).ok()?;
    let mut m = Module::default();
    for e in &st.exits {
        let b = m.new_block();
        m.terminate(b, match *e {
            LaneExit::Jump(t) => Term::Br(t),
            LaneExit::Branch { taken, not_taken, .. } => Term::CondBr(V::Const(0), taken, not_taken),
            LaneExit::End | LaneExit::Indirect => Term::Ret,
        });
    }
    Some(lanes::loops_of(&m).len())
}

/// Writes a finished module with holes for what is not written yet, and gives what came of each step.
fn tried(m: &mut Module, sum: &mut Counts) -> Vec<String> {
    let mut all = Vec::new();
    let runs = |m: &Module| (0..3).map(|seed| m.trace(seed, 40, &|_, _| None)).collect::<Vec<_>>();
    let (before, loops) = (runs(m), lanes::loops_of(m).len());
    let shape = match m.shape() {
        Ok(shape) => shape,
        Err(e) => return vec![format!("REFUSED: {e}")],
    };
    if runs(m) != before {
        all.push("DOES SOMETHING ELSE".to_owned());
    }
    let n = shape.counts;
    if n.loops != loops {
        all.push(format!("HAS {} LOOPS OF {loops}", n.loops));
    }
    (sum.loops, sum.selections, sum.flags) = (sum.loops + n.loops, sum.selections + n.selections, sum.flags + n.flags);
    if n.flags != 0 {
        all.push("has flags".to_owned());
    }
    if shape.counts.loops != 0 {
        all.push("has loops".to_owned());
    }
    all.push(format!("nested up to {}", (shape.counts.depth + 1).next_power_of_two()));
    let stage = match m.kind() {
        "ps" => Stage::Pixel,
        "cs" | "ms" => Stage::Compute([8, 8, 1]),
        _ => Stage::Vertex,
    };
    let mut holes = Holes(0);
    match m.write_spirv(&shape, &Options { meet: true, ..Options::new(stage) }, &mut holes) {
        Ok(words) => {
            if holes.0 == 0 {
                all.push("needs nothing else".to_owned());
            }
            all.push(match faults(&words) {
                None => "valid".to_owned(),
                Some(f) => {
                    let line: String = f.lines().next().unwrap_or("").chars().map(|c| if c.is_ascii_digit() { '#' } else { c }).collect();
                    format!("INVALID: {}", line.replace("##", "#").replace("##", "#").replace("##", "#"))
                }
            });
        }
        Err(e) => all.push(format!("NOT WRITTEN: {e}")),
    }
    all
}

/// Every program of the title: how many graphs are taken, do what they did, and pass the validator. With
/// `SPIRV_CENSUS_HOST=rdna1` as translated for an RX 5000, its mesh programs as records too.
#[test]
fn the_titles_programs() {
    let Some(all) = corpus() else { return eprintln!("LARP_SHADER_CORPUS names no programs: skipped") };
    let rdna1 = std::env::var("SPIRV_CENSUS_HOST").is_ok_and(|v| v == "rdna1");
    if rdna1 {
        use crate::emit::half_check::CardHalf;
        crate::emit::set_host_amd(true);
        crate::emit::set_host_vendor(Some(0x1002));
        crate::emit::set_host_rdna2(true);
        crate::emit::set_host_rdna1(true);
        crate::emit::set_host_max_wave(64);
        crate::emit::set_host_native_half(true);
        crate::emit::set_host_half_convert(CardHalf::Remainder, CardHalf::All);
        crate::emit::set_host_half_adder(true);
        crate::emit::set_host_barycentrics(false);
        crate::emit::set_host_ray_queries(false);
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let total = std::sync::Mutex::new((Tally::new(), Vec::<String>::new()));
    std::thread::scope(|s| {
        for _ in 0..16 {
            std::thread::Builder::new()
                .stack_size(64 << 20)
                .spawn_scoped(s, || {
                    let seen = std::rc::Rc::new(RefCell::new(Vec::new()));
                    let to = seen.clone();
                    LOOK.with(|l| {
                        *l.borrow_mut() = Some(Box::new(move |m: &mut Module| {
                            let kind = m.kind().to_owned();
                            let mut sum = Counts::default();
                            let came = tried(m, &mut sum);
                            to.borrow_mut().push((kind, came, sum));
                        }));
                    });
                    let (mut tally, mut bad) = (Tally::new(), Vec::new());
                    while let Some(c) = all.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                        let translated = crate::emit::translate(c).is_ok();
                        if rdna1 {
                            let _ = crate::emit::translate_mesh_records(c);
                        }
                        let name = &blake3::hash(c).to_hex()[..16];
                        let modules = std::mem::take(&mut *seen.borrow_mut());
                        if !translated && modules.is_empty() {
                            *tally.entry(("-".into(), "not translated".into())).or_default() += 1;
                        }
                        let loops = loops_of(c);
                        for (kind, came, sum) in modules {
                            for (what, n) in [("modules", 1), ("loops in all", sum.loops), ("branches in all", sum.selections), ("flags in all", sum.flags)] {
                                *tally.entry((kind.clone(), what.into())).or_default() += n;
                            }
                            let than = loops.map_or("? loops of", |l| match sum.loops.cmp(&l) {
                                std::cmp::Ordering::Less => "fewer loops than",
                                std::cmp::Ordering::Equal => "the loops of",
                                std::cmp::Ordering::Greater => "more loops than",
                            });
                            *tally.entry((kind.clone(), format!("{than} the console's code"))).or_default() += 1;
                            for what in came {
                                if what.starts_with(|c: char| c.is_ascii_uppercase()) {
                                    bad.push(format!("{name} {kind} {what}"));
                                }
                                *tally.entry((kind.clone(), what)).or_default() += 1;
                            }
                        }
                    }
                    LOOK.with(|l| *l.borrow_mut() = None);
                    let mut t = total.lock().unwrap();
                    for (k, n) in tally {
                        *t.0.entry(k).or_default() += n;
                    }
                    t.1.extend(bad);
                })
                .unwrap();
        }
    });
    let (tally, mut bad) = total.into_inner().unwrap();
    println!("{} programs", all.len());
    for ((kind, what), n) in tally {
        println!("{kind} {n:6} {what}");
    }
    bad.sort();
    for b in bad.iter().take(40) {
        println!("{b}");
    }
    assert!(bad.is_empty(), "{} modules", bad.len());
}

/// The numbers of the instructions that take a result of OpUndef.
fn undefined_in(words: &[u32]) -> BTreeSet<u32> {
    let mut all = Vec::new();
    let mut at = 5;
    while at < words.len() {
        let n = (words[at] >> 16) as usize;
        all.push(&words[at..at + n]);
        at += n;
    }
    let none: BTreeSet<u32> = all.iter().filter(|i| i[0] & 0xFFFF == 1).map(|i| i[2]).collect();
    let mut takers = BTreeSet::new();
    // What the functions do, and constants made of others: elsewhere a number that is no id may be one of these.
    let body = all.iter().position(|i| i[0] & 0xFFFF == 54).unwrap_or(all.len());
    for (k, i) in all.iter().enumerate() {
        let op = i[0] & 0xFFFF;
        if op != 1 && (k >= body || op == 44) && i.iter().skip(1).any(|w| none.contains(w)) {
            takers.insert(op);
        }
    }
    takers
}

/// A vertex or pixel program by itself: each value in a place of its own, each attribute four floats of the first buffer.
fn drawn_alone(container: &[u8], stage: HwStage) -> Option<crate::emit::vulkan::Drawn> {
    use crate::emit::vulkan::{BEHIND_THE_LAST, Drawn, Element, Link};
    let c = crate::Container::parse(container).ok()?;
    let inputs = c.part(crate::FourCC::ISG1).map_or(Vec::new(), |p| crate::emit::signature(p.data).unwrap_or_default());
    let one = |e: &crate::emit::container::SigElement| Element {
        name: e.name.clone(), index: e.index, format: 2, slot: 0, offset: BEHIND_THE_LAST, per_instance: false, step: 0,
    };
    let fetch = || inputs.iter().filter(|e| e.kind == 0).map(one).collect();
    match stage {
        HwStage::Vs => Some(Drawn { link: Link::alone(container, false).ok()?, fetch: fetch(), ..Drawn::default() }),
        HwStage::Ps => Some(Drawn { link: Link::alone(container, true).ok()?, ..Drawn::default() }),
        _ => None,
    }
}

/// Every program of the title, its mesh programs as ones that write records, for an RX 5000 under Vulkan: written, or refused by name; what is written passes the validator and takes nothing undefined. `SPIRV_ONLY`: programs by the start of
/// their hash or digest, by commas. `SPIRV_OUT`: a folder their modules go to.
#[test]
fn the_titles_programs_for_vulkan() {
    use crate::emit::vulkan::{Refusal, Target, translate, translate_drawn};
    let Some(all) = corpus() else { return eprintln!("LARP_SHADER_CORPUS names no programs: skipped") };
    assert!(validator().is_some(), "no validator");
    let only: Vec<String> = std::env::var("SPIRV_ONLY").map(|v| v.split(',').map(str::to_owned).collect()).unwrap_or_default();
    let out = std::env::var_os("SPIRV_OUT").map(std::path::PathBuf::from);
    let set = |name: &str| std::env::var(name).is_ok();
    let target = Target { halves: set("SPIRV_HALVES"), keep_nans: if set("SPIRV_NANS") { 3 } else { 0 }, ..Target::RX_5000 };
    // (The push words of `RX_5000` end before the quad mask's.)
    let with_mask = Target { push_words: target.quad_mask_word + 1, ..target };
    let next = std::sync::atomic::AtomicUsize::new(0);
    let total = std::sync::Mutex::new((Tally::new(), Vec::<String>::new()));
    std::thread::scope(|s| {
        for _ in 0..24 {
            let run = || {
                let (mut tally, mut bad) = (Tally::new(), Vec::new());
                while let Some(c) = all.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let name = blake3::hash(c).to_hex()[..32].to_owned();
                    let digest: String = c[4..20].iter().map(|b| format!("{b:02x}")).collect();
                    if !only.is_empty() && !only.iter().any(|o| name.starts_with(o) || digest.starts_with(o)) {
                        continue;
                    }
                    let native = match crate::Container::parse(c).and_then(|c| crate::emit::translated_program(&c)) {
                        Ok(native) => native,
                        Err(why) => {
                            *tally.entry(("unknown".to_owned(), format!("not opened: {why}"))).or_default() += 1;
                            continue;
                        }
                    };
                    let kind = match native.stage {
                        HwStage::Cs => "compute",
                        HwStage::Ms => "mesh",
                        HwStage::Ps => "pixel",
                        HwStage::Vs => "vertex",
                        _ => continue,
                    };
                    let mut count = |what: String| *tally.entry((kind.to_owned(), what)).or_default() += 1;
                    count("programs".into());
                    let drawn = drawn_alone(c, native.stage);
                    // (A pixel program also with the quad mask, and with its first two colours as the sources of one blend.)
                    if let Some(d) = drawn.as_ref().filter(|_| kind == "pixel") {
                        let d = crate::emit::vulkan::Drawn { two_sources: true, masked: true, ..d.clone() };
                        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| translate_drawn(c, &with_mask, &d))) {
                            Ok(Ok(p)) => match faults(&p.words) {
                                _ if p.targets & !1 != 0 => bad.push(format!("{name} masked: TARGETS {:#x}", p.targets)),
                                Some(f) => bad.push(format!("{name} masked INVALID: {}", f.lines().take(2).collect::<Vec<_>>().join(" / "))),
                                None => count("valid with the mask and two sources".into()),
                            },
                            Ok(Err(why)) => count(format!("refused with the mask and two sources: {why}")),
                            Err(_) => bad.push(format!("{name} masked PANIC")),
                        }
                    }
                    let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match &drawn {
                        Some(d) => translate_drawn(c, &target, d),
                        None => translate(c, &target),
                    }));
                    let p = match done {
                        Ok(Ok(p)) => p,
                        Ok(Err(why)) => {
                            if !only.is_empty() {
                                println!("{name} {why}");
                            }
                            let who = if matches!(why, Refusal::Vulkan(_)) { "refused for Vulkan" } else { "refused" };
                            let why = why.to_string();
                            let why = why.strip_prefix("GFX10 code at ").and_then(|w| w.split_once(": ")).map_or(&why[..], |w| w.1);
                            count(who.into());
                            count(format!("{who}: {why}"));
                            continue;
                        }
                        Err(_) => {
                            bad.push(format!("{name} {digest} {kind} PANIC"));
                            continue;
                        }
                    };
                    count("written".into());
                    for op in undefined_in(&p.words) {
                        count(format!("something undefined goes into instruction {op}"));
                        // (A value no lane made on one way to a join: 245 is OpPhi.)
                        if op != 245 {
                            bad.push(format!("{name} {kind} UNDEFINED in {op}"));
                        }
                    }
                    if let Some(out) = &out {
                        let bytes: Vec<u8> = p.words.iter().flat_map(|w| w.to_le_bytes()).collect();
                        std::fs::write(out.join(format!("{name}.{digest}.{kind}.{}.spv", p.wave.unwrap_or(p.console_wave))), bytes).unwrap();
                    }
                    if let Some(f) = faults(&p.words) {
                        bad.push(format!("{name} {kind} INVALID: {}", f.lines().take(2).collect::<Vec<_>>().join(" / ")));
                    } else {
                        count("valid".into());
                    }
                }
                let mut t = total.lock().unwrap();
                for (k, n) in tally {
                    *t.0.entry(k).or_default() += n;
                }
                t.1.extend(bad);
            };
            std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(s, run).unwrap();
        }
    });
    let (tally, mut bad) = total.into_inner().unwrap();
    let mut all: Vec<_> = tally.into_iter().collect();
    all.sort_by_key(|((kind, _), n)| (kind.clone(), std::cmp::Reverse(*n)));
    for ((kind, what), n) in all {
        println!("{kind} {n:6} {what}");
    }
    bad.sort();
    for b in bad.iter().take(60) {
        println!("{b}");
    }
    assert!(bad.is_empty(), "{} programs", bad.len());
}

type Answers = Box<dyn FnMut(u64, &str, &[u64]) -> Option<Vec<u64>>>;

thread_local! {
    /// While set: what a run ([`Module::trace`]) gets from a call before anything else is asked.
    static ANSWERS: RefCell<Option<Answers>> = const { RefCell::new(None) };
}

pub(in crate::emit::bitcode) fn answered(number: u64, name: &str, args: &[u64]) -> Option<Vec<u64>> {
    ANSWERS.with_borrow_mut(|a| a.as_mut().and_then(|a| a(number, name, args)))
}

/// What the title's memory holds at `at`; the pages of zeros hold none.
fn held(at: u64) -> u32 {
    if (0x7F_FFC0_0000..0x7F_FFC0_2000).contains(&at) { 0 } else { (at as u32).wrapping_mul(0x9E37_79B1) | 1 }
}

/// Runs `body` as a compute program of one lane that has root constants in `s0..s3` and `v1..v4` and a buffer's descriptor in
/// `s[8:11]`: what it wrote, by address, and the addresses it read behind the descriptor.
fn ran(body: &[u32], constants: [u32; 4], descriptor: [u32; 4]) -> (Vec<(u64, u32)>, Vec<u64>) {
    use crate::native::{ComputeIo, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource};
    const TABLE: u32 = 0x9000_0100;
    // s_mov_b32 s5, 0; s_load_dwordx4 s[8:11], s[4:5], 0; v_mov_b32 v1..v4, s0..s3; the body; s_endpgm.
    let mut words = vec![0xBE85_0380, 0x3D << 26 | 2 << 18 | 8 << 6 | 2, 0x7D << 25];
    words.extend((0..4).map(|k| 0x7E00_0200 | (k + 1) << 17 | k));
    words.extend(body);
    words.push(0xBF81_0000);
    let param = |root, sgprs, user_data, slot| RootParam { root, table_offset_dwords: 0, sgprs, base_register: 0, user_data, slot };
    let native = NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 8,
        layout: vec![param(RootType::Constants, 4, 0, 0), param(RootType::Table, 1, 4, 1)],
        used: vec![UsedResource {
            kind: ResourceType::Uav,
            root: RootType::Table,
            table_offset_dwords: 0,
            lower_bound: 0,
            stride: 0,
            dwords: 4,
            user_data: 4,
            slot: 1,
        }],
        io: StageIo::Cs(ComputeIo { rsrc2: 5 << 1, threads: [1, 1, 1] }),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    };
    // The slot's second half: the same buffer without a stride, its size in bytes.
    let [lo, hi, records, format] = descriptor;
    let plain = match records.wrapping_mul((hi >> 16 & 0x3FFF).max(1)) {
        0 => [0; 4],
        bytes => [lo, hi & 0xFFFF, bytes, format | 3 << 28],
    };
    let seen = std::rc::Rc::new(RefCell::new((Vec::new(), Vec::new())));
    let to = seen.clone();
    LOOK.with(|l| {
        *l.borrow_mut() = Some(Box::new(move |m: &mut Module| {
            let to = to.clone();
            let answers = move |number: u64, name: &str, a: &[u64]| {
                let word = |at: u64| match at.checked_sub(u64::from(TABLE)) {
                    Some(k) if k < 16 => descriptor[k as usize / 4],
                    Some(k) if k < 32 => plain[k as usize / 4 - 4],
                    _ => held(at),
                };
                match name {
                    // (The highest set bit, counted from the top.)
                    "unaryBits.i32" if number == 33 => Some(vec![if a[0] == 0 { 0xFFFF_FFFF } else { u64::from((a[0] as u32).leading_zeros()) }]),
                    "binary.i32" if number == 39 => Some(vec![a[0].max(a[1])]),
                    "binary.i32" if number == 40 => Some(vec![a[0].min(a[1])]),
                    "vkPushed" => Some(vec![u64::from([constants[0], constants[1], constants[2], constants[3], TABLE][a[0] as usize])]),
                    "vkAddress" => Some(vec![if a[1] & 1 != 0 { a[0] } else { crate::emit::vulkan::ZEROS }]),
                    "rawBufferLoad.f32" | "rawBufferLoadNarrow" => {
                        let at = a[0] + a[1];
                        if !(u64::from(TABLE)..u64::from(TABLE) + 32).contains(&at) {
                            to.borrow_mut().1.push(at);
                        }
                        Some(match name {
                            "rawBufferLoad.f32" => (0..5).map(|k| u64::from(word(at + 4 * k))).collect(),
                            _ => vec![u64::from(word(at)) & ((1 << a[2]) - 1)],
                        })
                    }
                    "rawBufferStore.i32" => {
                        for k in (0..4).filter(|k| a[7] >> k & 1 != 0) {
                            to.borrow_mut().0.push((a[0] + a[1] + 4 * k, a[3 + k as usize] as u32));
                        }
                        Some(vec![0])
                    }
                    _ => None,
                }
            };
            ANSWERS.with(|x| *x.borrow_mut() = Some(Box::new(answers)));
            let end = m.trace(1, 40, &|_, _| None).1;
            ANSWERS.with(|x| *x.borrow_mut() = None);
            assert!(matches!(end, super::super::trace::End::Returned));
        }));
    });
    crate::emit::vulkan::tests::with(|| {
        let p = crate::ir::build(&native.code, native.wave64, native.vgprs).unwrap();
        let st = crate::structure::structure(&p).unwrap();
        let res = crate::resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
        let io = crate::io::raise(&p, &native).unwrap();
        let c = crate::Container { digest: [0; 16], version: (0, 0), size: 0, parts: Vec::new(), raw: &[] };
        let shader = crate::emit::emit(&c, &native, &p, &st, &io, &res).unwrap();
        assert!(shader.dxil.starts_with(b"SPIR"), "{}", String::from_utf8_lossy(&shader.dxil));
    });
    LOOK.with(|l| *l.borrow_mut() = None);
    let (written, read) = &*seen.borrow();
    (written.clone(), read.clone())
}

/// Loads and stores of a buffer go where the console's go; one past its end reads 0 and writes nothing, and so does every one
/// where the descriptor names no memory of the title's.
#[test]
fn buffers_end_where_the_consoles_do() {
    let mubuf = |op: u32, bits: u32, data: u32| [0x38 << 26 | op << 18 | bits, 0x80 << 24 | 2 << 16 | data << 8 | 1];
    let (idxen, offen) = (1 << 13, 1 << 12);
    // Dwords of a load, how it is addressed, and the offset in the code.
    let loads = [(0xC, 1, idxen, 4), (0xC, 1, offen, 0), (0xD, 2, offen, 0), (0xE, 4, offen, 0), (0xE, 4, idxen, 0), (0xC, 1, idxen | offen, 0), (0x8, 0, offen, 0)];
    // Address, stride, records.
    let buffers = [
        (0x41_2345_6700u64, 0u32, 64u32), (0x8000_0100, 0, 64), (0x7F_0000_0000, 16, 4), (0x41_0000_0000, 12, 5), (0x41_0000_0000, 0, 8), (0x41_0000_0000, 4, 0),
        (0x7000_0000, 0, 64), (0x90_0000_0000, 16, 4), (0, 0, 64), (0, 0, 0),
    ];
    let mut cases = 0;
    for (base, stride, records) in buffers {
        let good = (0x40_0000_0000..0x80_0000_0000).contains(&base) || (0x8000_0000..0x1_0000_0000).contains(&base);
        let (n, bytes) = if good { (records, u64::from(records) * u64::from(stride.max(1))) } else { (0, 0) };
        // (As the layer writes them, lgx-gpu's `buffer_view`: one without a stride counts bytes and is bounded by them alone
        // (OOB_SELECT 3), so that the number of an element does nothing; one with a stride counts elements.)
        let descriptor = [base as u32, (base >> 32) as u32 | stride << 16, records, if stride == 0 { 0x3001_6FAC } else { 0x1001_6FAC }];
        let near = [0u32, 4, 8, 12, 16, 20, 48, 52, 56, 60, 64, 1000, 0xFFFF_FFF0, 0xFFFF_FFFC];
        let places = [0u32, 1, 3, 4, 5, 6, 63, 64, 0x0FFF_FFFF, 0xFFFF_FFFF];
        for (op, count, how, fixed) in loads {
            for &x in if how == offen { &near[..] } else { &places[..] } {
                for &y in if how == idxen | offen { &near[..6] } else { &near[..1] } {
                    let index = if how & idxen != 0 { x } else { 0 };
                    let off = (if how == offen { x } else if how & offen != 0 { y } else { 0 }).wrapping_add(fixed);
                    let byte = index.wrapping_mul(stride).wrapping_add(off);
                    let size = if count == 0 { 1 } else { 4 * count };
                    // (A dword of an element that lies behind the buffer's end reads 0 too: no program reads what follows.)
                    let within = (how != idxen || stride == 0 || index < n) && u64::from(byte) + u64::from(size) <= bytes;
                    let what = format!("{base:#x} of {records} by {stride}, load {op:#x} {how:#x} at {x:#x}, {y:#x}");
                    // The load to v5 on, and its last dword to a buffer's start.
                    let body = [&mubuf(op, how | fixed, 5)[..], &mubuf(0x1C, 0, 5 + count.max(1) - 1)[..]].concat();
                    let (written, read) = ran(&body, [x, y, 0, 0], descriptor);
                    for at in read {
                        let zeros = (0x7F_FFC0_0000..0x7F_FFC0_2000).contains(&at);
                        assert!(zeros || good && (base..=base + bytes).contains(&at), "{what}: read {at:#x}");
                    }
                    let want = match (within, count) {
                        (false, _) => 0,
                        (_, 0) => held(base + u64::from(byte)) & 0xFF,
                        _ => held(base + u64::from(byte) + 4 * (u64::from(count) - 1)),
                    };
                    let stored = if bytes >= 4 { vec![(base, want)] } else { vec![] };
                    assert_eq!(written, stored, "{what}");
                    cases += 1;
                }
            }
        }
        // Stores.
        for x in places {
            let (written, _) = ran(&mubuf(0x1C, idxen | 4, 2), [x, 77, 0, 0], descriptor);
            let at = base + u64::from(x.wrapping_mul(stride).wrapping_add(4));
            let within = if stride == 0 { bytes >= 8 } else { x < n };
            assert_eq!(written, if within { vec![(at, 77)] } else { vec![] }, "{base:#x} of {records} by {stride}: a store at {x:#x}");
            cases += 1;
        }
    }
    assert!(cases > 1000, "{cases}");
}

/// A signature of elements (name, index, system value, register), each of four floats.
fn signature_of(all: &[(&str, u32, u32, u32)]) -> Vec<u8> {
    let (mut head, mut names) = (vec![all.len() as u32, 8], Vec::new());
    for &(name, index, value, row) in all {
        head.extend([0, 8 + 32 * all.len() as u32 + names.len() as u32, index, value, 3, row, 0x0F0F, 0]);
        names.extend([name.as_bytes(), &[0]].concat());
    }
    head.iter().flat_map(|w| w.to_le_bytes()).chain(names).collect()
}

/// A vertex buffer of the test: its address, stride, records and bytes, and what it holds from its first byte on.
#[derive(Clone, Copy)]
struct Vertices {
    at: u64,
    stride: u32,
    records: u32,
    bytes: u32,
    data: fn(u64) -> u8,
}

/// What a vertex program that gives its attribute ATTR2 as its position writes, for vertex 7 of a draw from vertex 5, or instance
/// 9 of one from instance 3; and the bytes read of the title's memory, from the first to behind the last.
fn fetched(layout: &[crate::emit::vulkan::Element], slot: u32, buffer: Vertices) -> ([u32; 4], Option<(u64, u64)>) {
    use crate::native::{NativeProgram, StageIo, Usage, VsInput};
    use crate::emit::vulkan::{Drawn, drawing};
    const TABLE: u64 = 0x42_0000_0100;
    // exp pos0 v4, v5, v6, v7 done; s_endpgm
    let words = [0xF800_08CFu32, 0x0706_0504, 0xBF81_0000];
    let native = NativeProgram {
        stage: HwStage::Vs,
        wave64: false,
        vgprs: 8,
        layout: Vec::new(),
        used: Vec::new(),
        io: StageIo::Vs { inputs: vec![VsInput { usage: Usage::Generic, row: 1, mask: 0xF, vgpr: 4 }], outputs: Vec::new() },
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    };
    let (takes, gives) = (signature_of(&[("ATTR", 0, 0, 0), ("ATTR", 2, 0, 1)]), signature_of(&[("SV_Position", 0, 1, 0)]));
    let part = |fourcc, data| crate::dxbc::Part { fourcc, offset: 0, data };
    let c = crate::Container {
        digest: [0; 16], version: (0, 0), size: 0, raw: &[],
        parts: vec![part(crate::FourCC::ISG1, &takes[..]), part(crate::FourCC::OSG1, &gives[..])],
    };
    let seen = std::rc::Rc::new(RefCell::new(([None; 4], None::<(u64, u64)>)));
    let to = seen.clone();
    LOOK.with(|l| {
        *l.borrow_mut() = Some(Box::new(move |m: &mut Module| {
            let to = to.clone();
            let answers = move |number: u64, name: &str, a: &[u64]| match name {
                "vkPushed" => Some(vec![[TABLE & 0xFFFF_FFFF, TABLE >> 32][a[0] as usize]]),
                "vkDraw" => Some(vec![[7, 9, 3][a[0] as usize]]),
                "vkAddress" => Some(vec![if a[1] & 1 != 0 { a[0] } else { crate::emit::vulkan::ZEROS }]),
                "rawBufferLoad.f32" => {
                    let at = a[0] + a[1];
                    let count = u64::from((a[3] as u32).count_ones());
                    let of_slot = |k: u64| (k == u64::from(slot)).then_some(());
                    let word = |at: u64| match at.wrapping_sub(TABLE) {
                        k if k < 512 => of_slot(k / 16).map_or(0, |()| {
                            [buffer.at as u32, (buffer.at >> 32) as u32 | buffer.stride << 16, buffer.records, 0][(k % 16 / 4) as usize]
                        }),
                        k if k < 640 => of_slot((k - 512) / 4).map_or(0, |()| buffer.bytes),
                        _ if (0x7F_FFC0_0000..0x7F_FFC0_2000).contains(&at) => 0,
                        _ => {
                            let seen = &mut to.borrow_mut().1;
                            let (from, end) = seen.unwrap_or((at, at));
                            *seen = Some((from.min(at), end.max(at + 4)));
                            u32::from_le_bytes([0, 1, 2, 3].map(|k| (buffer.data)((at + k).wrapping_sub(buffer.at))))
                        }
                    };
                    Some((0..5).map(|k| if k < count { u64::from(word(at + 4 * k)) } else { 0 }).collect())
                }
                _ if number == 131 => Some(vec![u64::from(widened(a[0] as u16).to_bits())]),
                "storeOutput.f32" => {
                    to.borrow_mut().0[a[2] as usize] = Some(a[3] as u32);
                    Some(vec![0])
                }
                _ => None,
            };
            ANSWERS.with(|x| *x.borrow_mut() = Some(Box::new(answers)));
            let end = m.trace(1, 40, &|_, _| None).1;
            ANSWERS.with(|x| *x.borrow_mut() = None);
            assert!(matches!(end, super::super::trace::End::Returned));
        }));
    });
    let drawn = Drawn { fetch: layout.to_vec(), ..Drawn::default() };
    crate::emit::vulkan::tests::with(|| drawing(&drawn, || {
        let p = crate::ir::build(&native.code, native.wave64, native.vgprs).unwrap();
        let st = crate::structure::structure(&p).unwrap();
        let res = crate::resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
        let io = crate::io::raise(&p, &native).unwrap();
        let shader = crate::emit::emit(&c, &native, &p, &st, &io, &res).unwrap();
        let (.., words) = crate::emit::vulkan::opened(&shader.dxil).unwrap();
        assert_eq!(faults(&words), None);
    }));
    LOOK.with(|l| *l.borrow_mut() = None);
    let (all, read) = *seen.borrow();
    (all.map(|x| x.expect("a whole position")), read)
}

/// The float a half stands for.
fn widened(h: u16) -> f32 {
    let (sign, e, m) = (if h >> 15 != 0 { -1.0 } else { 1.0 }, i32::from(h >> 10 & 31), f32::from(h & 0x3FF));
    sign * match e {
        0 => m * 2f32.powi(-24),
        31 => if m == 0.0 { f32::INFINITY } else { f32::NAN },
        _ => (1.0 + m / 1024.0) * 2f32.powi(e - 15),
    }
}

/// Every format of a vertex attribute gives what D3D12 says its bytes mean.
#[test]
fn attributes_are_read_as_their_formats_say() {
    use crate::emit::vulkan::Element;
    // Format, the bits of its channels from the lowest on, what they are (float, unorm, snorm, uint, sint).
    let all: &[(u32, &[u32], char)] = &[
        (2, &[32; 4], 'f'), (3, &[32; 4], 'u'), (4, &[32; 4], 'i'), (6, &[32; 3], 'f'), (7, &[32; 3], 'u'), (8, &[32; 3], 'i'),
        (10, &[16; 4], 'f'), (11, &[16; 4], 'n'), (12, &[16; 4], 'u'), (13, &[16; 4], 's'), (14, &[16; 4], 'i'),
        (16, &[32; 2], 'f'), (17, &[32; 2], 'u'), (18, &[32; 2], 'i'), (24, &[10, 10, 10, 2], 'n'), (25, &[10, 10, 10, 2], 'u'),
        (26, &[11, 11, 10], 'f'), (28, &[8; 4], 'n'), (30, &[8; 4], 'u'), (31, &[8; 4], 's'), (32, &[8; 4], 'i'),
        (34, &[16; 2], 'f'), (35, &[16; 2], 'n'), (36, &[16; 2], 'u'), (37, &[16; 2], 's'), (38, &[16; 2], 'i'),
        (41, &[32], 'f'), (42, &[32], 'u'), (43, &[32], 'i'), (49, &[8; 2], 'n'), (50, &[8; 2], 'u'), (51, &[8; 2], 's'), (52, &[8; 2], 'i'),
        (54, &[16], 'f'), (56, &[16], 'n'), (57, &[16], 'u'), (58, &[16], 's'), (59, &[16], 'i'),
        (61, &[8], 'n'), (62, &[8], 'u'), (63, &[8], 's'), (64, &[8], 'i'), (87, &[8; 4], 'n'),
    ];
    // Bytes without a pattern, the lowest and the highest codes.
    let contents: [fn(u64) -> u8; 4] = [|k| (k.wrapping_mul(0x9E37_79B1) >> 11) as u8, |_| 0, |_| 0xFF, |k| if k % 2 == 0 { 0 } else { 0x80 }];
    for &(format, bits, what) in all {
        for data in contents {
            let layout = [Element { name: "attr".into(), index: 2, format, slot: 3, offset: 8, per_instance: false, step: 0 }];
            let buffer = Vertices { at: 0x41_2345_6700, stride: 28, records: 20, bytes: 560, data };
            let (got, _) = fetched(&layout, 3, buffer);
            let code = (0..16).rev().fold(0u128, |all, k| all << 8 | u128::from(data(7 * 28 + 8 + k)));
            let mut at = 0;
            let mut want = [0, 0, 0, if matches!(what, 'u' | 'i') { 1 } else { 1f32.to_bits() }];
            for (k, &w) in bits.iter().enumerate() {
                let x = (code >> at) as u32 & (u32::MAX >> (32 - w));
                at += w;
                let signed = ((x << (32 - w)) as i32) >> (32 - w);
                let top = ((1u64 << (w - 1)) - 1) as f64;
                want[k] = match what {
                    'f' if w == 32 => x,
                    'f' => widened((if w == 16 { x } else { x << (15 - w) }) as u16).to_bits(),
                    'n' => ((f64::from(x) / ((1u64 << w) - 1) as f64) as f32).to_bits(),
                    's' => ((f64::from(signed) / top).max(-1.0) as f32).to_bits(),
                    'u' => x,
                    _ => signed as u32,
                };
            }
            if format == 87 {
                want.swap(0, 2);
            }
            for k in 0..4 {
                let (g, w) = (f32::from_bits(got[k]), f32::from_bits(want[k]));
                let same = got[k] == want[k] || !matches!(what, 'u' | 'i') && (g == w || g.is_nan() && w.is_nan());
                assert!(same, "format {format}, channel {k}: {:#x}, and not {:#x}", got[k], want[k]);
            }
        }
    }
}

/// An attribute is found by its name and number, advances as its element says, and is zeros where its buffer ends or is not there.
#[test]
fn attributes_are_read_from_where_the_layout_says() {
    use crate::emit::vulkan::{BEHIND_THE_LAST, Element};
    let e = |name: &str, index, format, slot, offset| Element { name: name.into(), index, format, slot, offset, per_instance: false, step: 0 };
    let data: fn(u64) -> u8 = |k| (k.wrapping_mul(0x9E37_79B1) >> 11) as u8 | 1;
    let word = |at: u64| u32::from_le_bytes([0, 1, 2, 3].map(|k| data(at + k)));
    let base = 0x41_2345_6700u64;
    let buffer = Vertices { at: base, stride: 32, records: 10, bytes: 320, data };
    let four = |at: u64| [0, 4, 8, 12].map(|k| word(at + k));
    // Behind the slot's elements before it, each at a multiple of its channels' size: 1 byte, then 2, then 4.
    let behind = [
        e("A", 0, 61, 2, BEHIND_THE_LAST), e("B", 0, 2, 1, BEHIND_THE_LAST), e("C", 0, 54, 2, BEHIND_THE_LAST), e("Attr", 2, 2, 2, BEHIND_THE_LAST),
    ];
    assert_eq!(fetched(&behind, 2, buffer), (four(7 * 32 + 4), Some((base + 7 * 32 + 4, base + 7 * 32 + 20))));
    // By instances: every one, every fourth ((9 - 3) / 4 is 1), and never.
    for (step, at) in [(1, 9), (4, 4), (0, 3)] {
        let by = Element { per_instance: true, step, ..e("ATTR", 2, 2, 0, 0) };
        assert_eq!(fetched(&[by], 0, buffer).0, four(at * 32), "every {step}");
    }
    // Another number; no element at all.
    assert_eq!(fetched(&[e("ATTR", 1, 2, 0, 0)], 0, buffer), ([0; 4], None));
    assert_eq!(fetched(&[], 0, buffer), ([0; 4], None));
    let one = [e("ATTR", 2, 2, 0, 16)];
    let zeros = ([0; 4], None);
    // The last record there is, and one too few; the last byte there is, and one too few.
    assert_eq!(fetched(&one, 0, Vertices { records: 8, bytes: 256, ..buffer }).0, four(7 * 32 + 16));
    assert_eq!(fetched(&one, 0, Vertices { records: 7, ..buffer }), zeros);
    assert_eq!(fetched(&one, 0, Vertices { bytes: 255, ..buffer }), zeros);
    // No stride: every vertex the same. No buffer; one where the title has no memory.
    assert_eq!(fetched(&one, 0, Vertices { stride: 0, records: 320, ..buffer }).0, four(16));
    assert_eq!(fetched(&one, 0, Vertices { at: 0, stride: 0, records: 0, bytes: 0, data }), zeros);
    assert_eq!(fetched(&one, 0, Vertices { at: 0x10_0000_0000, ..buffer }), zeros);
}

/// The Vulkan key tells programs and targets apart.
#[test]
fn a_target_has_a_key_of_its_own() {
    use crate::emit::vulkan::{Target, key};
    let t = Target::RX_5000;
    assert_eq!(key(b"one", &t), key(b"one", &t));
    assert_ne!(key(b"one", &t), key(b"two", &t));
    assert_ne!(key(b"one", &t), key(b"one", &Target { resource_base: 0x9000_0000, ..t }));
}
