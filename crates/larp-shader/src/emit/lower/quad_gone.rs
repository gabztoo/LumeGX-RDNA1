//! `LARP_QUAD_GONE=own`: quad reads past a kill take no value from a lane that left there.
//!
//! In a program whose killed lanes leave at the kill ([`crate::structure::without_live_quads`])
//! a later quad read (a DPP quad permutation, `ds_swizzle_b32`) may ask a lane that is gone.
//! No rule says what it gives. AMD's own compiler reads 0 there, Mesa's what stands in the
//! gone lane's register: colours out of nowhere, once a sum over the quad is written.
//! Here such a read gives the lane's own value: an average over the quad stays one, and a
//! difference between two lanes of it stays finite (to one's own value it is 0). A normal made
//! of such differences could come out zero, so this is for the listed programs alone
//! ([`crate::emit::quad_gone_acts`]).
//!
//! Which lanes are there: a ballot at the read names those that write pixels, whatever branch
//! or kill the others left by. It leaves helper lanes out, so those are asked for at the entry,
//! where the whole quad is, and do not leave at a kill: they go on to the end, as helpers do in
//! a program without one (what they compute feeds quad reads and derivatives, no more).
//! shortcut: a helper lane in another branch than the read counts as there, as before.

use super::{HashMap, LaneExit, Lower, Structured, Target, V};
use crate::emit::bitcode::{Attr, Bin, Cast, pred};
use std::cell::Cell;

/// `LARP_QUAD_GONE`: `own` as above, anything else off.
pub(in crate::emit) fn asked() -> bool {
    static ASKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| std::env::var("LARP_QUAD_GONE").is_ok_and(|v| v.trim().eq_ignore_ascii_case("own")))
}

thread_local! {
    /// On for the program being translated on this thread.
    static ON: Cell<bool> = const { Cell::new(false) };
    /// [`take_counts`].
    static COUNTS: Cell<[u32; 2]> = const { Cell::new([0; 2]) };
}

pub(in crate::emit) fn with<R>(on: bool, f: impl FnOnce() -> R) -> R {
    crate::setting::with(&ON, on, f)
}

/// Of the lowerings on this thread since the last call that had it on: kills helper lanes stay
/// at, and quad reads that take the own value for a lane that left.
pub(in crate::emit) fn take_counts() -> [u32; 2] {
    COUNTS.take()
}

fn count(k: usize) {
    COUNTS.with(|c| {
        let mut n = c.get();
        n[k] += 1;
        c.set(n);
    });
}

/// Which lane of the quad a read asks.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum From {
    /// The quad's lane of this number.
    Lane(u32),
    /// The neighbour: 1 across x, 2 across y, 3 the diagonal one.
    Across(u32),
}

/// What the lowering keeps of it.
#[derive(Default)]
pub(super) struct QuadGone {
    /// The kills: the block with the branch, and the way out.
    kills: HashMap<usize, usize>,
    /// Per block: a lane may have left at a kill ahead of it.
    behind: Vec<bool>,
    /// At the entry: this lane's number, and 1 for a lane the ballots leave out.
    lane: Option<(V, V)>,
    /// At the entry: the number of the lane asked, and whether the ballots leave it out.
    asked: HashMap<From, (V, V)>,
    /// The ballot in a block of the module (its two dwords), and what it says of a lane.
    ballots: HashMap<usize, [V; 2]>,
    there: HashMap<(usize, From), V>,
}

fn reached(succ: &[Vec<usize>], from: usize) -> Vec<bool> {
    let mut seen = vec![false; succ.len()];
    let mut stack = vec![from];
    while let Some(b) = stack.pop() {
        if !std::mem::replace(&mut seen[b], true) {
            stack.extend(&succ[b]);
        }
    }
    seen
}

/// The kills of a program ahead of its quad reads (`reads`, by block; `done`: the blocks with the
/// program's last export): the branches one way of which comes to neither, with that way; and
/// the blocks the lanes that stay come to from them.
fn kills(st: &Structured, reads: &[bool], done: &[bool]) -> (HashMap<usize, usize>, Vec<bool>) {
    let n = st.exits.len();
    let succ: Vec<Vec<usize>> = st
        .exits
        .iter()
        .map(|e| match *e {
            LaneExit::Jump(t) => vec![t],
            LaneExit::Branch { taken, not_taken, .. } => vec![taken, not_taken],
            LaneExit::End | LaneExit::Indirect => Vec::new(),
        })
        .collect();
    let (mut found, mut behind) = (HashMap::new(), vec![false; n]);
    for (b, ways) in succ.iter().enumerate() {
        let &[taken, not_taken] = &ways[..] else { continue };
        let ways = [reached(&succ, taken), reached(&succ, not_taken)];
        let comes = |w: usize, to: &[bool]| ways[w].iter().zip(to).any(|(&r, &t)| r && t);
        let (out, stay) = match [0, 1].map(|w| !comes(w, reads) && !comes(w, done)) {
            [true, false] => (taken, 1),
            [false, true] => (not_taken, 0),
            _ => continue,
        };
        if comes(stay, reads) {
            found.insert(b, out);
            behind.iter_mut().zip(&ways[stay]).for_each(|(b, &r)| *b |= r);
        }
    }
    (found, behind)
}

impl Lower<'_> {
    /// Finds the program's kills, where it is on ([`with`]). In the entry block.
    pub(super) fn find_quad_kills(&mut self) {
        if !ON.get() || !self.s.pixel {
            return;
        }
        let n = self.x.p.blocks.len();
        let reads: Vec<bool> = self.x.p.blocks.iter().map(|b| b.insts.iter().any(super::reads_quad)).collect();
        // (a killed lane's way out ends with an export of nothing)
        let done = |b: usize| {
            (0..self.x.p.blocks[b].insts.len()).any(|i| self.exports.get(&(b, i)).is_some_and(|e| e.done && e.target != Target::Null))
        };
        let done: Vec<bool> = (0..n).map(done).collect();
        (self.quad_gone.kills, self.quad_gone.behind) = kills(self.x.st, &reads, &done);
        if self.quad_gone.kills.is_empty() {
            return;
        }
        let (c, i32t) = (self.cur, self.s.t.i32);
        let helper = self.helper_lane();
        let helper = self.s.m.cast(c, Cast::ZExt, helper, i32t);
        let me = self.s.op(c, "waveGetLaneIndex", Attr::ReadOnly, i32t, 111, &[]);
        self.quad_gone.lane = Some((me, helper));
    }

    /// The condition of the branch of block `b` (`taken` where it holds): at a kill, helper lanes
    /// do not leave.
    pub(super) fn helpers_stay(&mut self, b: usize, cond: V, taken: usize) -> V {
        let (Some(&out), Some((_, helper))) = (self.quad_gone.kills.get(&b), self.quad_gone.lane) else { return cond };
        count(0);
        let (c, zero) = (self.cur, self.s.m.i32(0));
        if out == taken {
            let covered = self.s.m.cmp(c, pred::EQ, helper, zero);
            self.s.m.bin(c, Bin::And, cond, covered)
        } else {
            let helper = self.s.m.cmp(c, pred::NE, helper, zero);
            self.s.m.bin(c, Bin::Or, cond, helper)
        }
    }

    /// `read`, the value of `x` in the quad's lane `from`, or `x` where that lane left.
    pub(super) fn quad_or_own(&mut self, x: V, read: V, from: From) -> V {
        if !self.quad_gone.behind.get(self.cur_ir).is_some_and(|&b| b) {
            return read;
        }
        count(1);
        let there = self.quad_lane_there(from);
        self.s.m.select(self.cur, there, read, x)
    }

    /// Whether the quad's lane `from` is in this block.
    fn quad_lane_there(&mut self, from: From) -> V {
        let c = self.cur;
        if let Some(&v) = self.quad_gone.there.get(&(c, from)) {
            return v;
        }
        let i32t = self.s.t.i32;
        let (lane, helper) = match self.quad_gone.asked.get(&from) {
            Some(&v) => v,
            None => {
                let e = self.s.entry;
                let (me, helper) = self.quad_gone.lane.expect("found with the kills");
                let mut ask = |x: V| match from {
                    From::Lane(k) => {
                        let k = self.s.m.i32(k);
                        self.s.op(e, "quadReadLaneAt.i32", Attr::NoUnwind, i32t, 122, &[x, k])
                    }
                    From::Across(d) => {
                        let op = self.s.m.i8(d as u8 - 1);
                        self.s.op(e, "quadOp.i32", Attr::NoUnwind, i32t, 123, &[x, op])
                    }
                };
                let v = (ask(me), ask(helper));
                self.quad_gone.asked.insert(from, v);
                v
            }
        };
        let [lo, hi] = match self.quad_gone.ballots.get(&c) {
            Some(&v) => v,
            None => {
                let t = self.s.m.bool(true);
                let four = self.s.m.named_struct("dx.types.fouri32", vec![i32t; 4]);
                let r = self.s.op(c, "waveActiveBallot", Attr::NoUnwind, four, 116, &[t]);
                let v = [self.s.m.extract(c, r, 0), self.s.m.extract(c, r, 1)];
                self.quad_gone.ballots.insert(c, v);
                v
            }
        };
        let m = &mut self.s.m;
        let (k32, k31, one, zero) = (m.i32(32), m.i32(31), m.i32(1), m.i32(0));
        let upper = m.cmp(c, pred::IUGE, lane, k32);
        let word = m.select(c, upper, hi, lo);
        let at = m.bin(c, Bin::And, lane, k31);
        let bits = m.bin(c, Bin::LShr, word, at);
        let bits = m.bin(c, Bin::Or, bits, helper);
        let bit = m.bin(c, Bin::And, bits, one);
        let there = m.cmp(c, pred::NE, bit, zero);
        self.quad_gone.there.insert((c, from), there);
        there
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::lower::{Parts, SigElement};
    use crate::emit::path_tests::of_module;
    use crate::native::{HwStage, NativeProgram, PsInput, StageIo, Usage};
    use crate::{io, ir, resource, structure};
    use std::cell::RefCell;
    use std::rc::Rc;

    const EXEC: u32 = 126;
    const VCC: u32 = 106;
    const LIVE: u32 = 4;
    const ACROSS_X: u32 = 0b10_11_00_01;
    const ACROSS_Y: u32 = 0b01_00_11_10;

    fn sop1(op: u32, dst: u32, src: u32) -> u32 {
        0xBE80_0000 | dst << 16 | op << 8 | src
    }
    fn interp(dst: u32, chan: u32) -> [u32; 2] {
        // v_interp_p1_f32, v_interp_p2_f32 of attribute 0
        [0xC800_0000 | dst << 18 | chan << 8, 0xC800_0000 | dst << 18 | 1 << 16 | chan << 8 | 1]
    }
    /// `v_add_f32 dst, a (of the quad's `ctrl`), b`
    fn add_dpp(dst: u32, a: u32, b: u32, ctrl: u32) -> [u32; 2] {
        [3 << 25 | dst << 17 | b << 9 | 250, a | ctrl << 8 | 0xFF << 24]
    }

    /// A pixel program of a value (v2) and two kills, on v3 and then on v6 below 0, whose lanes
    /// leave there: the target gets the value summed over the quad (v5), the number of lanes in
    /// the sum (v8), and lane 0's value plus its own (v9). `branch`: the second kill sits in a
    /// branch the lanes take each on its own.
    fn program(branch: bool) -> Vec<u32> {
        let mut w = vec![sop1(0x03, LIVE, EXEC), sop1(0x09, EXEC, EXEC)];
        for (dst, chan) in [(2, 0), (3, 1), (6, 2), (10, 3)] {
            w.extend(interp(dst, chan));
        }
        let mut to_end = Vec::new();
        let mut kill = |w: &mut Vec<u32>, v: u32| {
            w.push(0x7C00_0000 | 4 << 17 | v << 9 | 128); // v_cmp_gt_f32 vcc, 0, v
            w.push(0x8000_0000 | 0x14 << 23 | LIVE << 16 | VCC << 8 | LIVE); // s_andn2_b32 live, live, vcc
            to_end.push(w.len());
            w.push(0xBF84_0000); // s_cbranch_scc0 the end
            w.push(sop1(0x09, EXEC, LIVE)); // s_wqm_b32 exec, live
        };
        kill(&mut w, 3);
        w.push(0x7E00_0000 | 7 << 17 | 1 << 9 | 242); // v_mov_b32 v7, 1.0
        if branch {
            w.push(0x7C00_0000 | 4 << 17 | 10 << 9 | 128);
            w.push(sop1(0x3C, 6, VCC)); // s_and_saveexec_b32 s6, vcc
            let at = w.len();
            w.push(0xBF88_0000); // s_cbranch_execz
            kill(&mut w, 6);
            w[at] |= (w.len() - at - 1) as u32;
            w.push(0x8000_0000 | 0x0E << 23 | EXEC << 16 | LIVE << 8 | 6); // s_and_b32 exec, s6, live
            w.push(sop1(0x09, EXEC, EXEC));
        } else {
            kill(&mut w, 6);
        }
        w.extend(add_dpp(4, 2, 2, ACROSS_X));
        w.extend(add_dpp(5, 4, 4, ACROSS_Y));
        w.extend(add_dpp(8, 7, 7, ACROSS_X));
        w.extend(add_dpp(8, 8, 8, ACROSS_Y));
        w.extend(add_dpp(9, 2, 2, 0));
        w.push(sop1(0x03, EXEC, LIVE));
        w.extend([0xF800_180F, 0x0209_0805, 0xBF81_0000]); // exp mrt0 v5, v8, v9, v2 done vm; s_endpgm
        for at in to_end {
            w[at] |= (w.len() - at - 1) as u32;
        }
        w.push(0xBF81_0000);
        w
    }

    /// What the program writes to its target, per lane of a quad (nothing for a killed one), for
    /// the lanes' inputs. A quad read of a lane that is not there gives `STALE`.
    const STALE: f32 = 1.0e6;
    fn quad(code: &[u32], own: bool, lanes: [[f32; 4]; 4], helpers: u32) -> ([Option<[f32; 4]>; 4], [u32; 2]) {
        let native = NativeProgram {
            stage: HwStage::Ps,
            wave64: false,
            vgprs: 12,
            layout: Vec::new(),
            used: Vec::new(),
            io: StageIo::Ps {
                inputs: vec![PsInput { usage: Usage::Generic, row: 0, mask: 15, attr: 0, flat: false, fp16: false, pack2: false, row2: 0 }],
                input_addr: 1 << 1,
                db_shader_control: 0,
                patches: Vec::new(),
            },
            code: code.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let element = |name: &str, kind, interp, usage| SigElement {
            name: name.into(), index: 0, kind, comp: 9, interp, row: Some(0), col: 0, cols: 4, usage, half: false,
        };
        let wrote: Rc<RefCell<[Option<[f32; 4]>; 4]>> = Rc::default();
        let to = wrote.clone();
        let run = move |m: &crate::emit::bitcode::Module| {
            // Each lane's quad reads and ballots in order (the lanes run the same way until one leaves), asked
            // again until none changes: a read may be of what an earlier one gave.
            let mut asked: [Vec<u64>; 4] = Default::default();
            loop {
                let before = asked.clone();
                for lane in 0..4usize {
                    let mine = RefCell::new(Vec::new());
                    let out = RefCell::new([None; 4]);
                    let killed = Cell::new(false);
                    m.trace(1, 64, &|name, n| match name {
                        "isHelperLane.i1" => Some(u64::from(helpers >> lane & 1)),
                        "waveGetLaneIndex.i32" | "waveGetLaneIndex" => Some(lane as u64),
                        "waveActiveBallot" => {
                            let k = mine.borrow().len();
                            mine.borrow_mut().push(0);
                            Some((0..4).filter(|&l| helpers >> l & 1 == 0 && (l == lane || before[l].len() > k)).map(|l| 1 << l).sum())
                        }
                        "discard" => {
                            killed.set(killed.get() || n[0] & 1 != 0);
                            Some(0)
                        }
                        "loadInput.f32" => Some(u64::from(lanes[lane][n[2] as usize].to_bits())),
                        "storeOutput.f32" => {
                            out.borrow_mut()[n[2] as usize] = Some(f32::from_bits(n[3] as u32));
                            Some(0)
                        }
                        "quadOp.i32" | "quadReadLaneAt.i32" => {
                            let from = if name == "quadOp.i32" { lane ^ (n[1] as usize + 1) } else { n[1] as usize };
                            let k = mine.borrow().len();
                            mine.borrow_mut().push(n[0]);
                            Some(if from == lane { n[0] } else { before[from].get(k).copied().unwrap_or(u64::from(STALE.to_bits())) })
                        }
                        _ => None,
                    });
                    asked[lane] = mine.into_inner();
                    let out = out.into_inner();
                    to.borrow_mut()[lane] = (!killed.get()).then(|| out.map(|x| x.expect("a written target")));
                }
                if asked == before {
                    return Vec::new();
                }
            }
        };
        take_counts();
        of_module(run, || {
            structure::without_live_quads(|| {
                with(own, || {
                    let st = structure::structure(&p).expect("structure");
                    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
                    let io = io::raise(&p, &native).expect("io::raise");
                    crate::emit::lower::lower(&Parts {
                        native: &native, p: &p, st: &st, io: &io, res: &res,
                        inputs: vec![element("TEXCOORD", 0, 2, 15)],
                        outputs: vec![element("SV_Target", 16, 0, 15)],
                        prims: Vec::new(), mesh_stride: 0,
                    })
                    .expect("lower");
                });
            });
        });
        let wrote = *wrote.borrow();
        (wrote, take_counts())
    }

    /// Value, first key, second key, and what sends a lane into the branch.
    fn lanes([first, second, branch]: [u32; 3]) -> [[f32; 4]; 4] {
        let sign = |mask: u32, l: usize| if mask >> l & 1 != 0 { -1.0 } else { 1.0 };
        std::array::from_fn(|l| [[1.0, 10.0, 100.0, 1000.0][l], sign(first, l), sign(second, l), sign(branch, l)])
    }

    /// Every way four lanes can be helpers and be killed, at both kills.
    #[test]
    fn a_lane_that_left_at_a_kill_gives_nothing_to_its_quad() {
        let mut stale_seen = 0;
        for in_branch in [false, true] {
            let code = program(in_branch);
            for n in 0..if in_branch { 1u32 << 16 } else { 1 << 12 } {
                let [first, second, helpers, branch] = [0, 4, 8, 12].map(|s| n >> s & 15);
                // (with the branch, a part of them)
                if in_branch && n.wrapping_mul(0x9E37_79B1) >> 20 & 15 != 0 {
                    continue;
                }
                let lanes = lanes([first, second, branch]);
                let killed = first | second & if in_branch { branch } else { 15 };
                let gone = |l: usize| (killed & !helpers) >> l & 1 != 0;
                let (off, counts) = quad(&code, false, lanes, helpers);
                assert_eq!(counts, [0; 2]);
                let (on, counts) = quad(&code, true, lanes, helpers);
                assert_eq!(counts, [2, 5]);
                for l in 0..4 {
                    assert_eq!(on[l].is_none(), gone(l));
                    // (what a helper lane writes goes nowhere)
                    let (Some(on), Some(off), 0) = (on[l], off[l], helpers >> l & 1) else { continue };
                    if killed == 0 {
                        assert_eq!(on, off);
                    }
                    stale_seen += usize::from(off.iter().any(|x| x.abs() >= STALE));
                    let v = |of: usize| if gone(of) { lanes[l][0] } else { lanes[of][0] };
                    // (a row both lanes of which left is not there: the lane's own row again)
                    let row = |a: usize| lanes[a][0] + if gone(a ^ 1) { lanes[a][0] } else { lanes[a ^ 1][0] };
                    let sum = row(l) + if gone(l ^ 2) { row(l) } else { row(l ^ 2) };
                    assert_eq!(on, [sum, 4.0, v(0) + lanes[l][0], lanes[l][0]], "{in_branch} {n:x} lane {l}");
                }
            }
        }
        assert!(stale_seen > 1000, "{stale_seen}");
    }

    /// Every pixel container of `LARP_SHADER_CORPUS` with a kill whose lanes go on with their quad
    /// by default: how many read their quad after it once those lanes leave there, and which of
    /// them do because the first form does not translate. Prints only.
    #[test]
    #[ignore = "offline: LARP_SHADER_CORPUS is a private folder of containers"]
    fn programs_that_read_a_quad_past_a_kill() {
        use crate::emit::{live_quad_kills, live_quads_fell_back, translate, translate_leaving_at_kills, translate_leaving_with_own};
        let Some(dir) = std::env::var_os("LARP_SHADER_CORPUS") else { return };
        let files: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let lines = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|s| {
            for _ in 0..12 {
                s.spawn(|| {
                    while let Some(f) = files.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                        let c = std::fs::read(f).unwrap();
                        if live_quad_kills(&c) == 0 {
                            continue;
                        }
                        let fell = translate(&c).is_ok() && live_quads_fell_back().is_some();
                        let Ok(plain) = translate_leaving_at_kills(&c) else { continue };
                        take_counts();
                        let own = translate_leaving_with_own(&c).expect("translates without it");
                        let [kills, reads] = take_counts();
                        assert_eq!(kills == 0, plain.dxil == own.dxil, "{}", f.display());
                        let name = f.file_stem().unwrap().to_string_lossy().into_owned();
                        lines.lock().unwrap().push((name, fell, kills, reads));
                    }
                });
            }
        });
        let lines = lines.into_inner().unwrap();
        let n = |f: &dyn Fn(&(String, bool, u32, u32)) -> bool| lines.iter().filter(|l| f(l)).count();
        println!(
            "pixel programs with such a kill: {}; made with their killed lanes leaving, {} read a quad past it and are changed; \
             made so by default as the other form does not translate: {}, of them changed {}",
            lines.len(), n(&|l| l.3 != 0), n(&|l| l.1), n(&|l| l.1 && l.3 != 0)
        );
        for l in lines.iter().filter(|l| ["35dff73759428365", "43fc2af1f70920f1", "59b1ba494f18c894", "b37565055f2f7d3b", "c10e7d95d8266d2a"].contains(&&*l.0)) {
            println!("{l:?}");
        }
    }
}
