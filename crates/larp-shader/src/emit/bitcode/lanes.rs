//! First-lane reads of what every lane holds alike, left out (`opt::ALIKE`).
//!
//! The lowering reads a heap index as one value for the wave (`waveReadLaneFirst`) wherever
//! the host wants it so, whatever the index is made of. Most are made of user data, constant
//! buffers and the host's slot tables only: every lane has the same index, and the read
//! costs AMD's compiler a ballot, a search for the first lane, three vector instructions and
//! the vector form of all that is made from it.
//!
//! [`Alike::find`] proves which values are the same in every lane, on the finished module:
//!
//! - constants, the thread group's number, the result of a wave operation, and what an
//!   operation without an effect or a read of a read-only buffer makes of such values;
//! - a join of such values where lanes cannot arrive over different edges.
//!
//! Lanes part at a branch on a value that is not alike, and are together again at the
//! nearest block every way from it leads through. What both sides of the branch reach before
//! that block may run once for each side: a join there is not alike, nor is a wave operation
//! or a memory read (each side may get another answer). The joins of the block where they
//! meet are not alike either. If the lanes do not meet inside the loop the branch is in, they
//! leave it in different rounds, and nothing made in the loop is alike outside it.
//!
//! The rules depend on each other, so the greatest solution is taken: everything is taken to
//! be alike and no branch to part lanes, and what a rule does not carry is struck until
//! nothing changes. Every rule relies only on what ran earlier, so the first value to differ
//! between two lanes would be one whose rule held.
//!
//! Refused:
//!
//! - a program whose graph is not reducible: a way round without a loop header has no loop to
//!   leave;
//! - a program with a `discard`. AMD's compiler keeps killed lanes running for the quads'
//!   derivatives, moves scalars through vector registers written in one arm of a branch only,
//!   and reads them back with a first-lane read of its own that takes in the killed lanes: a
//!   stale heap index, and a card that hangs. Our own read sees live lanes only, and stays;
//! - a read whose value makes a handle of the other kind than its operand does (uniform and
//!   non-uniform): AMD's compiler crashes where a size query's handle and the loads' share
//!   one index (`Module::heap_index_kinds`).
//!
//! It runs for RDNA 1 only (`emit::alike_reads_left_out`).
//!
//! After larp's pass of the same purpose (Logan, #575), with a stricter rule for lanes that
//! part and the two refusals for AMD's compiler.

use super::joins::dominators;
use super::opt::{Effect, effect};
use super::{Const, FxHashMap, Module, Op, Term, V, successors};

/// A block no block holds, or a dominator that is not there.
const NONE: usize = usize::MAX;

struct Loop {
    #[cfg(test)]
    header: usize,
    /// Its blocks.
    holds: Vec<bool>,
    /// Lanes may leave it in different rounds.
    parted: bool,
}

/// How a call's result follows from its arguments.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Rule {
    /// Alike in every lane that runs it together.
    Wave,
    /// Alike where the arguments are.
    Args,
    /// Alike where the arguments are, for lanes that read together.
    Read,
    /// `dx.op.unary`: as [`Rule::Args`], but for the derivatives.
    Unary,
    Never,
}

struct Alike<'a> {
    m: &'a Module,
    rules: Vec<Rule>,
    /// By instruction: its block.
    home: Vec<usize>,
    loops: Vec<Loop>,
    /// By block: lanes may arrive over different edges.
    joins: Vec<bool>,
    /// By block: lanes that parted may run it apart.
    apart: Vec<bool>,
    alike: Vec<bool>,
}

fn rule(name: &str, e: Effect) -> Rule {
    let name = name.strip_prefix("dx.op.").unwrap_or(name);
    let starts = |list: &[&str]| list.iter().any(|p| name.starts_with(p));
    if name.starts_with("groupId.") || name == "waveGetLaneCount" {
        Rule::Args
    } else if starts(&["waveReadLaneFirst.", "waveActiveAllEqual.", "waveActiveOp.", "waveActiveBit.", "waveActiveBallot"])
        || matches!(name, "waveAnyTrue" | "waveAllTrue")
    {
        Rule::Wave
    } else if name.starts_with("rawBufferLoad.") {
        Rule::Read
    } else if name.starts_with("unary.") {
        Rule::Unary
    } else if e == Effect::Pure
        && starts(&[
            "cbufferLoadLegacy.",
            "createHandleFromBinding",
            "createHandleFromHeap",
            "annotateHandle",
            "getDimensions",
            "unaryBits.",
            "binary.",
            "binaryWithCarry",
            "tertiary.",
            "quaternary.",
            "isSpecialFloat.",
            "dot2.",
            "dot3.",
            "dot4.",
            "legacyF16ToF32",
            "legacyF32ToF16",
        ])
    {
        Rule::Args
    } else {
        Rule::Never
    }
}

impl<'a> Alike<'a> {
    /// The values every lane holds alike; `None` for a graph that is not reducible.
    fn find(m: &'a Module) -> Option<Self> {
        let n = m.blocks.len();
        let reached = m.reached();
        let succ: Vec<Vec<usize>> = (0..n)
            .map(|b| if reached[b] { successors(m.blocks[b].term).to_vec() } else { Vec::new() })
            .collect();
        let mut home = vec![NONE; m.insts.len()];
        for b in (0..n).filter(|&b| reached[b]) {
            for &i in m.blocks[b].phis.iter().chain(&m.blocks[b].body) {
                home[i as usize] = b;
            }
        }
        let loops = loops(n, &succ)?;
        // The block every way out of `b` leads through first: a dominator of the graph turned
        // round, from one end (`n`) behind every block without a way on.
        let mut back = vec![Vec::new(); n + 1];
        for b in (0..n).filter(|&b| reached[b]) {
            if succ[b].is_empty() {
                back[n].push(b);
            }
            for &s in &succ[b] {
                back[s].push(b);
            }
        }
        let meet = dominators(n + 1, n, &back);

        let rules = m.funcs.iter().map(|f| rule(&f.name, effect(f))).collect();
        let alike = home.iter().map(|&b| b != NONE).collect();
        let mut a = Alike { m, rules, home, loops, joins: vec![false; n], apart: vec![false; n], alike };
        let mut parts = vec![false; n];
        loop {
            let mut changed = false;
            for b in (0..n).filter(|&b| reached[b]) {
                if let Some(Term::CondBr(c, t, f)) = m.blocks[b].term
                    && t != f
                    && !parts[b]
                    && !a.holds(c, b)
                {
                    parts[b] = true;
                    changed = true;
                    // (`n` and no meeting at all are alike: the lanes never meet again.)
                    let m = Some(meet[b]).filter(|&x| x < n);
                    a.part(b, t, f, m, &succ);
                }
            }
            for b in (0..n).filter(|&b| reached[b]) {
                for &i in m.blocks[b].phis.iter().chain(&m.blocks[b].body) {
                    if a.alike[i as usize] && !a.carried(i, b) {
                        a.alike[i as usize] = false;
                        changed = true;
                    }
                }
            }
            if !changed {
                return Some(a);
            }
        }
    }

    /// Lanes part at the end of `b`, to `t` and `f`, and are together again at `meet`.
    fn part(&mut self, b: usize, t: usize, f: usize, meet: Option<usize>, succ: &[Vec<usize>]) {
        let reach = |from: usize| {
            let mut seen = vec![false; succ.len()];
            let mut work = vec![from];
            while let Some(x) = work.pop() {
                if Some(x) != meet && !std::mem::replace(&mut seen[x], true) {
                    work.extend(&succ[x]);
                }
            }
            seen
        };
        for (x, _) in reach(t).iter().zip(&reach(f)).enumerate().filter(|(_, (t, f))| **t && **f) {
            self.joins[x] = true;
            self.apart[x] = true;
        }
        if let Some(x) = meet {
            self.joins[x] = true;
        }
        for l in self.loops.iter_mut().filter(|l| l.holds[b]) {
            l.parted |= meet.is_none_or(|x| !l.holds[x]);
        }
    }

    /// Whether `v`, read in block `at`, is alike in every lane there.
    fn holds(&self, v: V, at: usize) -> bool {
        match v {
            V::Inst(i) => {
                let from = self.home[i as usize];
                self.alike[i as usize] && !self.loops.iter().any(|l| l.parted && l.holds[from] && !l.holds[at])
            }
            V::Const(k) => !matches!(self.m.consts[k as usize].1, Const::Undef),
            V::Global(_) | V::Func(_) => true,
        }
    }

    /// Whether instruction `i` of block `b` makes a value alike in every lane of values that are.
    fn carried(&self, i: u32, b: usize) -> bool {
        let u = |v: V| self.holds(v, b);
        match &self.m.insts[i as usize].op {
            Op::Bin(_, x, y) | Op::Cmp(_, x, y) => u(*x) && u(*y),
            Op::Cast(_, x) | Op::Extract(x, _) => u(*x),
            // (A choice between a value alike and its own first-lane read is no choice.)
            Op::Select(c, x, y) => {
                let read = |x: V, of: V| matches!(x, V::Inst(i) if self.m.first_lane_of(i) == Some(of));
                u(*x) && u(*y) && (u(*c) || read(*x, *y) || read(*y, *x))
            }
            Op::Gep(_, p, at) => u(*p) && at.iter().all(|&x| u(x)),
            Op::Load(p) => u(*p) && self.constant_table(*p),
            Op::Phi(incoming) => !self.joins[b] && incoming.iter().all(|&(v, _)| u(v)),
            Op::Call(f, args) => {
                let all = || args.iter().all(|&x| u(x));
                match self.rules[*f as usize] {
                    Rule::Wave => !self.apart[b] && !args.iter().any(|&x| self.undefined(x)),
                    Rule::Args => all(),
                    Rule::Unary => all() && self.m.int_k(args[0]).is_some_and(|(_, op)| (6..=30).contains(&op)),
                    Rule::Read => {
                        !self.apart[b]
                            && matches!(args[..], [_, h, at, element, ..]
                                if u(h) && self.read_only(h) && u(at) && (u(element) || self.undefined(element)))
                    }
                    Rule::Never => false,
                }
            }
            Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => false,
        }
    }

    fn undefined(&self, v: V) -> bool {
        matches!(v, V::Const(k) if matches!(self.m.consts[k as usize].1, Const::Undef))
    }

    fn constant_table(&self, p: V) -> bool {
        let base = match p {
            V::Inst(g) => match &self.m.insts[g as usize].op {
                Op::Gep(_, base, _) => *base,
                _ => p,
            },
            _ => p,
        };
        matches!(base, V::Global(g) if self.m.globals[g as usize].init.is_some())
    }

    /// Whether `h` is annotated as a raw or structured buffer the program may only read.
    fn read_only(&self, h: V) -> bool {
        const UAV: u64 = 0x1000;
        let V::Inst(i) = h else { return false };
        let Op::Call(f, args) = &self.m.insts[i as usize].op else { return false };
        if self.m.funcs[*f as usize].name != "dx.op.annotateHandle" {
            return false;
        }
        let Some(&V::Const(props)) = args.get(2) else { return false };
        let Const::Aggregate(words) = &self.m.consts[props as usize].1 else { return false };
        words
            .first()
            .and_then(|&w| self.m.int_k(V::Const(w)))
            .is_some_and(|(_, w)| w & UAV == 0 && matches!(w & 0xff, 11 | 12))
    }
}

/// Tests: each loop's header and blocks, those around others first.
#[cfg(test)]
pub(super) fn loops_of(m: &Module) -> Vec<(usize, Vec<bool>)> {
    let reached = m.reached();
    let succ: Vec<Vec<usize>> =
        (0..m.blocks.len()).map(|b| if reached[b] { successors(m.blocks[b].term).to_vec() } else { Vec::new() }).collect();
    let mut all: Vec<_> = loops(succ.len(), &succ).unwrap_or_default().into_iter().map(|l| (l.header, l.holds)).collect();
    all.sort_by_key(|l| std::cmp::Reverse(l.1.iter().filter(|&&x| x).count()));
    all
}

/// The natural loops of the graph from block 0, those of one header as one; `None` where a
/// way round has no block every way into it leads through.
fn loops(n: usize, succ: &[Vec<usize>]) -> Option<Vec<Loop>> {
    let idom = dominators(n, 0, succ);
    let dominates = |a: usize, mut b: usize| loop {
        if a == b {
            return true;
        }
        if b == 0 || idom[b] == NONE {
            return false;
        }
        b = idom[b];
    };
    // Edges back to a block still being walked from (depth first).
    let mut state = vec![0u8; n];
    let mut latches: FxHashMap<usize, Vec<usize>> = FxHashMap::default();
    let mut stack = vec![(0usize, 0usize)];
    state[0] = 1;
    while let Some(top) = stack.last_mut() {
        let (b, k) = *top;
        top.1 += 1;
        match succ[b].get(k) {
            Some(&s) if state[s] == 0 => {
                state[s] = 1;
                stack.push((s, 0));
            }
            Some(&s) if state[s] == 1 => {
                if !dominates(s, b) {
                    return None;
                }
                latches.entry(s).or_default().push(b);
            }
            Some(_) => {}
            None => {
                state[b] = 2;
                stack.pop();
            }
        }
    }
    let mut preds = vec![Vec::new(); n];
    for (b, to) in succ.iter().enumerate() {
        for &s in to {
            preds[s].push(b);
        }
    }
    Some(
        latches
            .into_iter()
            .map(|(header, mut work)| {
                let mut holds = vec![false; n];
                holds[header] = true;
                while let Some(b) = work.pop() {
                    if !std::mem::replace(&mut holds[b], true) {
                        work.extend(&preds[b]);
                    }
                }
                Loop {
                    #[cfg(test)]
                    header,
                    holds,
                    parted: false,
                }
            })
            .collect(),
    )
}

impl Module {
    /// The operand of a first-lane read.
    fn first_lane_of(&self, i: u32) -> Option<V> {
        match &self.insts[i as usize].op {
            Op::Call(f, args) if self.funcs[*f as usize].name.starts_with("dx.op.waveReadLaneFirst.") => {
                args.get(1).copied()
            }
            _ => None,
        }
    }

    /// `opt::ALIKE`: a first-lane read of a value every lane holds alike is the value. The reads
    /// stay in their blocks, without a reader, for the dead code pass. Returns whether one was
    /// taken out.
    pub(super) fn read_alike_directly(&mut self) -> bool {
        let reached = self.reached();
        let run = || (0..self.blocks.len()).filter(|&b| reached[b]).flat_map(|b| self.blocks[b].body.iter().map(move |&i| (i, b)));
        let mut reads = Vec::new();
        for (i, b) in run() {
            if let Op::Call(f, _) = &self.insts[i as usize].op
                && self.funcs[*f as usize].name == "dx.op.discard"
            {
                return false;
            }
            if let Some(v) = self.first_lane_of(i) {
                reads.push((i, b, v));
            }
        }
        if reads.is_empty() {
            return false;
        }
        let Some(alike) = Alike::find(self) else { return false };
        reads.retain(|&(_, b, v)| alike.holds(v, b));
        #[cfg(test)]
        LEFT_OUT.with(|f| {
            if let Some(f) = &*f.borrow() {
                f(self, reads.iter().map(|r| r.0).collect());
            }
        });
        let mut kinds = self.heap_index_kinds();
        let mut repl: Vec<Option<V>> = vec![None; self.insts.len()];
        let mut any = false;
        for (i, _, v) in reads {
            let v = super::opt::resolve(&repl, v);
            if let V::Inst(x) = v {
                let both = kinds[i as usize] | kinds[x as usize];
                if both == 3 {
                    continue;
                }
                kinds[x as usize] = both;
            }
            repl[i as usize] = Some(v);
            any = true;
        }
        if any {
            for inst in &mut self.insts {
                super::opt::map_operands(&mut inst.op, |v| super::opt::resolve(&repl, v));
            }
            for blk in &mut self.blocks {
                if let Some(Term::CondBr(c, t, f)) = blk.term {
                    blk.term = Some(Term::CondBr(super::opt::resolve(&repl, c), t, f));
                }
            }
        }
        any
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: told of the module and the reads about to be left out of it.
    pub(crate) static LEFT_OUT: std::cell::RefCell<Option<Box<dyn Fn(&Module, Vec<u32>)>>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
mod tests {
    use super::super::opt::{ALIKE, ALL, DEAD, FOLD};
    use super::super::{Attr, Bin, Cast, pred};
    use super::*;
    use crate::emit::shader::Shader;

    /// The thread group's number (alike in every lane) and the thread's (each its own).
    fn numbers(s: &mut Shader) -> (V, V) {
        let (e, i32t, x) = (s.entry, s.t.i32, s.m.i32(0));
        let group = s.op(e, "groupId.i32", Attr::ReadNone, i32t, 94, &[x]);
        let thread = s.op(e, "threadId.i32", Attr::ReadNone, i32t, 93, &[x]);
        (group, thread)
    }

    fn first(s: &mut Shader, b: usize, v: V) -> V {
        let i32t = s.t.i32;
        s.op(b, "waveReadLaneFirst.i32", Attr::NoUnwind, i32t, 118, &[v])
    }

    fn sink(s: &mut Shader, b: usize, v: V) {
        let h = s.root_uav_handle(0);
        let (zero, undef, mask, align) = (s.m.i32(0), s.m.undef(s.t.i32), s.m.i8(1), s.m.i32(4));
        let args = [h, zero, undef, v, undef, undef, undef, mask, align];
        s.op(b, "rawBufferStore.i32", Attr::NoUnwind, s.t.void, 140, &args);
    }

    /// The first-lane reads left after the pass and the dead code pass.
    fn left(s: &mut Shader) -> usize {
        s.m.optimise(ALIKE | DEAD);
        let m = &s.m;
        let body = m.blocks.iter().flat_map(|b| &b.body);
        body.filter(|&&i| m.first_lane_of(i).is_some()).count()
    }

    #[test]
    fn a_read_of_a_group_value_goes_and_one_of_a_thread_value_stays() {
        let mut s = Shader::new(false);
        let e = s.entry;
        let (group, thread) = numbers(&mut s);
        let sum = s.m.bin(e, Bin::Add, group, group);
        for v in [sum, thread] {
            let r = first(&mut s, e, v);
            sink(&mut s, e, r);
        }
        s.m.terminate(e, Term::Ret);
        assert_eq!(left(&mut s), 1);
    }

    #[test]
    fn a_read_of_nothing_and_of_a_derivative_stay() {
        let mut s = Shader::new(false);
        let (e, i32t, f32t) = (s.entry, s.t.i32, s.t.f32);
        let (group, _) = numbers(&mut s);
        let undef = s.m.undef(i32t);
        let r = first(&mut s, e, undef);
        sink(&mut s, e, r);
        let g = s.m.cast(e, Cast::SiToFp, group, f32t);
        // DerivFineX, and Sqrt of the same operand.
        for op in [85, 24] {
            let d = s.op(e, "unary.f32", Attr::ReadNone, f32t, op, &[g]);
            let d = s.m.cast(e, Cast::Bitcast, d, i32t);
            let r = first(&mut s, e, d);
            sink(&mut s, e, r);
        }
        s.m.terminate(e, Term::Ret);
        assert_eq!(left(&mut s), 2);
    }

    /// `if (c) x = 1 else x = 2`, read at the join.
    fn read_behind_a_branch(by_thread: bool) -> usize {
        let mut s = Shader::new(false);
        let e = s.entry;
        let (group, thread) = numbers(&mut s);
        let (a, b, j) = (s.m.new_block(), s.m.new_block(), s.m.new_block());
        let (zero, one, two) = (s.m.i32(0), s.m.i32(1), s.m.i32(2));
        let c = s.m.cmp(e, pred::EQ, if by_thread { thread } else { group }, zero);
        s.m.terminate(e, Term::CondBr(c, a, b));
        s.m.terminate(a, Term::Br(j));
        s.m.terminate(b, Term::Br(j));
        let i32t = s.t.i32;
        let x = s.m.phi(j, i32t);
        s.m.set_phi(x, vec![(one, a), (two, b)]);
        let r = first(&mut s, j, x);
        sink(&mut s, j, r);
        s.m.terminate(j, Term::Ret);
        left(&mut s)
    }

    #[test]
    fn a_join_is_alike_only_where_lanes_arrive_together() {
        assert_eq!(read_behind_a_branch(false), 0);
        assert_eq!(read_behind_a_branch(true), 1);
    }

    /// Two arms of a thread's branch share a tail that does not end the branch's region: the
    /// tail may run once for each arm, so what it asks the wave may differ behind it.
    #[test]
    fn a_wave_answer_from_code_lanes_may_run_apart_is_not_alike() {
        let mut s = Shader::new(false);
        let e = s.entry;
        let (_, thread) = numbers(&mut s);
        let [a, b, tail, out] = [(); 4].map(|()| s.m.new_block());
        let (zero, one) = (s.m.i32(0), s.m.i32(1));
        let c = s.m.cmp(e, pred::EQ, thread, zero);
        s.m.terminate(e, Term::CondBr(c, a, b));
        let c = s.m.cmp(a, pred::EQ, thread, one);
        s.m.terminate(a, Term::CondBr(c, tail, out));
        s.m.terminate(b, Term::Br(tail));
        let asked = first(&mut s, tail, thread);
        let again = first(&mut s, tail, asked);
        sink(&mut s, tail, again);
        s.m.terminate(tail, Term::Br(out));
        s.m.terminate(out, Term::Ret);
        assert_eq!(left(&mut s), 2);
    }

    /// A waterfall loop: in a round the first lane's value is alike, behind the loop each lane
    /// has the value of its own round.
    #[test]
    fn a_waterfall_loops_value_is_alike_inside_and_not_behind_it() {
        let mut s = Shader::new(false);
        let e = s.entry;
        let (_, thread) = numbers(&mut s);
        let (h, out) = (s.m.new_block(), s.m.new_block());
        s.m.terminate(e, Term::Br(h));
        let x = first(&mut s, h, thread);
        let inside = first(&mut s, h, x);
        sink(&mut s, h, inside);
        let c = s.m.cmp(h, pred::EQ, thread, x);
        s.m.terminate(h, Term::CondBr(c, out, h));
        let behind = first(&mut s, out, x);
        sink(&mut s, out, behind);
        s.m.terminate(out, Term::Ret);
        // `x` itself and the read behind the loop; `inside` is `x`.
        assert_eq!(left(&mut s), 2);
    }

    /// A counted loop all lanes go round together, and one each lane leaves on its own count.
    #[test]
    fn a_counter_is_alike_behind_a_loop_only_if_lanes_leave_together() {
        for by_thread in [false, true] {
            let mut s = Shader::new(false);
            let e = s.entry;
            let (group, thread) = numbers(&mut s);
            let (h, out) = (s.m.new_block(), s.m.new_block());
            let (zero, one, i32t) = (s.m.i32(0), s.m.i32(1), s.t.i32);
            s.m.terminate(e, Term::Br(h));
            let n = s.m.phi(h, i32t);
            let next = s.m.bin(h, Bin::Add, n, one);
            s.m.set_phi(n, vec![(zero, e), (next, h)]);
            let r = first(&mut s, h, n);
            sink(&mut s, h, r);
            let c = s.m.cmp(h, pred::IULT, next, if by_thread { thread } else { group });
            s.m.terminate(h, Term::CondBr(c, h, out));
            let r = first(&mut s, out, next);
            sink(&mut s, out, r);
            s.m.terminate(out, Term::Ret);
            assert_eq!(left(&mut s), usize::from(by_thread), "by thread: {by_thread}");
        }
    }

    #[test]
    fn a_way_round_with_two_ways_in_is_refused() {
        let mut s = Shader::new(false);
        let e = s.entry;
        let (group, _) = numbers(&mut s);
        let (a, b, out) = (s.m.new_block(), s.m.new_block(), s.m.new_block());
        let zero = s.m.i32(0);
        let c = s.m.cmp(e, pred::EQ, group, zero);
        s.m.terminate(e, Term::CondBr(c, a, b));
        let r = first(&mut s, a, group);
        sink(&mut s, a, r);
        s.m.terminate(a, Term::Br(b));
        s.m.terminate(b, Term::CondBr(c, a, out));
        s.m.terminate(out, Term::Ret);
        assert_eq!(left(&mut s), 1);
    }

    #[test]
    fn a_program_with_a_discard_keeps_its_reads() {
        let mut s = Shader::new(true);
        let (e, i32t, void) = (s.entry, s.t.i32, s.t.void);
        let zero = s.m.i32(0);
        let group = s.op(e, "groupId.i32", Attr::ReadNone, i32t, 94, &[zero]);
        let yes = s.m.bool(true);
        s.op(e, "discard", Attr::NoUnwind, void, 82, &[yes]);
        let r = first(&mut s, e, group);
        sink(&mut s, e, r);
        s.m.terminate(e, Term::Ret);
        assert_eq!(left(&mut s), 1);
    }

    /// The loads' handle and a size query's: their indices stay two values.
    #[test]
    fn a_read_that_keeps_two_kinds_of_handle_apart_stays() {
        for nonuniform in [false, true] {
            let mut s = Shader::new(false);
            let (e, handle, i32t) = (s.entry, s.t.handle, s.t.i32);
            let (group, _) = numbers(&mut s);
            let dims = s.m.named_struct("dx.types.Dimensions", vec![i32t; 4]);
            let (no, mark, zero) = (s.m.bool(false), s.m.bool(nonuniform), s.m.i32(0));
            let read = first(&mut s, e, group);
            for (index, mark) in [(read, no), (group, mark)] {
                let h = s.op(e, "createHandleFromHeap", Attr::ReadNone, handle, 218, &[index, no, mark]);
                let d = s.op(e, "getDimensions", Attr::ReadOnly, dims, 72, &[h, zero]);
                let d = s.m.extract(e, d, 0);
                sink(&mut s, e, d);
            }
            s.m.terminate(e, Term::Ret);
            s.m.optimise((ALL | ALIKE) & !FOLD);
            let m = &s.m;
            let reads = m.blocks[e].body.iter().filter(|&&i| m.first_lane_of(i).is_some()).count();
            assert_eq!(reads, usize::from(nonuniform));
        }
    }
}
