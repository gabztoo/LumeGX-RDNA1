//! Lane conditions lowered without what the path has settled ([`super::path_conditions`])
//! against the whole conditions: the same program both ways, each lane's run compared.

use std::cell::{Cell, RefCell};
use std::fmt::Write as _;

use super::bitcode::Module;
use super::bitcode::trace::End;
use super::{TEST_PATH_CONDITIONS, translate};

#[path = "../../tests/page_boundaries/page_boundary_input.rs"]
mod page_boundary_input;
use page_boundary_input::boundary_container;

pub(super) type Runs = Vec<(Vec<u64>, End)>;
type Runner = Box<dyn Fn(&Module) -> Runs>;

thread_local! {
    static RUNNER: RefCell<Option<Runner>> = const { RefCell::new(None) };
    static RUNS: RefCell<Runs> = const { RefCell::new(Vec::new()) };
}

/// A module as it is written (`Shader::finish`): the last one is the program's.
pub(super) fn made(m: &Module) {
    RUNNER.with(|r| {
        if let Some(run) = &*r.borrow() {
            RUNS.replace(run(m));
        }
    });
}

/// `run` of the last module `make` writes.
pub(super) fn of_module(run: impl Fn(&Module) -> Runs + 'static, make: impl FnOnce()) -> Runs {
    RUNNER.replace(Some(Box::new(run)));
    RUNS.take();
    make();
    RUNNER.replace(None);
    RUNS.take()
}

/// `container` translated, and `run` of what came of it.
fn runs(container: &[u8], reduced: bool, run: Runner) -> Option<(Runs, usize)> {
    TEST_PATH_CONDITIONS.set(Some(reduced));
    RUNNER.replace(Some(run));
    RUNS.take();
    let r = translate(container);
    RUNNER.replace(None);
    TEST_PATH_CONDITIONS.set(None);
    r.ok().map(|s| (RUNS.take(), s.dxil.len()))
}

// ---- programs made at random ----

const EXEC: u32 = 126;
const VCC: u32 = 106;
/// The lanes no kill and no early end has taken.
const LIVE: u32 = 8;

fn sop1(op: u32, dst: u32, src: u32) -> u32 {
    0xBE80_0000 | dst << 16 | op << 8 | src
}
fn sop2(op: u32, dst: u32, a: u32, b: u32) -> u32 {
    0x8000_0000 | op << 23 | dst << 16 | b << 8 | a
}
fn vop2(op: u32, dst: u32, src0: u32, v1: u32) -> u32 {
    op << 25 | dst << 17 | v1 << 9 | src0
}
const AND: u32 = 0x0E;
const OR: u32 = 0x10;
const XOR: u32 = 0x12;
const ANDN2: u32 = 0x14;
const MOV: u32 = 0x03;
const AND_SAVE: u32 = 0x3C;
const OR_SAVE: u32 = 0x3D;
const EXECZ: u32 = 8;
const EXECNZ: u32 = 9;
const V: u32 = 256;

enum Stmt {
    /// `acc = (acc + k) ^ bit`-like work in the lanes that are here.
    Work(u32),
    /// A store the lanes here make.
    Store,
    /// On a bit of the input (moved on by the innermost loop's count): then, else.
    If(u32, Vec<Stmt>, Option<Vec<Stmt>>),
    Loop(Vec<Stmt>),
    /// Leaves the innermost loop on a bit.
    Break(u32),
    /// Leaves the program on a bit, as a kill does.
    Kill(u32),
    /// `acc` picked by a mask of a bit.
    Pick(u32, u32),
}

struct Rng(u64);
impl Rng {
    fn next(&mut self, n: u32) -> u32 {
        self.0 = self.0.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(0x1405_7B7E_F767_814F);
        ((self.0 >> 33) % u64::from(n)) as u32
    }
    fn body(&mut self, depth: u32, in_loop: bool, left: &mut u32) -> Vec<Stmt> {
        let n = 1 + self.next(3);
        (0..n)
            .map(|_| {
                if *left == 0 || depth == 0 {
                    return Stmt::Work(1 + self.next(60));
                }
                *left -= 1;
                match self.next(10) {
                    0..=3 => {
                        let then = self.body(depth - 1, in_loop, left);
                        let other = (self.next(3) != 0).then(|| self.body(depth - 1, in_loop, left));
                        Stmt::If(self.next(BITS), then, other)
                    }
                    4 if !in_loop || self.next(3) == 0 => Stmt::Loop(self.body(depth - 1, true, left)),
                    5 | 6 if in_loop => Stmt::Break(self.next(BITS)),
                    7 => Stmt::Kill(self.next(BITS)),
                    8 => Stmt::Pick(self.next(BITS), 1 + self.next(60)),
                    9 => Stmt::Store,
                    _ => Stmt::Work(1 + self.next(60)),
                }
            })
            .collect()
    }
}

/// Bits of the input a condition may read: every value of them is tried.
const BITS: u32 = 7;
const ROUNDS: u32 = 3;

/// The console's code for a program, as its compiler lays out lane masks. v0 the input, v3
/// what is worked on, v4 the innermost loop's count.
#[derive(Default)]
struct Asm {
    code: Vec<u32>,
    masks: u32,
}

impl Asm {
    fn mask(&mut self) -> u32 {
        self.masks += 1;
        LIVE + self.masks
    }
    /// VCC = the bit `k`, moved on by the loop's count.
    fn test(&mut self, k: u32) {
        self.code.extend([
            vop2(0x25, 5, 128 + k, 4),    // v5 = k + v4
            vop2(0x25, 5, 128, 5),
            vop2(0x16, 6, V + 5, 0),      // v6 = v0 >> v5
            vop2(0x1B, 6, 129, 6),        // v6 &= 1
            0x7C00_0000 | 0xC5 << 17 | 6 << 9 | 128, // vcc = v6 != 0
        ]);
    }
    fn branch(&mut self, op: u32) -> usize {
        self.code.push(0xBF80_0000 | op << 16);
        self.code.len() - 1
    }
    fn land(&mut self, at: usize) {
        let by = self.code.len() - at - 1;
        self.code[at] |= by as u32;
    }
    fn store(&mut self) {
        self.code.extend([vop1_mov(1, 2), vop1_mov(2, 3)]);
        self.code.extend([0xDC00_8000 | 0x1C << 18, 125 << 16 | 3 << 8 | 1]);
    }
    fn body(&mut self, all: &[Stmt], broken: Option<u32>) {
        for s in all {
            match s {
                Stmt::Work(k) => self.code.extend([vop2(0x25, 3, 128 + k, 3), vop2(0x1A, 7, 129, 3), vop2(0x1D, 3, V + 7, 3)]),
                Stmt::Store => self.store(),
                Stmt::Pick(k, by) => {
                    self.test(*k);
                    self.code.extend([vop2(0x25, 7, 128 + by, 3), vop2(0x01, 3, V + 3, 7)]);
                }
                Stmt::If(k, then, other) => {
                    let saved = self.mask();
                    self.test(*k);
                    self.code.push(sop1(AND_SAVE, saved, VCC));
                    if let Some(other) = other {
                        self.code.push(sop2(XOR, saved, EXEC, saved));
                        let skip = self.branch(EXECZ);
                        self.body(then, broken);
                        self.land(skip);
                        // the lanes of the other side, less those that left on this one
                        self.code.extend([sop1(OR_SAVE, saved, saved), sop2(XOR, EXEC, EXEC, saved)]);
                        self.off(broken);
                        let skip = self.branch(EXECZ);
                        self.body(other, broken);
                        self.land(skip);
                    } else {
                        let skip = self.branch(EXECZ);
                        self.body(then, broken);
                        self.land(skip);
                    }
                    self.code.push(sop2(OR, EXEC, EXEC, saved));
                    self.off(broken);
                }
                Stmt::Loop(inner) => {
                    let (saved, gone, count) = (self.mask(), self.mask(), 10 + self.masks);
                    self.code.extend([sop1(MOV, saved, EXEC), sop1(MOV, gone, 128), vop1_mov(count, V + 4), vop1_mov(4, 128)]);
                    let head = self.code.len();
                    self.body(inner, Some(gone));
                    self.code.push(vop2(0x25, 4, 129, 4));
                    // the lanes past the last round leave
                    self.code.push(0x7C00_0000 | 0xC1 << 17 | 4 << 9 | (128 + ROUNDS - 1)); // 2 < v4
                    self.code.extend([sop2(OR, gone, gone, VCC), sop2(ANDN2, EXEC, EXEC, VCC)]);
                    let back = self.branch(EXECNZ);
                    let by = head as i64 - back as i64 - 1;
                    self.code[back] |= by as u32 & 0xFFFF;
                    self.code.push(sop2(AND, EXEC, saved, LIVE));
                    if let Some(g) = broken {
                        self.code.push(sop2(ANDN2, EXEC, EXEC, g));
                    }
                    self.code.push(vop1_mov(4, V + count));
                }
                Stmt::Break(k) => {
                    let gone = broken.expect("in a loop");
                    self.test(*k);
                    self.code.extend([sop2(AND, VCC, VCC, EXEC), sop2(OR, gone, gone, VCC), sop2(ANDN2, EXEC, EXEC, VCC)]);
                }
                Stmt::Kill(k) => {
                    self.test(*k);
                    self.code.extend([sop2(AND, VCC, VCC, EXEC), sop2(ANDN2, LIVE, LIVE, VCC), sop2(ANDN2, EXEC, EXEC, VCC)]);
                }
            }
        }
    }
    /// Lanes that left inside a branch stay out behind it.
    fn off(&mut self, broken: Option<u32>) {
        self.code.push(sop2(AND, EXEC, EXEC, LIVE));
        if let Some(g) = broken {
            self.code.push(sop2(ANDN2, EXEC, EXEC, g));
        }
    }
}

fn vop1_mov(dst: u32, src: u32) -> u32 {
    0x7E00_0200 | dst << 17 | src
}

/// What the program means, for one lane: the values it stores.
struct Meant {
    x: u32,
    acc: u32,
    count: u32,
    stores: Vec<u32>,
}

#[derive(PartialEq)]
enum Went {
    On,
    Broke,
    Killed,
}

impl Meant {
    fn bit(&self, k: u32) -> bool {
        self.x >> ((k + self.count) & 31) & 1 != 0
    }
    fn body(&mut self, all: &[Stmt]) -> Went {
        for s in all {
            match s {
                Stmt::Work(k) => {
                    self.acc = self.acc.wrapping_add(*k);
                    self.acc ^= self.acc << 1;
                }
                Stmt::Store => self.stores.push(self.acc),
                Stmt::Pick(k, by) => {
                    if self.bit(*k) {
                        self.acc = self.acc.wrapping_add(*by);
                    }
                }
                Stmt::If(k, then, other) => {
                    let way = if self.bit(*k) { Some(then) } else { other.as_ref() };
                    let went = way.map_or(Went::On, |w| self.body(w));
                    if went != Went::On {
                        return went;
                    }
                }
                Stmt::Loop(inner) => {
                    let before = std::mem::take(&mut self.count);
                    loop {
                        match self.body(inner) {
                            Went::Killed => return Went::Killed,
                            Went::Broke => break,
                            Went::On => {}
                        }
                        self.count += 1;
                        if self.count >= ROUNDS {
                            break;
                        }
                    }
                    self.count = before;
                }
                Stmt::Break(k) => {
                    if self.bit(*k) {
                        return Went::Broke;
                    }
                }
                Stmt::Kill(k) => {
                    if self.bit(*k) {
                        return Went::Killed;
                    }
                }
            }
        }
        Went::On
    }
}

fn show(all: &[Stmt], out: &mut String) {
    for s in all {
        let _ = match s {
            Stmt::Work(k) => write!(out, "w{k} "),
            Stmt::Store => write!(out, "store "),
            Stmt::Pick(k, _) => write!(out, "pick{k} "),
            Stmt::Break(k) => write!(out, "break{k} "),
            Stmt::Kill(k) => write!(out, "kill{k} "),
            Stmt::Loop(b) => {
                out.push_str("loop{");
                show(b, out);
                write!(out, "}} ")
            }
            Stmt::If(k, a, b) => {
                let _ = write!(out, "if{k}{{");
                show(a, out);
                if let Some(b) = b {
                    out.push_str("}else{");
                    show(b, out);
                }
                write!(out, "}} ")
            }
        };
    }
}

/// Small programs of nested branches, loops, breaks and kills, every value of the bits they
/// branch on: each lane does the same with its conditions reduced as with them whole.
#[test]
fn a_lane_does_the_same_with_its_conditions_reduced() {
    thread_local!(static STORED: RefCell<Vec<Vec<u32>>> = const { RefCell::new(Vec::new()) });
    // (programs this small never save what a changed program is worth)
    crate::structure::TEST_MIN_SAVED.set(1);
    let (mut translated, mut shorter) = (0, 0);
    for seed in 0..400u64 {
        let mut rng = Rng(seed * 977 + 5);
        let mut left = 9;
        let program = rng.body(4, false, &mut left);
        let mut asm = Asm::default();
        asm.code.extend([sop1(MOV, LIVE, EXEC), vop1_mov(3, V), vop1_mov(4, 128)]);
        asm.body(&program, None);
        asm.store();
        asm.code.push(0xBF81_0000);
        if asm.masks > 90 || asm.code.len() > 0x7000 {
            continue;
        }
        let container = boundary_container(&asm.code, 128, 4 << 1, [32, 1, 1]);
        let run = || -> Runner {
            Box::new(|m| {
                (0..1u64 << BITS)
                    .map(|x| {
                        STORED.with(|s| s.borrow_mut().push(Vec::new()));
                        m.trace(1, 200, &|name, args| {
                            if name.starts_with("rawBufferStore") {
                                STORED.with(|s| s.borrow_mut().last_mut().expect("a run").push(args[3] as u32));
                            }
                            name.starts_with("threadId").then_some(x)
                        })
                    })
                    .collect()
            })
        };
        let mut text = String::new();
        show(&program, &mut text);
        STORED.take();
        let Some((whole, long)) = runs(&container, false, run()) else { continue };
        let stored_whole = STORED.take();
        let (reduced, short) = runs(&container, true, run()).unwrap_or_else(|| panic!("{seed}: only whole: {text}"));
        let stored = STORED.take();
        translated += 1;
        shorter += usize::from(short < long);
        assert_eq!(whole.len(), reduced.len());
        for x in 0..whole.len() {
            assert_eq!(whole[x], reduced[x], "program {seed}, input {x:#b}: {text}");
            assert_eq!(whole[x].1, End::Returned);
            let mut meant = Meant { x: x as u32, acc: x as u32, count: 0, stores: Vec::new() };
            if meant.body(&program) != Went::Killed {
                meant.stores.push(meant.acc);
            }
            // (a store's guard may be a branch or an address of nowhere: only the values)
            let last = |all: &[Vec<u32>]| all[all.len() - whole.len() + x].clone();
            assert_eq!(last(&stored), last(&stored_whole));
            assert_eq!(last(&stored), meant.stores, "program {seed}, input {x:#b}: {text}");
        }
    }
    eprintln!("{translated} programs translated, {shorter} shorter");
    assert!(translated > 300, "{translated}");
    assert!(shorter > 50, "{shorter}");
}

/// Every program of a list of containers (`TEST_PROGRAMS`, a text file of paths), run
/// both ways in lanes with made-up inputs. `--ignored`, with the title's programs.
#[test]
#[ignore = "needs a list of containers in TEST_PROGRAMS"]
fn the_titles_programs_do_the_same_with_their_conditions_reduced() {
    let list = std::fs::read_to_string(std::env::var("TEST_PROGRAMS").expect("TEST_PROGRAMS")).expect("the list");
    let paths: Vec<&str> = list.lines().filter(|l| !l.trim().is_empty()).collect();
    let lanes: u64 = std::env::var("TEST_LANES").ok().and_then(|v| v.parse().ok()).unwrap_or(32);
    let next = std::sync::atomic::AtomicUsize::new(0);
    // programs run, lanes compared, lanes stuck, outside operations compared
    let sums = std::sync::Mutex::new([0u64; 4]);
    let wrong = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|sc| {
        for _ in 0..6 {
            sc.spawn(|| {
                thread_local!(static LANES: Cell<u64> = const { Cell::new(0) });
                LANES.set(lanes);
                super::set_host_amd(true);
                loop {
                    let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(path) = paths.get(at) else { break };
                    let bytes = std::fs::read(path).expect("a container");
                    let run = || -> Runner { Box::new(|m| (0..LANES.get()).map(|s| m.trace(s * 31 + 7, 100, &|_, _| None)).collect()) };
                    let (a, b) = (runs(&bytes, false, run()), runs(&bytes, true, run()));
                    let (Some((a, _)), Some((b, _))) = (a, b) else { continue };
                    let mut s = [1, 0, 0, 0];
                    for (n, (a, b)) in a.iter().zip(&b).enumerate() {
                        if a.1 == End::Stuck || b.1 == End::Stuck {
                            s[2] += 1;
                        } else {
                            s[1] += 1;
                            s[3] += a.0.len() as u64;
                            if a != b {
                                wrong.lock().unwrap().push(format!("{path} lane {n}: {} and {} operations", a.0.len(), b.0.len()));
                                break;
                            }
                        }
                    }
                    let mut all = sums.lock().unwrap();
                    for (t, s) in all.iter_mut().zip(s) {
                        *t += s;
                    }
                }
            });
        }
    });
    let wrong = wrong.into_inner().unwrap();
    eprintln!("programs, lanes compared, lanes stuck, operations: {:?}; different: {}", sums.into_inner().unwrap(), wrong.len());
    assert!(wrong.is_empty(), "{:#?}", &wrong[..wrong.len().min(20)]);
}

/// Every program of such a list with one part of `parts` (`TEST_PART`: `car`, `kill`, `alike`) and
/// as it was: each lane asks the outside for the same in the same order. `--ignored`, as above.
#[test]
#[ignore = "needs a list of containers in TEST_PROGRAMS"]
fn the_titles_programs_do_the_same_with_a_part() {
    use super::parts::Part;
    let part = match std::env::var("TEST_PART").as_deref() {
        Ok("car") => Part::CarExits,
        Ok("kill") => Part::KillSplits,
        Ok("alike") => Part::AlikeReads,
        Ok("walk") => Part::LightWalk,
        p => panic!("TEST_PART: {p:?}"),
    };
    let list = std::fs::read_to_string(std::env::var("TEST_PROGRAMS").expect("TEST_PROGRAMS")).expect("the list");
    let paths: Vec<&str> = list.lines().filter(|l| !l.trim().is_empty()).collect();
    let lanes: u64 = std::env::var("TEST_LANES").ok().and_then(|v| v.parse().ok()).unwrap_or(32);
    let next = std::sync::atomic::AtomicUsize::new(0);
    // (a loop on made-up numbers may go round until its limit)
    let most: u32 = std::env::var("TEST_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(600);
    // programs run, lanes compared, lanes stuck, outside operations compared; lanes not killed or
    // over at once (four operations or more), programs with one
    let sums = std::sync::Mutex::new([0u64; 6]);
    let wrong = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|sc| {
        for _ in 0..6 {
            sc.spawn(|| {
                thread_local!(static LANES: Cell<u64> = const { Cell::new(0) });
                LANES.set(lanes);
                super::set_host_amd(true);
                loop {
                    let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(path) = paths.get(at) else { break };
                    let bytes = std::fs::read(path).expect("a container");
                    let run = || -> Runner { Box::new(move |m| (0..LANES.get()).map(|s| m.trace(s * 31 + 7, most, &|_, _| None)).collect()) };
                    let split = |on: bool| {
                        super::parts::TEST_PART.set(Some(on.then_some(part)));
                        let r = runs(&bytes, true, run());
                        super::parts::TEST_PART.set(None);
                        r
                    };
                    let (a, b) = (split(false), split(true));
                    let (Some((a, _)), Some((b, _))) = (a, b) else { continue };
                    let mut s = [1, 0, 0, 0, 0, 0];
                    for (n, (a, b)) in a.iter().zip(&b).enumerate() {
                        if a.1 == End::Stuck || b.1 == End::Stuck {
                            s[2] += 1;
                        } else {
                            s[1] += 1;
                            s[3] += a.0.len() as u64;
                            s[4] += u64::from(a.0.len() >= 4);
                            s[5] = u64::from(s[4] > 0);
                            if a != b {
                                wrong.lock().unwrap().push(format!("{path} lane {n}: {} and {} operations", a.0.len(), b.0.len()));
                                break;
                            }
                        }
                    }
                    let mut all = sums.lock().unwrap();
                    for (t, s) in all.iter_mut().zip(s) {
                        *t += s;
                    }
                }
            });
        }
    });
    let wrong = wrong.into_inner().unwrap();
    eprintln!("programs, lanes compared, lanes stuck, operations, lanes to the end, programs with one: {:?}; different: {}", sums.into_inner().unwrap(), wrong.len());
    assert!(wrong.is_empty(), "{:#?}", &wrong[..wrong.len().min(20)]);
}

/// The first-lane reads left out of the programs of such a list (`TEST_PART`: `alike`, `loop`) read
/// what every lane of a wave holds alike: waves of 16 lanes, each with inputs of its own. (The test
/// above runs lanes alone, where a first-lane read is always the lane's own value.) `--ignored`.
#[test]
#[ignore = "needs a list of containers in TEST_PROGRAMS"]
fn reads_left_out_are_alike_in_the_lanes_of_a_wave() {
    use super::bitcode::{lanes::LEFT_OUT, trace::Together};
    use super::parts::{Part, TEST_PART};
    let part = if std::env::var("TEST_PART").is_ok_and(|p| p == "loop") { Part::LoopExits } else { Part::AlikeReads };
    let list = std::fs::read_to_string(std::env::var("TEST_PROGRAMS").expect("TEST_PROGRAMS")).expect("the list");
    let paths: Vec<&str> = list.lines().filter(|l| !l.trim().is_empty()).collect();
    let waves: u64 = std::env::var("TEST_LANES").ok().and_then(|v| v.parse().ok()).unwrap_or(8);
    let next = std::sync::atomic::AtomicUsize::new(0);
    // programs, reads left out, those a lane came to, operands compared with the first lane's
    let sums = std::sync::Mutex::new([0u64; 3]);
    let wrong = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|sc| {
        for _ in 0..6 {
            sc.spawn(|| {
                thread_local!(static SEEN: RefCell<([u64; 3], usize)> = const { RefCell::new(([0; 3], 0)) });
                super::set_host_amd(true);
                LEFT_OUT.replace(Some(Box::new(move |m, reads| {
                    let mut s = ([1, reads.len() as u64, 0], 0);
                    for wave in 0..waves {
                        let mut w = Together::looking_at(m, &reads);
                        for _ in 0..16 {
                            w.run(m, wave * 977 + 13, 600);
                        }
                        s.0[2] += w.compared;
                        s.1 += w.differ.len();
                    }
                    SEEN.set(s);
                })));
                while let Some(path) = paths.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let bytes = std::fs::read(path).expect("a container");
                    SEEN.take();
                    TEST_PART.set(Some(Some(part)));
                    let _ = translate(&bytes);
                    TEST_PART.set(None);
                    let (s, differ) = SEEN.take();
                    if differ > 0 {
                        wrong.lock().unwrap().push(format!("{path}: {differ} of {}", s[2]));
                    }
                    for (t, s) in sums.lock().unwrap().iter_mut().zip(s) {
                        *t += s;
                    }
                }
                LEFT_OUT.replace(None);
            });
        }
    });
    let wrong = wrong.into_inner().unwrap();
    eprintln!("programs with reads left out, reads, operands compared: {:?}; programs that differ: {}", sums.into_inner().unwrap(), wrong.len());
    assert!(wrong.is_empty(), "{:#?}", &wrong[..wrong.len().min(20)]);
}

/// Pixel programs with the lanes past the loop limit sent out by the loop's own exit against
/// those with a discard for them: every lane that is not discarded does the same
/// (`TEST_PROGRAMS`, as above).
#[test]
#[ignore = "needs a list of containers in TEST_PROGRAMS"]
fn only_lanes_past_the_limit_leave_a_loop_otherwise() {
    use super::parts::{Part, TEST_PART};
    let list = std::fs::read_to_string(std::env::var("TEST_PROGRAMS").expect("TEST_PROGRAMS")).expect("the list");
    let paths: Vec<&str> = list.lines().filter(|l| !l.trim().is_empty()).collect();
    let lanes: u64 = std::env::var("TEST_LANES").ok().and_then(|v| v.parse().ok()).unwrap_or(32);
    let next = std::sync::atomic::AtomicUsize::new(0);
    // programs changed, those left without a discard; lanes alike, discarded before and not now
    let sums = std::sync::Mutex::new([0u64; 4]);
    let wrong = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|sc| {
        for _ in 0..6 {
            sc.spawn(|| {
                thread_local!(static GONE: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) });
                thread_local!(static CALLS: Cell<bool> = const { Cell::new(false) });
                super::set_host_amd(true);
                while let Some(path) = paths.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let bytes = std::fs::read(path).expect("a container");
                    let both = [false, true].map(|on| {
                        TEST_PART.set(Some(on.then_some(Part::LoopExits)));
                        GONE.take();
                        let run: Runner = Box::new(move |m| {
                            CALLS.set(m.calls("dx.op.discard"));
                            GONE.take();
                            (0..lanes)
                                .map(|s| {
                                    GONE.with(|g| g.borrow_mut().push(false));
                                    m.trace(s * 31 + 7, 600, &|name, _| {
                                        if name.starts_with("discard") {
                                            GONE.with(|g| *g.borrow_mut().last_mut().expect("a run") = true);
                                        }
                                        None
                                    })
                                })
                                .collect()
                        });
                        let r = runs(&bytes, true, run);
                        TEST_PART.set(None);
                        r.map(|(r, size)| (r, size, GONE.take(), CALLS.get()))
                    });
                    let [Some(a), Some(b)] = both else { continue };
                    if (a.1, a.3) == (b.1, b.3) && a.0 == b.0 {
                        continue;
                    }
                    let mut s = [1, u64::from(a.3 && !b.3), 0, 0];
                    for n in 0..a.0.len() {
                        if a.0[n] == b.0[n] {
                            s[2] += 1;
                        } else if a.2[n] {
                            s[3] += 1;
                        } else if a.0[n].1 == End::Returned {
                            wrong.lock().unwrap().push(format!("{path} lane {n}"));
                            break;
                        }
                    }
                    let mut all = sums.lock().unwrap();
                    for (t, s) in all.iter_mut().zip(s) {
                        *t += s;
                    }
                }
            });
        }
    });
    let wrong = wrong.into_inner().unwrap();
    eprintln!("programs changed, without a discard now; lanes alike, no longer discarded: {:?}; different: {}", sums.into_inner().unwrap(), wrong.len());
    assert!(wrong.is_empty(), "{:#?}", &wrong[..wrong.len().min(20)]);
}

/// A mesh program's records with its 16-bit outputs two to a dword give the draw's vertex
/// shader the same bits for every output of every corner as with a dword each
/// (`TEST_PROGRAMS`, as above): the group's lanes run one after the other into one
/// record, then the vertex shader of a pixel program that reads everything reads it.
#[test]
#[ignore = "needs a list of containers in TEST_PROGRAMS"]
fn records_with_shared_dwords_draw_the_same() {
    use super::mesh_records::{TEST_HALVES, records_vs};
    use std::collections::HashMap;
    use std::rc::Rc;
    // (where no address a program makes up falls)
    const PLACE: u64 = 0x3512_0000;
    type Record = Rc<RefCell<HashMap<u64, u64>>>;
    // What memory answers: where the records are (every load of byte 0), what they hold.
    fn memory(record: &Record, name: &str, args: &[u64], id: &[(&str, u64)]) -> Option<u64> {
        if let Some(&(_, x)) = id.iter().find(|(n, _)| name.starts_with(n)) {
            return Some(x);
        }
        if name.starts_with("rawBufferStore") && (PLACE..PLACE + 0x10_0000).contains(&args[1]) {
            for (k, &v) in args[3..7].iter().enumerate().filter(|(k, _)| args[7] >> k & 1 != 0) {
                record.borrow_mut().insert(args[1] + 4 * k as u64, v);
            }
        }
        if name.starts_with("rawBufferLoad.f32") {
            let held = record.borrow().get(&args[1]).copied();
            // (a place of the record nothing wrote holds nought; the title's memory, anything)
            if args[1] == 0 {
                return Some(PLACE);
            }
            // (bits that mean something as counts and fields too, where a made-up float has nought)
            let any = args[1].wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32;
            return Some(held.unwrap_or(if (PLACE..PLACE + 0x10_0000).contains(&args[1]) { 0 } else { any }));
        }
        None
    }
    /// The bits of each output of each corner, by the vertex shader's own output calls, and
    /// the record's size.
    fn drawn(bytes: &[u8], halves: bool) -> Option<(Vec<Vec<u64>>, u32)> {
        TEST_HALVES.set(Some(halves));
        let r = (|| {
            let layout = super::mesh_record_layout(bytes).ok()?;
            let record: Record = Rc::default();
            let into = record.clone();
            RUNNER.replace(Some(Box::new(move |m| {
                into.borrow_mut().clear();
                (0..64)
                    .map(|lane| {
                        let id = [("groupId", 0), ("flattenedThreadIdInGroup", lane), ("threadIdInGroup", lane), ("threadId", lane)];
                        m.trace(lane * 3 + 1, 100, &|name, args| memory(&into, name, args, &id))
                    })
                    .collect()
            })));
            RUNS.take();
            let made = super::translate_mesh_records(bytes);
            RUNNER.replace(None);
            made.ok()?;
            if RUNS.take().iter().any(|r| r.1 == End::Stuck) {
                return None;
            }
            // (every primitive drawn, whatever the made-up counts and indices were)
            let n = layout.max_vertices as u64;
            for (k, v) in [(0, n), (1, u64::from(layout.max_primitives))] {
                record.borrow_mut().insert(PLACE + 4 * (u64::from(layout.counts_at()) + k), v);
            }
            for p in 0..u64::from(layout.max_primitives) {
                let at = PLACE + 4 * (u64::from(layout.indices_at()) + p);
                record.borrow_mut().insert(at, p % n | (p + 1) % n << 10 | (p + 2) % n << 20);
            }
            let inputs: Vec<_> = layout.outputs.iter().filter(|e| e.kind == 0).cloned().collect();
            let corners = u64::from(layout.corners()).min(192);
            RUNNER.replace(Some(Box::new(move |m| {
                (0..corners)
                    .map(|corner| {
                        m.trace(5, 100, &|name, args| {
                            let id = if args.first() == Some(&0) { corner } else { 0 };
                            memory(&record, name, args, &[("loadInput", id)])
                        })
                    })
                    .collect()
            })));
            let vs = records_vs(&layout, &inputs, &[], false);
            RUNNER.replace(None);
            vs.ok()?;
            let drawn: Vec<Vec<u64>> = RUNS.take().into_iter().map(|r| r.0).collect();
            Some((drawn, layout.record_bytes()))
        })();
        RUNNER.replace(None);
        TEST_HALVES.set(None);
        r
    }
    let list = std::fs::read_to_string(std::env::var("TEST_PROGRAMS").expect("TEST_PROGRAMS")).expect("the list");
    let paths: Vec<&str> = list.lines().filter(|l| !l.trim().is_empty()).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let rows = std::sync::Mutex::new(Vec::new());
    let told = std::sync::atomic::AtomicU64::new(0);
    std::thread::scope(|sc| {
        for _ in 0..6 {
            sc.spawn(|| {
                super::set_host_amd(true);
                while let Some(path) = paths.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let bytes = std::fs::read(path).expect("a container");
                    if super::mesh_record_layout(&bytes).is_err() {
                        continue;
                    }
                    let row = match (drawn(&bytes, false), drawn(&bytes, true)) {
                        (Some(a), Some(b)) => {
                            // (a record read as nothing but noughts would compare nothing)
                            told.fetch_add(u64::from(a.0.iter().any(|c| c != &a.0[0])), std::sync::atomic::Ordering::Relaxed);
                            (*path, a.1, b.1, a.0 == b.0, true)
                        }
                        (a, b) => (*path, a.map_or(0, |a| a.1), b.map_or(0, |b| b.1), true, false),
                    };
                    rows.lock().unwrap().push(row);
                }
            });
        }
    });
    let rows = rows.into_inner().unwrap();
    let ran: Vec<_> = rows.iter().filter(|r| r.4).collect();
    let (long, short) = ran.iter().fold((0u64, 0u64), |s, r| (s.0 + u64::from(r.1), s.1 + u64::from(r.2)));
    let wrong: Vec<_> = ran.iter().filter(|r| !r.3).map(|r| r.0).collect();
    eprintln!(
        "{} mesh programs, {} run both ways, {} with a shorter record, {} whose corners differ, bytes {long} to {short}; different: {}",
        rows.len(),
        ran.len(),
        ran.iter().filter(|r| r.2 < r.1).count(),
        told.into_inner(),
        wrong.len()
    );
    if let Ok(out) = std::env::var("TEST_OUT") {
        let text: String = rows.iter().map(|r| format!("{}\t{}\t{}\t{}\t{}\n", r.0, r.1, r.2, r.3, r.4)).collect();
        std::fs::write(out, text).expect("the table");
    }
    assert!(wrong.is_empty(), "{:#?}", &wrong[..wrong.len().min(20)]);
}

/// `super::lightwalk`'s small program: with `Part::LightWalk` it goes round as often as the title's own
/// tests say, and never more than the light volume has words and a light's record planes.
#[test]
fn a_walk_over_lights_has_the_bounds_of_its_data() {
    use super::parts::{Part, TEST_PART};
    thread_local!(static STORED: RefCell<Vec<Vec<u32>>> = const { RefCell::new(Vec::new()) });
    // (Thread and lane have one number.) It is the last word and the count of planes; a word: that with bits 0 and 2.
    const INPUTS: [u32; 7] = [0, 1, 6, 11, 12, 20, 31];
    let mut asm = Asm::default();
    asm.code.extend([vop1_mov(1, V), vop2(0x1A, 2, 128 + 24, 0), vop2(0x1C, 3, 128 + 5, 0)]);
    asm.code.extend(super::lightwalk::small_program());
    asm.code.push(vop1_mov(3, V));
    asm.store();
    asm.code.push(0xBF81_0000);
    let container = boundary_container(&asm.code, 128, 4 << 1, [32, 1, 1]);
    let run = |on: bool| {
        TEST_PART.set(Some(on.then_some(Part::LightWalk)));
        STORED.take();
        let made = runs(
            &container,
            true,
            Box::new(|m| {
                let lane = |&x: &u32| {
                    STORED.with(|s| s.borrow_mut().push(Vec::new()));
                    m.trace(1, 12 * 33 * 11 + 1, &|name, args| {
                        if name.starts_with("rawBufferStore") {
                            STORED.with(|s| s.borrow_mut().last_mut().expect("a run").push(args[3] as u32));
                        }
                        (name == "waveGetLaneIndex").then_some(u64::from(x))
                    })
                };
                INPUTS.iter().map(lane).collect()
            }),
        );
        TEST_PART.set(None);
        let made = made.expect("translated");
        let all = STORED.take();
        (made, all[all.len() - INPUTS.len()..].to_vec())
    };
    let ((_, long), before) = run(false);
    let ((ends, short), now) = run(true);
    assert_ne!(long, short, "the loops were not found");
    for (n, x) in INPUTS.into_iter().enumerate() {
        assert!(ends[n].1 == End::Returned, "{x:#x}");
        assert_eq!(now[n], [super::lightwalk::small_program_gives(x, x << 24, x | 5)], "{x:#x}");
        assert_eq!(now[n] == before[n], x <= 11, "{x:#x}");
    }
}

/// The tiled light's programs of such a list with `Part::LightWalk` (`super::lightwalk`): with every word of
/// memory all ones a lane still comes to its end, and with counts the data can hold it does what it did.
/// `--ignored`, as above.
#[test]
#[ignore = "needs a list of containers in TEST_PROGRAMS"]
fn the_walk_over_a_pixels_lights_ends_by_itself() {
    use super::parts::{Part, TEST_PART};
    let list = std::fs::read_to_string(std::env::var("TEST_PROGRAMS").expect("TEST_PROGRAMS")).expect("the list");
    let paths: Vec<&str> = list.lines().filter(|l| !l.trim().is_empty()).collect();
    // The planes of every light of every word, and some.
    const ROUNDS: u32 = 12 * 33 * 11 + 100;
    // Programs; lanes with garbage over in that, before and now; lanes compared with sound counts, operations.
    let sums = std::sync::Mutex::new([0u64; 5]);
    let (wrong, without) = (std::sync::Mutex::new(Vec::new()), std::sync::Mutex::new(Vec::new()));
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|sc| {
        for _ in 0..8 {
            sc.spawn(|| {
                super::set_host_amd(true);
                while let Some(path) = paths.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let bytes = std::fs::read(path).expect("a container");
                    let run = |on: bool, garbage: bool| {
                        TEST_PART.set(Some(on.then_some(Part::LightWalk)));
                        let made = runs(
                            &bytes,
                            true,
                            Box::new(move |m| {
                                (0..16u64)
                                    .map(|s| {
                                        m.trace(s * 31 + 7, if garbage { ROUNDS } else { 20_000 }, &|name, args| {
                                            let slice = args.get(4).copied().unwrap_or(0);
                                            let h = args.iter().fold(s, |h, &a| h.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ a.rotate_left(17) ^ 5);
                                            let h = h ^ h >> 29;
                                            match name {
                                                // (A cell's first and last word, then the words.)
                                                "textureLoad.i32" if garbage => Some(if slice == 0 { 0xFFFF_0000 } else { 0xFFFF_FFFF }),
                                                "textureLoad.i32" if slice == 0 => Some((h % 12) << 16 | (h >> 8) % 4),
                                                "textureLoad.i32" => Some(1 << (h % 32) | 1 << (h >> 8) % 32),
                                                // (A light's first dword, planes in its high byte, is read alone and as a float.)
                                                "rawBufferLoad.i32" | "rawBufferLoad.f32" if garbage => Some(0xFFFF_FFFF),
                                                "rawBufferLoad.f32" if args.get(3) != Some(&1) => None,
                                                "rawBufferLoad.i32" | "rawBufferLoad.f32" => Some((h & 0xFF_FFFF) | (h >> 24) % 12 << 24),
                                                _ => None,
                                            }
                                        })
                                    })
                                    .collect()
                            }),
                        );
                        TEST_PART.set(None);
                        made
                    };
                    let [Some(old), Some(new)] = [run(false, true), run(true, true)] else { continue };
                    if old.1 == new.1 {
                        without.lock().unwrap().push(*path);
                        continue;
                    }
                    let over = |r: &(Runs, usize)| r.0.iter().filter(|l| l.1 == End::Returned).count() as u64;
                    let mut s = [1, over(&old), over(&new), 0, 0];
                    if over(&new) != new.0.len() as u64 {
                        wrong.lock().unwrap().push(format!("{path}: a lane without an end"));
                    }
                    let sound = run(false, false).zip(run(true, false));
                    for (a, b) in sound.iter().flat_map(|(old, new)| old.0.iter().zip(&new.0)) {
                        s[3] += 1;
                        s[4] += a.0.len() as u64;
                        if a != b {
                            wrong.lock().unwrap().push(format!("{path}: {} and {} operations", a.0.len(), b.0.len()));
                            break;
                        }
                    }
                    for (t, s) in sums.lock().unwrap().iter_mut().zip(s) {
                        *t += s;
                    }
                }
            });
        }
    });
    let (sums, wrong, without) = (sums.into_inner().unwrap(), wrong.into_inner().unwrap(), without.into_inner().unwrap());
    eprintln!("programs, garbage lanes over before, now, sound lanes compared, operations: {sums:?}; not that walk: {without:?}");
    assert!(wrong.is_empty(), "{:#?}", &wrong[..wrong.len().min(20)]);
}
