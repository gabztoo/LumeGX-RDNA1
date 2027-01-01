//! The module's graph as SPIR-V wants it: every branch names the block where its ways meet
//! again, every loop its end and its way round.
//!
//! The graph is written anew from its dominator tree. What a block dominates and what its
//! ways reach from more than one side follows it, in reverse postorder; a branch's two sides
//! are nested in it, and all that leave them go through one new block, its merge block, which
//! is no other branch's. Where they are bound for more than one place, the merge block has a
//! phi that says which ([`Sel`]), and tests it: a flag instead of the jump SPIR-V has no name
//! for. A loop's ways out all go through its merge block in the same way, its ways round
//! through its continue block; from anywhere in the loop, but not from a loop within, both
//! are plain branches. What only a way out of a loop leads to is written after the loop, not in
//! it, so lanes that left are together there.
//!
//! No block is written twice (but a bare return), so the module does what it did, as often and in
//! the same order. The phis of the old graph are taken apart: a phi at a loop's head stays,
//! any other becomes the phis of the new merge blocks on its ways ([`Point::args`]). A value a loop
//! makes and code after it reads gets phis on the way out ([`Shaper::mend`]).
//!
//! Any graph whose loops have one way in is taken; the others are refused.

use super::*;

/// How a block's ways are kept together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Merge {
    #[default]
    None,
    /// The block where a branch's ways meet.
    Selection(usize),
    Loop { merge: usize, next: usize },
}

/// What [`Module::shape`] adds to the module's blocks.
#[derive(Debug, Default)]
pub(crate) struct Shape {
    /// Per block.
    pub merges: Vec<Merge>,
    /// The blocks to write, each after those that dominate it.
    pub order: Vec<usize>,
    /// Merge blocks no way leads to.
    pub dead: Vec<bool>,
    pub counts: Counts,
}

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Counts {
    pub loops: usize,
    pub selections: usize,
    /// Merge blocks that test where their ways are bound for.
    pub flags: usize,
    /// How deep branches and loops are nested.
    pub depth: usize,
}

/// Branches and loops nested deeper than this are refused: the walk below takes stack for each.
const DEEPEST: usize = 800;

/// Where the ways that came to a point are bound for: blocks of the old graph.
#[derive(Debug, Clone)]
enum Sel {
    One(usize),
    /// The first where the boolean holds, else the second.
    Two(V, usize, usize),
    /// The one whose number this 32-bit value is.
    Many(V, Vec<usize>),
}

impl Sel {
    fn all(&self) -> Vec<usize> {
        match self {
            Sel::One(t) => vec![*t],
            Sel::Two(_, a, b) => vec![*a, *b],
            Sel::Many(_, all) => all.clone(),
        }
    }
}

/// A new block that does not end yet, and where it is bound for.
struct Point {
    at: usize,
    sel: Sel,
    /// By target, what its phis take on this way.
    args: Vec<(usize, Vec<V>)>,
}

struct Loop {
    header: usize,
    parent: Option<usize>,
    /// The new graph's blocks ([`Merge::Loop`]), and the ways to them so far.
    merge: usize,
    next: usize,
    out: Vec<Point>,
    round: Vec<Point>,
}

struct Shaper<'a> {
    m: &'a mut Module,
    old: Vec<Block>,
    shape: Shape,
    /// Of each old block: the innermost loop it is in, and the loop it is the header of.
    of: Vec<Option<usize>>,
    heads: Vec<Option<usize>>,
    loops: Vec<Loop>,
    /// Of each old block: those written after it within its loop, in order.
    kids: Vec<Vec<usize>>,
    /// Of each loop: those written after it.
    after: Vec<Vec<usize>>,
    /// Of each old block: the ways into it but those round a loop.
    ways: Vec<u32>,
    /// Of each old block: its phis that something reads.
    phis: Vec<Vec<u32>>,
    /// What an old phi became.
    now: FxHashMap<u32, V>,
    depth: usize,
}

impl Module {
    /// Writes the graph anew with merge blocks. The module computes what it did, and can still be
    /// written as DXIL. Refused, the module is not to be used.
    pub(crate) fn shape(&mut self) -> Result<Shape, Refused> {
        self.plain_ends()?;
        let (rpo, preds, idom) = self.analyze();
        let n = self.blocks.len();
        let mut place = vec![usize::MAX; n];
        for (k, &b) in rpo.iter().enumerate() {
            place[b] = k;
        }
        let dominates = |a: usize, mut b: usize| {
            while place[b] > place[a] {
                b = idom[b];
            }
            a == b
        };

        // The loops, those around others first.
        let mut of = vec![None; n];
        let mut heads = vec![None; n];
        let mut loops: Vec<Loop> = Vec::new();
        let mut ways = vec![0u32; n];
        for &h in &rpo {
            let mut work = Vec::new();
            for &u in &preds[h] {
                if place[u] < place[h] {
                    ways[h] += 1;
                } else if dominates(h, u) {
                    work.push(u);
                } else {
                    return Err(Refused::TwoWaysIntoALoop { head: h, from: u });
                }
            }
            if work.is_empty() {
                continue;
            }
            let id = loops.len();
            let parent = of[h];
            heads[h] = Some(id);
            of[h] = Some(id);
            while let Some(b) = work.pop() {
                if of[b] != Some(id) {
                    of[b] = Some(id);
                    work.extend(&preds[b]);
                }
            }
            loops.push(Loop { header: h, parent, merge: 0, next: 0, out: Vec::new(), round: Vec::new() });
        }
        // A bare return in a loop stays there: it needs no way out.
        for &b in &rpo {
            if self.blocks[b].term == Some(Term::Ret) && self.blocks[b].body.is_empty() && preds[b].len() == 1 {
                of[b] = of[preds[b][0]];
            }
        }

        // Where each block is written: after the one that dominates it, or after the loop that one
        // is in and it is not.
        let mut kids = vec![Vec::new(); n];
        let mut after = vec![Vec::new(); loops.len()];
        for &b in rpo.iter().skip(1) {
            let home = match heads[b] {
                Some(l) => loops[l].parent,
                None => of[b],
            };
            let mut l = of[idom[b]];
            let mut left = None;
            while l != home {
                let Some(k) = l else { return Err(Refused::Lost { block: b }) };
                left = l;
                l = loops[k].parent;
            }
            match left {
                Some(k) => after[k].push(b),
                None => kids[idom[b]].push(b),
            }
        }

        let live = self.live();
        let phis = self.blocks.iter().map(|b| b.phis.iter().copied().filter(|&i| live[i as usize]).collect()).collect();
        let old = std::mem::take(&mut self.blocks);
        let mut s = Shaper {
            m: self,
            old,
            shape: Shape::default(),
            of,
            heads,
            loops,
            kids,
            after,
            ways,
            phis,
            now: FxHashMap::default(),
            depth: 0,
        };
        let entry = s.start();
        let begin = Point { at: entry, sel: Sel::One(0), args: Vec::new() };
        if s.level(Some(begin), vec![0], None)?.is_some() {
            return Err(Refused::Lost { block: 0 });
        }
        s.rename();
        s.mend();
        s.tidy();
        Ok(s.shape)
    }

    /// A branch with one target is no branch, and a bare return has one way into it.
    fn plain_ends(&mut self) -> Result<(), Refused> {
        if self.blocks.is_empty() {
            return Err(Refused::Open { block: 0 });
        }
        let reached = self.reached();
        let bare: Vec<bool> =
            self.blocks.iter().map(|b| b.term == Some(Term::Ret) && b.body.is_empty()).collect();
        let mut taken = vec![false; self.blocks.len()];
        for b in 0..reached.len() {
            if !reached[b] {
                continue;
            }
            let mut own = |m: &mut Module, t: usize| {
                if !bare[t] || !std::mem::replace(&mut taken[t], true) {
                    return t;
                }
                let new = m.new_block();
                m.terminate(new, Term::Ret);
                new
            };
            let term = match self.blocks[b].term {
                None => return Err(Refused::Open { block: b }),
                Some(Term::Br(t)) => Term::Br(own(self, t)),
                Some(Term::CondBr(_, t, f)) if t == f => Term::Br(own(self, t)),
                Some(Term::CondBr(c, t, f)) => Term::CondBr(c, own(self, t), own(self, f)),
                Some(Term::Ret) => Term::Ret,
            };
            self.blocks[b].term = Some(term);
        }
        Ok(())
    }
}

/// Which way out of a loop, or round it, a target is.
#[derive(PartialEq, Eq, Clone, Copy)]
enum Way {
    /// To a block of the same loop.
    On,
    Out,
    Round,
}

impl Shaper<'_> {
    /// A new block, not written yet.
    fn block(&mut self) -> usize {
        self.shape.merges.push(Merge::None);
        self.shape.dead.push(false);
        self.m.new_block()
    }

    /// Writes a new block next.
    fn begin(&mut self, b: usize) {
        self.shape.order.push(b);
    }

    fn start(&mut self) -> usize {
        let b = self.block();
        self.begin(b);
        b
    }

    fn within(&self, l: usize, b: usize) -> bool {
        let mut at = self.of[b];
        while let Some(k) = at {
            if k == l {
                return true;
            }
            at = self.loops[k].parent;
        }
        false
    }

    fn way(&self, cur: Option<usize>, to: usize) -> Way {
        match cur {
            Some(l) if self.loops[l].header == to => Way::Round,
            Some(l) if !self.within(l, to) => Way::Out,
            _ => Way::On,
        }
    }

    /// What `to`'s phis take from the old block `from`.
    fn args(&self, from: usize, to: usize) -> Result<Vec<V>, Refused> {
        let take = |&p: &u32| match &self.m.insts[p as usize].op {
            Op::Phi(all) => all.iter().find(|x| x.1 == from).map(|x| x.0).ok_or(Refused::NoValue { block: to, from }),
            _ => Err(Refused::Lost { block: to }),
        };
        self.phis[to].iter().map(take).collect()
    }

    /// The point `at` comes to at the end of the old block `from`, bound for `sel`.
    fn point(&self, at: usize, from: usize, sel: Sel) -> Result<Point, Refused> {
        let args = sel.all().into_iter().map(|t| Ok((t, self.args(from, t)?))).collect::<Result<_, Refused>>()?;
        Ok(Point { at, sel, args })
    }

    /// Writes what follows `p`: the blocks of `todo`, the last first, each where all that lead to it have come.
    /// Gives where the ways past them are bound for; `None` where none goes on.
    fn level(&mut self, p: Option<Point>, mut todo: Vec<usize>, cur: Option<usize>) -> Result<Option<Point>, Refused> {
        self.depth += 1;
        self.shape.counts.depth = self.shape.counts.depth.max(self.depth);
        if self.depth > DEEPEST {
            return Err(Refused::Deep);
        }
        let mut p = p;
        while let Some(y) = todo.pop() {
            let q = p.take().ok_or(Refused::Lost { block: y })?;
            let all = q.sel.all();
            if !all.contains(&y) {
                return Err(Refused::Lost { block: y });
            }
            if all.len() == 1 {
                p = self.place(q, y, &mut todo, cur)?;
                continue;
            }
            // Some are bound for a later place: those for `y` go there, and all meet after it.
            self.shape.counts.flags += 1;
            let at = q.at;
            let (test, holds, own, rest) = self.split(q, |t| t == y);
            let (inner, merge) = (self.block(), self.block());
            self.begin(inner);
            let end = self.level(Some(Point { at: inner, ..own }), vec![y], cur)?;
            if let Some(e) = &end {
                self.m.terminate(e.at, Term::Br(merge));
            }
            // The place after `y`, where all others are bound for and `y` is not, is the other side of the branch.
            if let (Sel::One(z), Some(e)) = (&rest.sel, &end)
                && let z = *z
                && todo.last() == Some(&z)
                && !e.sel.all().contains(&z)
            {
                todo.pop();
                let side = self.start();
                self.select(at, test, holds, inner, side, merge);
                let other = self.level(Some(Point { at: side, ..rest }), vec![z], cur)?;
                if let Some(e) = &other {
                    self.m.terminate(e.at, Term::Br(merge));
                }
                p = self.join(merge, end.into_iter().chain(other).collect());
                continue;
            }
            self.select(at, test, holds, inner, merge, merge);
            p = self.join(merge, std::iter::once(rest).chain(end).collect());
        }
        self.depth -= 1;
        Ok(p)
    }

    /// Ends `at` with a branch to `yes` where `test` is `holds`, else to `no`.
    fn select(&mut self, at: usize, test: V, holds: bool, yes: usize, no: usize, merge: usize) {
        self.shape.counts.selections += 1;
        self.shape.merges[at] = Merge::Selection(merge);
        self.m.terminate(at, if holds { Term::CondBr(test, yes, no) } else { Term::CondBr(test, no, yes) });
    }

    /// Writes the old block `y`, which all of `q`'s ways are bound for.
    fn place(&mut self, q: Point, y: usize, todo: &mut Vec<usize>, cur: Option<usize>) -> Result<Option<Point>, Refused> {
        let args = q.args.into_iter().find(|a| a.0 == y).map(|a| a.1).unwrap_or_default();
        let Some(l) = self.heads[y] else {
            for (&p, &v) in self.phis[y].iter().zip(&args) {
                self.now.insert(p, v);
            }
            return self.contents(q.at, y, todo, cur);
        };
        self.shape.counts.loops += 1;
        let (head, body, next, merge) = (self.block(), self.block(), self.block(), self.block());
        self.m.terminate(q.at, Term::Br(head));
        self.begin(head);
        self.shape.merges[head] = Merge::Loop { merge, next };
        self.m.blocks[head].phis = self.phis[y].clone();
        self.m.terminate(head, Term::Br(body));
        (self.loops[l].merge, self.loops[l].next) = (merge, next);

        self.begin(body);
        let mut inner = Vec::new();
        let p = self.contents(body, y, &mut inner, Some(l))?;
        if self.level(p, inner, Some(l))?.is_some() {
            return Err(Refused::Lost { block: y });
        }

        let round = std::mem::take(&mut self.loops[l].round);
        let back = self.join(next, round).ok_or(Refused::Lost { block: y })?;
        self.m.terminate(next, Term::Br(head));
        let back = back.args.into_iter().find(|a| a.0 == y).map(|a| a.1).unwrap_or_default();
        for (k, p) in self.phis[y].clone().into_iter().enumerate() {
            self.m.set_phi(V::Inst(p), vec![(args[k], q.at), (back[k], next)]);
        }

        todo.extend(self.after[l].iter().rev());
        let out = std::mem::take(&mut self.loops[l].out);
        let p = self.join(merge, out);
        Ok(self.settle(p, cur))
    }

    /// Writes what the old block `x` does into `at`, and how it ends.
    fn contents(&mut self, at: usize, x: usize, todo: &mut Vec<usize>, cur: Option<usize>) -> Result<Option<Point>, Refused> {
        let body = std::mem::take(&mut self.old[x].body);
        self.m.blocks[at].body.extend(body);
        let term = self.old[x].term.ok_or(Refused::Open { block: x })?;
        // A side of the branch that nothing else leads to is written within it.
        let sides = match term {
            Term::CondBr(_, t, f) => [t, f],
            _ => [usize::MAX; 2],
        };
        let own = sides.map(|t| t != usize::MAX && self.ways[t] == 1 && self.kids[x].contains(&t));
        todo.extend(self.kids[x].iter().rev().filter(|&&k| !(own[0] && k == sides[0] || own[1] && k == sides[1])));
        let c = match term {
            Term::Ret => {
                self.m.terminate(at, Term::Ret);
                return Ok(None);
            }
            Term::Br(t) => {
                let p = self.point(at, x, Sel::One(t))?;
                return Ok(self.settle(Some(p), cur));
            }
            Term::CondBr(c, t, f) if !own[0] && !own[1] => {
                let p = self.point(at, x, Sel::Two(c, t, f))?;
                return Ok(self.settle(Some(p), cur));
            }
            Term::CondBr(c, ..) => c,
        };
        // The side to write first: one that is `x`'s own; of two, the one that ends there, as
        // the other then needs no nesting.
        let ends = |s: &Self, t: usize| s.old[t].term == Some(Term::Ret);
        let first = usize::from(!own[0] || own[1] && !ends(self, sides[0]) && ends(self, sides[1]));
        let (one, two) = (sides[first], sides[1 - first]);
        let holds = first == 0;
        let merge = self.block();
        let way = self.way(cur, two);
        if way != Way::On {
            // The other leaves the loop or goes round it from here: this one follows.
            let p = self.point(at, x, Sel::One(two))?;
            let to = self.leave(p, way, cur);
            self.select(at, c, holds, merge, to, merge);
            self.begin(merge);
            todo.push(one);
            return Ok(Some(self.point(merge, x, Sel::One(one))?));
        }
        let a = self.start();
        let p = self.point(a, x, Sel::One(one))?;
        let end = self.level(Some(p), vec![one], cur)?;
        let Some(end) = end else {
            self.select(at, c, holds, a, merge, merge);
            self.begin(merge);
            if own[1 - first] {
                todo.push(two);
            }
            return Ok(Some(self.point(merge, x, Sel::One(two))?));
        };
        self.m.terminate(end.at, Term::Br(merge));
        if !own[1 - first] {
            self.select(at, c, holds, a, merge, merge);
            let p = self.point(at, x, Sel::One(two))?;
            return Ok(self.join(merge, vec![p, end]));
        }
        let b = self.start();
        self.select(at, c, holds, a, b, merge);
        let p = self.point(b, x, Sel::One(two))?;
        let other = self.level(Some(p), vec![two], cur)?;
        if let Some(e) = &other {
            self.m.terminate(e.at, Term::Br(merge));
        }
        Ok(self.join(merge, std::iter::once(end).chain(other).collect()))
    }

    /// Notes a way out of the loop `cur` or round it, and gives the block it goes to.
    fn leave(&mut self, p: Point, way: Way, cur: Option<usize>) -> usize {
        let l = &mut self.loops[cur.expect("a loop to leave")];
        if way == Way::Round {
            l.round.push(p);
            l.next
        } else {
            l.out.push(p);
            l.merge
        }
    }

    /// Lets those of `p`'s ways go that leave the loop `cur` or go round it. Gives where the others are.
    fn settle(&mut self, p: Option<Point>, cur: Option<usize>) -> Option<Point> {
        let p = p?;
        let ways: Vec<Way> = p.sel.all().iter().map(|&t| self.way(cur, t)).collect();
        let has = |w: Way| ways.contains(&w);
        let at = p.at;
        if !has(Way::On) {
            if has(Way::Out) && has(Way::Round) {
                self.part(p, cur);
            } else {
                let to = self.leave(p, if has(Way::Out) { Way::Out } else { Way::Round }, cur);
                self.m.terminate(at, Term::Br(to));
            }
            return None;
        }
        if !has(Way::Out) && !has(Way::Round) {
            return Some(p);
        }
        let on: Vec<usize> = p.sel.all().into_iter().filter(|&t| self.way(cur, t) == Way::On).collect();
        let (test, holds, on, rest) = self.split(p, |t| on.contains(&t));
        let merge = self.block();
        let to = if has(Way::Out) && has(Way::Round) {
            let b = self.start();
            self.part(Point { at: b, ..rest }, cur);
            b
        } else {
            self.leave(rest, if has(Way::Out) { Way::Out } else { Way::Round }, cur)
        };
        self.select(at, test, holds, merge, to, merge);
        self.begin(merge);
        Some(Point { at: merge, ..on })
    }

    /// Ends `p`, some of whose ways leave the loop `cur` while the others go round it. Both are the
    /// loop's own blocks, so the branch needs no merge block.
    fn part(&mut self, p: Point, cur: Option<usize>) {
        let at = p.at;
        let head = self.loops[cur.expect("a loop to leave")].header;
        let (test, holds, round, out) = self.split(p, |t| t == head);
        let (next, merge) = (self.leave(round, Way::Round, cur), self.leave(out, Way::Out, cur));
        self.m.terminate(at, if holds { Term::CondBr(test, next, merge) } else { Term::CondBr(test, merge, next) });
    }

    /// `p`'s ways to the targets `take` names, and the others, with the test that tells them apart:
    /// the first are those where it is as the boolean given beside it. Both sides have some.
    fn split(&mut self, p: Point, take: impl Fn(usize) -> bool) -> (V, bool, Point, Point) {
        let at = p.at;
        let (own, rest): (Vec<_>, Vec<_>) = p.args.into_iter().partition(|a| take(a.0));
        let (test, holds, a, b) = match p.sel {
            Sel::One(_) => unreachable!("one way is not split"),
            Sel::Two(v, a, b) if take(a) => (v, true, Sel::One(a), Sel::One(b)),
            Sel::Two(v, a, b) => (v, false, Sel::One(b), Sel::One(a)),
            Sel::Many(v, all) => {
                let (a, b): (Vec<_>, Vec<_>) = all.into_iter().partition(|&t| take(t));
                let holds = a.len() <= b.len();
                let mut test = None;
                for &t in if holds { &a } else { &b } {
                    let is = self.is(at, v, t);
                    test = Some(match test {
                        Some(or) => self.m.bin(at, Bin::Or, or, is),
                        None => is,
                    });
                }
                let (a, b) = (self.among(at, v, a), self.among(at, v, b));
                (test.expect("targets on both sides"), holds, a, b)
            }
        };
        (test, holds, Point { at, sel: a, args: own }, Point { at, sel: b, args: rest })
    }

    fn is(&mut self, at: usize, v: V, t: usize) -> V {
        let number = self.m.i32(t as u32);
        self.m.cmp(at, pred::EQ, v, number)
    }

    fn among(&mut self, at: usize, v: V, all: Vec<usize>) -> Sel {
        match all[..] {
            [t] => Sel::One(t),
            [a, b] => Sel::Two(self.is(at, v, a), a, b),
            _ => Sel::Many(v, all),
        }
    }

    /// Begins the block `at`, which the ends of `from` branch to. Gives where they are bound for from there;
    /// `None` where there are none, and the block is dead.
    fn join(&mut self, at: usize, mut from: Vec<Point>) -> Option<Point> {
        self.begin(at);
        if from.len() < 2 {
            let Some(p) = from.pop() else {
                self.shape.dead[at] = true;
                self.m.terminate(at, Term::Ret);
                return None;
            };
            return Some(Point { at, ..p });
        }
        let mut all: Vec<usize> = Vec::new();
        for t in from.iter().flat_map(|p| p.sel.all()) {
            if !all.contains(&t) {
                all.push(t);
            }
        }
        let sel = match all[..] {
            [t] => Sel::One(t),
            [a, b] => {
                let ty = self.m.int(1);
                let phi = self.m.phi(at, ty);
                let mut edges = Vec::new();
                for p in &from {
                    let v = match p.sel {
                        Sel::One(t) => self.m.bool(t == a),
                        Sel::Two(v, x, _) if x == a => v,
                        Sel::Two(v, ..) => {
                            let yes = self.m.bool(true);
                            self.m.bin(p.at, Bin::Xor, v, yes)
                        }
                        Sel::Many(..) => unreachable!("more ways than there are"),
                    };
                    edges.push((v, p.at));
                }
                self.m.set_phi(phi, edges);
                Sel::Two(phi, a, b)
            }
            _ => {
                let ty = self.m.int(32);
                let phi = self.m.phi(at, ty);
                let mut edges = Vec::new();
                for p in &from {
                    let v = match p.sel {
                        Sel::One(t) => self.m.i32(t as u32),
                        Sel::Two(v, x, y) => {
                            let (x, y) = (self.m.i32(x as u32), self.m.i32(y as u32));
                            self.m.select(p.at, v, x, y)
                        }
                        Sel::Many(v, _) => v,
                    };
                    edges.push((v, p.at));
                }
                self.m.set_phi(phi, edges);
                Sel::Many(phi, all.clone())
            }
        };
        let mut args = Vec::new();
        for &t in &all {
            let mut own = Vec::new();
            for (k, p) in self.phis[t].clone().into_iter().enumerate() {
                let ty = self.m.insts[p as usize].ty;
                let nothing = self.m.undef(ty);
                let edges = from
                    .iter()
                    .map(|p| (p.args.iter().find(|a| a.0 == t).map_or(nothing, |a| a.1[k]), p.at))
                    .collect();
                let phi = self.m.phi(at, ty);
                self.m.set_phi(phi, edges);
                own.push(phi);
            }
            args.push((t, own));
        }
        Some(Point { at, sel, args })
    }

    /// Reads what each phi that is gone became in its place.
    fn rename(&mut self) {
        let now = std::mem::take(&mut self.now);
        self.m.read_instead(&now);
    }

    /// Gives a value that is read where its block no longer dominates phis on its ways there. A way past
    /// its block has nothing for it, and does not read it: the old graph had no such way to the reader.
    fn mend(&mut self) {
        let (rpo, preds, idom) = self.m.analyze();
        let tree = Tree::new(&rpo, &idom);
        let mut made = vec![usize::MAX; self.m.insts.len()];
        for &b in &rpo {
            let block = &self.m.blocks[b];
            for &i in block.phis.iter().chain(&block.body) {
                made[i as usize] = b;
            }
        }
        let mut known: FxHashMap<(u32, usize), V> = FxHashMap::default();
        // Phis to fill in: which, for what, where.
        let mut work: Vec<(V, u32, usize)> = Vec::new();
        let mut value = |m: &mut Module, work: &mut Vec<(V, u32, usize)>, v: V, mut b: usize| -> V {
            let V::Inst(i) = v else { return v };
            let home = made[i as usize];
            loop {
                if tree.dominates(home, b) {
                    return v;
                }
                if tree.dominates(b, home) || preds[b].is_empty() {
                    let ty = m.insts[i as usize].ty;
                    return m.undef(ty);
                }
                if let [p] = preds[b][..] {
                    b = p;
                    continue;
                }
                if let Some(&k) = known.get(&(i, b)) {
                    return k;
                }
                let ty = m.insts[i as usize].ty;
                let phi = m.phi(b, ty);
                known.insert((i, b), phi);
                work.push((phi, i, b));
                return phi;
            }
        };
        for &b in &rpo {
            for i in self.m.blocks[b].phis.clone() {
                // (Those made here meanwhile are right as they are.)
                if i as usize >= made.len() {
                    continue;
                }
                let Op::Phi(mut edges) = self.m.insts[i as usize].op.clone() else { continue };
                for e in edges.iter_mut() {
                    e.0 = value(self.m, &mut work, e.0, e.1);
                }
                self.m.insts[i as usize].op = Op::Phi(edges);
            }
            for i in self.m.blocks[b].body.clone() {
                let mut op = self.m.insts[i as usize].op.clone();
                map_operands(&mut op, |v| *v = value(self.m, &mut work, *v, b));
                self.m.insts[i as usize].op = op;
            }
            if let Some(Term::CondBr(c, t, f)) = self.m.blocks[b].term {
                let c = value(self.m, &mut work, c, b);
                self.m.blocks[b].term = Some(Term::CondBr(c, t, f));
            }
            while let Some((phi, i, at)) = work.pop() {
                let edges = preds[at].iter().map(|&p| (value(self.m, &mut work, V::Inst(i), p), p)).collect();
                self.m.set_phi(phi, edges);
            }
        }
    }

    /// Leaves out the phis that take one value on every way that has any, where that value can be read, and those
    /// nothing reads.
    fn tidy(&mut self) {
        let (rpo, _, idom) = self.m.analyze();
        let tree = Tree::new(&rpo, &idom);
        let mut made = vec![usize::MAX; self.m.insts.len()];
        for &b in &rpo {
            let block = &self.m.blocks[b];
            for &i in block.phis.iter().chain(&block.body) {
                made[i as usize] = b;
            }
        }
        let mut now: FxHashMap<u32, V> = FxHashMap::default();
        let latest = |now: &FxHashMap<u32, V>, mut v: V| {
            while let V::Inst(i) = v
                && let Some(&n) = now.get(&i)
            {
                v = n;
            }
            v
        };
        loop {
            let mut again = false;
            for &b in &rpo {
                for &i in &self.m.blocks[b].phis {
                    if now.contains_key(&i) {
                        continue;
                    }
                    let Op::Phi(edges) = &self.m.insts[i as usize].op else { continue };
                    let mut one = None;
                    let mut nothing = None;
                    let mut same = true;
                    for &(v, _) in edges {
                        let v = latest(&now, v);
                        if v == V::Inst(i) || one == Some(v) {
                            continue;
                        }
                        if matches!(v, V::Const(c) if self.m.consts[c as usize].1 == Const::Undef) {
                            nothing = Some(v);
                        } else if one.replace(v).is_some() {
                            same = false;
                            break;
                        }
                    }
                    let Some(v) = one.or(nothing).filter(|_| same) else { continue };
                    if !matches!(v, V::Inst(d) if !tree.dominates(made[d as usize], b)) {
                        now.insert(i, v);
                        again = true;
                    }
                }
            }
            if !again {
                break;
            }
        }
        self.m.read_instead(&now);
        let live = self.m.live();
        for b in &mut self.m.blocks {
            b.phis.retain(|&i| live[i as usize] && !now.contains_key(&i));
        }
    }
}

impl Module {
    /// Reads `now`'s values in place of the instructions they are for.
    fn read_instead(&mut self, now: &FxHashMap<u32, V>) {
        let latest = |v: &mut V| {
            while let V::Inst(i) = *v
                && let Some(&n) = now.get(&i)
            {
                *v = n;
            }
        };
        for b in 0..self.blocks.len() {
            for k in 0..self.blocks[b].phis.len() + self.blocks[b].body.len() {
                let block = &self.blocks[b];
                let i = *block.phis.get(k).unwrap_or_else(|| &block.body[k - block.phis.len()]);
                map_operands(&mut self.insts[i as usize].op, latest);
            }
            if let Some(Term::CondBr(c, ..)) = &mut self.blocks[b].term {
                latest(c);
            }
        }
    }
}

/// The dominator tree by the numbers a walk of it gives: which block dominates which, at once.
struct Tree {
    from: Vec<usize>,
    to: Vec<usize>,
}

impl Tree {
    fn new(rpo: &[usize], idom: &[usize]) -> Self {
        let mut size = vec![0usize; idom.len()];
        for &b in rpo.iter().rev() {
            size[b] += 1;
            if b != rpo[0] {
                size[idom[b]] += size[b];
            }
        }
        let mut from = vec![usize::MAX; idom.len()];
        let mut to = vec![0; idom.len()];
        let mut next = vec![0; idom.len()];
        for &b in rpo {
            let at = if b == rpo[0] { 0 } else { next[idom[b]] };
            if b != rpo[0] {
                next[idom[b]] += size[b];
            }
            (from[b], to[b], next[b]) = (at, at + size[b], at + 1);
        }
        Tree { from, to }
    }

    fn dominates(&self, a: usize, b: usize) -> bool {
        self.from[a] <= self.from[b] && self.from[b] < self.to[a]
    }
}
