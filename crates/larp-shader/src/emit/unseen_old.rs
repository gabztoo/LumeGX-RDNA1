//! Guarded VGPR writes whose kept old value no lane ever reads (`LARP_TRIM_GUARDS=1`).
//!
//! A vector instruction whose EXEC the structurisation cannot prove is lowered with a guard:
//! the lane's result is `select(guard, new, old)`, so a lane outside the console's EXEC keeps
//! the register's old value as the console's does. That old value is needed only where some
//! later reader looks at it in such a lane. Where none does, the pick is left out and the
//! register takes `new` in every lane: the lanes inside the guard get the same value as
//! before, and the lanes outside it hold a value nothing reads.
//!
//! The proof, for a write `w` under guard `g` (a [`Bool`] over atoms that are each defined
//! outside every loop, so `g` is the same function of the lane at every point after `w`):
//! the new value `x` is *needed outside `g`* when some use of it may read it in a lane where
//! `g` is false. A use at instruction `u` (block `bu`) runs only in lanes where `reach[bu]`
//! and `u`'s own guard `gu` hold (`run`).
//!
//! - `reach[bu] && !g` is empty: no lane outside `g` gets to `u` at all; nothing.
//! - `u` reads `x` as an operand: needed unless `run && !g` is empty (lane by lane, a lane
//!   that runs `u` is inside `g`).
//! - `u` writes `x`'s register under its guard (its lanes outside `gu` keep `x`): where
//!   `run && !g` is empty, `x` is needed outside `g` exactly where `u`'s own result is; else
//!   needed.
//! - a phi takes `x`: `x` is needed where the phi's value is (`g` holds alike on both sides).
//! - every read the lowering may make in another lane (lane reads, DPP, swizzles and
//!   permutes, derivatives, whole-wave sections), every read behind a branch a stripped form
//!   left out (`Lower::gone`), and every VGPR value a first-lane read may stand for in an
//!   address (`resource`'s look through `v_readfirstlane_b32`): needed, whatever `g`.
//!
//! The least fixed point of these rules is taken: a value is needed only when a chain of them
//! reaches a reader that sees it. A write whose every VGPR result is not needed outside its
//! guard loses its pick.

use std::collections::{HashMap, HashSet};

use crate::gfx10::{Fields, Operand};
use crate::ir::{Inst, Program, Reg, Value};
use crate::resource::{Resources, Source};
use crate::structure::{Atom, Bool, Bools, Structured};

/// Leave out the old-value pick of guarded VGPR writes whose old value no lane reads
/// ([`unseen_old`]). On by default; `LARP_TRIM_GUARDS=0` keeps every pick.
pub fn trim_guards() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_TRIM_GUARDS").map_or(true, |v| v.trim() != "0"))
}

#[cfg(test)]
thread_local! {
    /// Tests: [`same_loads`] on this thread, in place of the switch.
    pub(super) static TEST_SAME_LOADS: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// A descriptor joined from loads at one fixed address is alike in every lane
/// (`Lower::same_address`), so the branches before the join stay per lane. On by default;
/// `LARP_SAME_LOADS=0` treats such joins as lane-varying.
pub fn same_loads() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_SAME_LOADS.get() {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_SAME_LOADS").map_or(true, |v| v.trim() != "0"))
}

#[derive(Clone, Copy)]
enum Use {
    Inst(usize, usize, Reg),
    /// Block, phi, and the predecessor the value comes in from.
    Phi(usize, usize, usize),
}

/// Blocks on a cycle of the control-flow graph, and each block's strongly connected
/// component (Tarjan).
fn in_loops(p: &Program) -> (Vec<bool>, Vec<usize>) {
    let n = p.blocks.len();
    let (mut index, mut low, mut on) = (vec![usize::MAX; n], vec![0; n], vec![false; n]);
    let (mut stack, mut next, mut out) = (Vec::new(), 0, vec![false; n]);
    let mut comp_of = vec![usize::MAX; n];
    for root in 0..n {
        if index[root] != usize::MAX {
            continue;
        }
        let mut work: Vec<(usize, usize)> = vec![(root, 0)];
        index[root] = next;
        low[root] = next;
        next += 1;
        stack.push(root);
        on[root] = true;
        while let Some(&mut (v, ref mut k)) = work.last_mut() {
            let succ = p.blocks[v].exit.successors();
            if *k < succ.len() {
                let w = succ[*k];
                *k += 1;
                if w == v {
                    out[v] = true;
                }
                if index[w] == usize::MAX {
                    index[w] = next;
                    low[w] = next;
                    next += 1;
                    stack.push(w);
                    on[w] = true;
                    work.push((w, 0));
                } else if on[w] {
                    low[v] = low[v].min(index[w]);
                }
                continue;
            }
            work.pop();
            if let Some(&(u, _)) = work.last() {
                low[u] = low[u].min(low[v]);
            }
            if low[v] == index[v] {
                let mut comp = Vec::new();
                while let Some(w) = stack.pop() {
                    on[w] = false;
                    comp_of[w] = v;
                    comp.push(w);
                    if w == v {
                        break;
                    }
                }
                if comp.len() > 1 {
                    for w in comp {
                        out[w] = true;
                    }
                }
            }
        }
    }
    (out, comp_of)
}

fn vregs(op: &Operand, out: &mut Vec<u8>) {
    if let Operand::Vector { reg, dwords } = *op {
        out.extend((0..dwords).map(|i| reg.wrapping_add(i)));
    }
}

/// Reads another lane's VGPRs (or may, as lowered).
fn cross_lane(inst: &Inst) -> bool {
    let n = inst.name();
    if let Fields::Valu(v) = &inst.fields
        && v.dpp.is_some()
    {
        return true;
    }
    if (n.contains("lane") && n != "v_readfirstlane_b32") || n.starts_with("ds_swizzle") || n.contains("permute") || n.contains("rel") {
        return true;
    }
    if matches!(inst.fields, Fields::Image { .. })
        && (n.starts_with("image_sample") || n.starts_with("image_gather") || n.starts_with("image_get_lod"))
    {
        // implicit derivatives unless an explicit level or gradients
        let t: Vec<&str> = n.split('_').collect();
        return !t.iter().any(|t| matches!(*t, "l" | "lz" | "d" | "cd"));
    }
    false
}

/// Writes every dword of its VGPR destination in each lane it runs (no half or field kept,
/// no accumulation into it): its own destination's old value is read only for the lanes
/// outside EXEC.
fn full_overwrite(inst: &Inst) -> bool {
    let n = inst.name();
    match &inst.fields {
        Fields::Valu(v) => {
            let sixteen = n.contains("16")
                && !(n.starts_with("v_pk_") && !n.contains("mac"))
                && !n.starts_with("v_cvt_pk")
                && !n.starts_with("v_cvt_f32_f16");
            v.dpp.is_none()
                && v.sdwa.is_none()
                && v.opsel & 8 == 0
                && !sixteen
                && !n.contains("mac")
                && !n.contains("dot")
                && !n.contains("lane")
                && !n.contains("rel")
                && !n.contains("swap")
                && !n.starts_with("v_cmpx")
                && !n.starts_with("v_interp")
        }
        Fields::Buffer { lds, tfe, .. } => n.contains("load") && !n.contains("d16") && !lds && !tfe,
        Fields::Image { d16, tfe, lwe, .. } => {
            (n.starts_with("image_sample") || n.starts_with("image_gather") || n.starts_with("image_load"))
                && !d16
                && !tfe
                && !lwe
        }
        Fields::Flat { lds, .. } => n.contains("load") && !n.contains("d16") && !lds,
        Fields::Ds { .. } => n.starts_with("ds_read") && !n.contains("d16"),
        _ => false,
    }
}

/// The VGPRs `inst` reads as operands (not only as the old value of its destination).
fn source_vregs(inst: &Inst) -> Vec<u8> {
    let mut out = Vec::new();
    match &inst.fields {
        Fields::Valu(v) => v.src.iter().for_each(|s| vregs(s, &mut out)),
        Fields::Buffer { addr, .. } => vregs(addr, &mut out),
        Fields::Image { addr, .. } => addr.iter().for_each(|s| vregs(s, &mut out)),
        Fields::Flat { addr, .. } => {
            if let Some(a) = addr {
                vregs(a, &mut out)
            }
        }
        Fields::Ds { addr, data, .. } => {
            if let Some(a) = addr {
                vregs(a, &mut out)
            }
            data.iter().for_each(|s| vregs(s, &mut out));
        }
        _ => {}
    }
    out
}

/// Whether `inst` reads VGPR `r` as an operand (anything but a plain full overwrite: yes).
fn reads_as_operand(inst: &Inst, r: u8) -> bool {
    !full_overwrite(inst) || source_vregs(inst).contains(&r)
}

/// The guarded VGPR writes' new values whose old-value pick can go ([`trim_guards`]).
/// `gone[b]`: block `b` lies behind a branch a stripped form left out (the lowering then
/// adds "the wave is not gone" to its guards): nothing there is trimmed, and every value
/// read there is needed.
pub(super) fn unseen_old(p: &Program, st: &Structured, res: &Resources, gone: &[bool]) -> HashSet<Value> {
    let (looped, comp) = in_loops(p);
    let mut rpo = vec![usize::MAX; p.blocks.len()];
    for (n, b) in crate::ir::reverse_postorder(&p.blocks).into_iter().enumerate() {
        rpo[b] = n;
    }
    let mut def: HashMap<Value, usize> = HashMap::new();
    let mut uses: HashMap<Value, Vec<Use>> = HashMap::new();
    let mut section = vec![Vec::new(); p.blocks.len()];
    for (b, block) in p.blocks.iter().enumerate() {
        let found = super::wave::sections(p, b);
        let mut inside = vec![false; block.insts.len()];
        for (&start, sec) in &found {
            for i in start..=sec.end.min(block.insts.len().saturating_sub(1)) {
                inside[i] = true;
            }
        }
        section[b] = inside;
        for (k, phi) in block.phis.iter().enumerate() {
            def.insert(phi.value, b);
            for (n, &a) in phi.args.iter().enumerate() {
                uses.entry(a).or_default().push(Use::Phi(b, k, n));
            }
        }
        for (i, inst) in block.insts.iter().enumerate() {
            for &(_, w) in &inst.writes {
                def.insert(w, b);
            }
            for &(r, v) in &inst.reads {
                uses.entry(v).or_default().push(Use::Inst(b, i, r));
            }
        }
    }
    // Values read where the lowering may look at other lanes, or behind a gone branch.
    let mut always: HashSet<Value> = HashSet::new();
    for (b, block) in p.blocks.iter().enumerate() {
        for (i, inst) in block.insts.iter().enumerate() {
            let wide = cross_lane(inst) || gone.get(b).copied().unwrap_or(true) || section[b][i];
            if !wide {
                continue;
            }
            for &(r, v) in &inst.reads {
                if matches!(r, Reg::V(_)) {
                    always.insert(v);
                }
            }
        }
    }
    // VGPR values the resource tracing hands the lowering as parts of addresses and
    // descriptors: read where the access is, by the lowering's own rules (a code table's
    // index from the host wave's first lane, a heap index as one value for the wave).
    let mut add = |v: Value, always: &mut HashSet<Value>| {
        if def.contains_key(&v) {
            always.insert(v);
        }
    };
    for (_, a) in &res.scalar {
        if let Some(v) = a.dynamic {
            add(v, &mut always);
        }
    }
    for d in &res.descriptors {
        let mut stack = vec![&d.source];
        while let Some(src) = stack.pop() {
            match src {
                Source::Built { address, .. } => {
                    if let Some(v) = address.dynamic {
                        add(v, &mut always);
                    }
                }
                Source::Fetched { load, .. } => {
                    for &(r, w) in &p.blocks[load.0].insts[load.1].writes {
                        if matches!(r, Reg::V(_)) {
                            add(w, &mut always);
                        }
                    }
                }
                Source::LanePhi { block, args } => {
                    for phi in &p.blocks[*block].phis {
                        if matches!(phi.reg, Reg::V(_)) {
                            add(phi.value, &mut always);
                        }
                    }
                    stack.extend(args.iter().flatten());
                }
                Source::Phi { args, .. } | Source::Select { args, .. } | Source::Lanes { args, .. } => {
                    stack.extend(args.iter())
                }
                Source::Loaded { .. } | Source::Constant(_) => {}
            }
        }
    }
    for &v in &res.waterfall.reads {
        add(v, &mut always);
    }
    let mut bools: Bools = st.bools.clone();
    let is_stable = |g: Bool, bools: &Bools| -> bool {
        bools
            .support(g)
            .iter()
            .flat_map(|a| a.values())
            .all(|v| def.get(&v).is_none_or(|&b| !looped[b]))
    };
    // Candidates by guard.
    let mut by_guard: HashMap<Bool, Vec<Value>> = HashMap::new();
    for (b, block) in p.blocks.iter().enumerate() {
        if gone.get(b).copied().unwrap_or(true) {
            continue;
        }
        for (i, inst) in block.insts.iter().enumerate() {
            let Some(g) = st.guards[b][i] else { continue };
            if section[b][i] || cross_lane(inst) {
                continue;
            }
            for &(r, w) in &inst.writes {
                if matches!(r, Reg::V(_)) {
                    by_guard.entry(g).or_default().push(w);
                }
            }
        }
    }
    // EXEC joins equal to a function of atoms made outside every loop: the largest set of
    // joins (and their functions) for which every incoming mask, with the joins of the set
    // replaced by their functions, is that function. By induction over the joins as they run,
    // each join of the set then holds its function at all times, so it can be replaced by
    // it anywhere (the light loop's EXEC, restored to the mask saved before the loop).
    let mut equiv: Vec<(Bool, Bool)> = Vec::new();
    {
        let mut keys: Vec<Value> = st.phi_masks.keys().copied().collect();
        keys.sort_unstable();
        let mut cand: Vec<(Value, Bool)> =
            keys.iter().filter_map(|&v| bools.var(Atom::Phi(v)).map(|at| (v, at))).collect();
        let subst = |bools: &mut Bools, b: Bool, with: &[(Bool, Bool)]| {
            with.iter().fold(b, |b, &(var, f)| bools.compose(b, var, f))
        };
        loop {
            // each join's guess: its incoming mask over the earliest edge, given the guesses so far
            let mut guess: Vec<(Bool, Bool)> = Vec::new();
            for &(v, at) in &cand {
                let block = def[&v];
                let preds = &p.blocks[block].preds;
                let first = (0..preds.len()).min_by_key(|&n| rpo[preds[n]]).expect("a join has edges");
                let m = subst(&mut bools, st.phi_masks[&v][first], &guess);
                guess.push((at, m));
            }
            let before = cand.len();
            let mut kept = Vec::new();
            for (k, &(v, at)) in cand.iter().enumerate() {
                let f = subst(&mut bools, guess[k].1, &guess);
                let ok = is_stable(f, &bools)
                    && st.phi_masks[&v].iter().all(|&m| subst(&mut bools, m, &guess) == f);
                if ok {
                    kept.push((v, at));
                }
            }
            cand = kept;
            if cand.len() == before {
                // the final functions, with every join of the set replaced
                equiv = guess.iter().map(|&(at, f)| (at, subst(&mut bools, f, &guess))).collect();
                break;
            }
        }
    }
    // (the same few conditions are asked for at every use of every guard's values)
    let mut done: HashMap<Bool, Bool> = HashMap::new();
    let mut subst = |bools: &mut Bools, b: Bool| {
        *done.entry(b).or_insert_with(|| equiv.iter().fold(b, |b, &(var, f)| bools.compose(b, var, f)))
    };
    let mut out = HashSet::new();
    for (g0, cands) in by_guard {
        let g = subst(&mut bools, g0);
        let stable = is_stable(g, &bools);
        let atoms_at: Vec<usize> = bools
            .support(g)
            .iter()
            .flat_map(|a| a.values())
            .filter_map(|v| def.get(&v).copied())
            .collect();
        // EXEC joins (Atom::Phi) that hold only lanes inside `g`: the largest set whose every
        // incoming mask, given the others, lies inside `g` (by induction over the joins as
        // they run, as `structure` finds its tame joins). An unstable `g` is a different
        // function in each pass of its loop: no join is known to stay inside it.
        let mut tame: Vec<Value> = if stable { st.phi_masks.keys().copied().collect() } else { Vec::new() };
        tame.sort_unstable();
        let known = loop {
            let mut known = Bool::TRUE;
            for &v in &tame {
                if let Some(at) = bools.var(Atom::Phi(v)) {
                    let not = bools.not(at);
                    let within = bools.or(not, g);
                    known = bools.and(known, within);
                }
            }
            let before = tame.len();
            tame.retain(|v| {
                st.phi_masks[v].iter().all(|&m| {
                    let m = bools.and(m, known);
                    bools.implies(m, g)
                })
            });
            if tame.len() == before {
                break known;
            }
        };
        let not_g = bools.not(g);
        // what lanes outside `g` can be, given the tame joins
        let not_g = bools.and(not_g, known);
        // x -> values whose being needed makes x needed; and the values needed outright.
        let mut needs: HashMap<Value, Vec<Value>> = HashMap::new();
        let mut needed: HashSet<Value> = HashSet::new();
        let mut work: Vec<Value> = cands.clone();
        let mut visited: HashSet<Value> = HashSet::new();
        let mut outside: HashMap<usize, bool> = HashMap::new();
        let mut empty: HashMap<(usize, usize), bool> = HashMap::new();
        while let Some(x) = work.pop() {
            if !visited.insert(x) {
                continue;
            }
            if always.contains(&x) {
                needed.insert(x);
                continue;
            }
            for u in uses.get(&x).map(Vec::as_slice).unwrap_or(&[]) {
                match *u {
                    Use::Phi(b, k, n) => {
                        // Over a back edge, `g` must be the same function in the next pass:
                        // none of its atoms is made in the loop.
                        let q = p.blocks[b].preds[n];
                        if rpo[q] >= rpo[b] && !stable && atoms_at.iter().any(|&d| comp[d] == comp[b]) {
                            needed.insert(x);
                            continue;
                        }
                        let y = p.blocks[b].phis[k].value;
                        needs.entry(y).or_default().push(x);
                        work.push(y);
                    }
                    Use::Inst(b, i, r) => {
                        // (a VGPR dword read as a scalar: some lane's, which may be outside)
                        let Reg::V(rv) = r else {
                            needed.insert(x);
                            continue;
                        };
                        // Lanes outside `g` that get to `b`.
                        let reach = subst(&mut bools, st.reach[b]);
                        let any = *outside.entry(b).or_insert_with(|| bools.and(reach, not_g) != Bool::FALSE);
                        if !any {
                            continue;
                        }
                        let gu = st.guards[b][i].map(|gu| subst(&mut bools, gu));
                        let inside = *empty.entry((b, i)).or_insert_with(|| {
                            let run = match gu {
                                Some(gu) => bools.and(reach, gu),
                                None => reach,
                            };
                            bools.and(run, not_g) == Bool::FALSE
                        });
                        let inst = &p.blocks[b].insts[i];
                        if !inside && reads_as_operand(inst, rv) {
                            needed.insert(x);
                            continue;
                        }
                        if let (Some(_), Some(y)) = (gu, inst.write(r)) {
                            if inside {
                                needs.entry(y).or_default().push(x);
                                work.push(y);
                            } else {
                                needed.insert(x);
                            }
                        }
                    }
                }
            }
        }
        // Least fixed point: needed spreads back along `needs`.
        let mut back: Vec<Value> = needed.iter().copied().collect();
        while let Some(y) = back.pop() {
            if let Some(xs) = needs.get(&y) {
                for &x in xs {
                    if needed.insert(x) {
                        back.push(x);
                    }
                }
            }
        }
        out.extend(cands.into_iter().filter(|c| !needed.contains(c)));
    }
    if bools.overflowed() {
        return HashSet::new();
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn loops_found() {
        use crate::ir::{Block, Exit, Program};
        let block = |exit, preds: Vec<usize>| Block { offset: 0, preds, phis: Vec::new(), insts: Vec::new(), exit };
        // 0 -> 1 -> 2 -> 1, 2 -> 3
        let p = Program {
            wave64: false,
            vgprs: 0,
            blocks: vec![
                block(Exit::Jump(1), vec![]),
                block(Exit::Jump(2), vec![0, 2]),
                block(Exit::Branch { taken: 1, not_taken: 3 }, vec![1]),
                block(Exit::End, vec![2]),
            ],
            inputs: Vec::new(),
        };
        let (looped, comp) = super::in_loops(&p);
        assert_eq!(looped, vec![false, true, true, false]);
        assert_eq!(comp[1], comp[2]);
    }
}
