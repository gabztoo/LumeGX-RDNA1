//! A budget for a program's loops, put into its finished SPIR-V. A loop that waits for a value in memory, or for a lane
//! mask to empty, never ends when that value is wrong, and the card is lost with it. Here every pass through a loop, or
//! through one inside it, costs one of the `limit` passes the outermost loop has; once they are spent every way out of
//! it and of the loops inside is taken. An outermost loop is come to once in a call, so a count that is never set back
//! is enough. The control flow of the loops stays as it is, only conditions change, so the module stays valid.
//!
//! A loop with no other inside has a smaller budget each time it is come to ([`leaf_limit`]), and a program that spends
//! that has spent all of its outermost loop's: thousands of passes in every pixel of a few draws are already seconds, and
//! the driver gives the card up.
//!
//! In a program whose loops end by themselves the counts are registers, and nothing is written to memory.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;

/// A module with a budget.
pub struct Bounded {
    pub words: Vec<u32>,
    /// Loops, numbered from 0 in the order of their headers.
    pub loops: u32,
    /// Those a spent budget does not end: no way out of theirs is on every way round.
    pub open: Vec<u32>,
}

/// Where a loop that spent its budget is written down as the program ends: the number of the outermost loop and 1. Pixel
/// programs without early tests write nothing: with a write the card would test depth after them, and all of them would
/// run. Nor do helper pixels: a driver may take them out of a loop before its end, and their counts are not theirs then.
#[derive(Clone, Copy)]
pub struct Report {
    pub at: u64,
}

mod op {
    pub const CAPABILITY: u32 = 17;
    pub const MEMORY_MODEL: u32 = 14;
    pub const ENTRY_POINT: u32 = 15;
    pub const EXECUTION_MODE: u32 = 16;
    pub const TYPE_BOOL: u32 = 20;
    pub const TYPE_INT: u32 = 21;
    pub const TYPE_POINTER: u32 = 32;
    pub const CONSTANT: u32 = 43;
    pub const FUNCTION: u32 = 54;
    pub const FUNCTION_END: u32 = 56;
    pub const VARIABLE: u32 = 59;
    pub const LOAD: u32 = 61;
    pub const STORE: u32 = 62;
    pub const CONVERT_U_TO_PTR: u32 = 120;
    pub const I_ADD: u32 = 128;
    pub const LOGICAL_OR: u32 = 166;
    pub const LOGICAL_AND: u32 = 167;
    pub const LOGICAL_NOT: u32 = 168;
    pub const SELECT: u32 = 169;
    pub const I_NOT_EQUAL: u32 = 171;
    pub const U_GREATER: u32 = 172;
    pub const U_LESS_EQUAL: u32 = 178;
    pub const PHI: u32 = 245;
    pub const LOOP_MERGE: u32 = 246;
    pub const SELECTION_MERGE: u32 = 247;
    pub const LABEL: u32 = 248;
    pub const BRANCH: u32 = 249;
    pub const BRANCH_CONDITIONAL: u32 = 250;
    pub const SWITCH: u32 = 251;
    pub const RETURN: u32 = 253;
    pub const RETURN_VALUE: u32 = 254;
    pub const IS_HELPER: u32 = 5381;
}
/// Addressing `PhysicalStorageBuffer64`, and the storage class.
const ADDRESSING: u32 = 5348;
const PHYSICAL: u32 = 5349;
const IN_FUNCTION: u32 = 7;
/// An execution model and an execution mode.
const FRAGMENT: u32 = 4;
const COMPUTE: u32 = 5;
const EARLY_TESTS: u32 = 9;
/// The capability `DemoteToHelperInvocation`, which asking for helper pixels needs.
const DEMOTE: u32 = 5379;

/// The passes a loop with no other inside may make each time it is come to, by the execution model. The same as the
/// title's programs get on D3D12, where no loop of theirs that ends by itself was found to need more.
fn leaf_limit(model: u32) -> u32 {
    match model {
        FRAGMENT => 1 << 7,
        COMPUTE => 1 << 12,
        _ => 1 << 8,
    }
}

struct Block {
    label: u32,
    /// Its instructions after the label, as places in the module.
    body: Vec<usize>,
}

fn code(w: &[u32], at: usize) -> u32 {
    w[at] & 0xFFFF
}

fn operands(w: &[u32], at: usize) -> &[u32] {
    &w[at + 1..at + (w[at] >> 16) as usize]
}

fn emit(out: &mut Vec<u32>, op: u32, operands: &[u32]) {
    out.push((operands.len() as u32 + 1) << 16 | op);
    out.extend_from_slice(operands);
}

/// Where block `k` goes on, with the budget spent if the sides taken then are given.
fn ways(words: &[u32], f: &[Block], place: &HashMap<u32, usize>, leaves: Option<&BTreeMap<usize, u32>>, k: usize) -> Vec<usize> {
    let i = *f[k].body.last().unwrap();
    let o = operands(words, i);
    let to = match (code(words, i), leaves.and_then(|l| l.get(&k))) {
        (op::BRANCH, _) => &o[..1],
        (op::BRANCH_CONDITIONAL, Some(&side)) => &o[1 + side as usize..2 + side as usize],
        (op::BRANCH_CONDITIONAL, None) => &o[1..3],
        (op::SWITCH, _) => &o[1..],
        _ => &[],
    };
    to.iter().filter_map(|l| place.get(l).copied()).collect()
}

/// The loops (places in `found`) that can go round for ever with the budget spent.
fn endless(words: &[u32], f: &[Block], place: &HashMap<u32, usize>, found: &[(usize, u32)], leaves: &BTreeMap<usize, u32>) -> Vec<usize> {
    let (mut state, mut stack, mut out) = (vec![0u8; f.len()], vec![(0, ways(words, f, place, Some(leaves), 0))], Vec::new());
    state[0] = 1;
    while let Some((k, rest)) = stack.last_mut() {
        match rest.pop() {
            Some(to) if state[to] == 1 => out.extend(found.iter().position(|&(head, _)| head == to)),
            Some(to) if state[to] == 0 => {
                state[to] = 1;
                stack.push((to, ways(words, f, place, Some(leaves), to)));
            }
            Some(_) => {}
            None => {
                state[*k] = 2;
                stack.pop();
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// The loops of `found` that lie in no other, each with the loops inside, as ranges of blocks. If there is a way into one
/// past its head, or back to it from outside, which a structured program does not have, the whole function is one.
fn nests(words: &[u32], f: &[Block], place: &HashMap<u32, usize>, found: &[(usize, u32)]) -> Vec<Range<usize>> {
    let mut nests = Vec::<Range<usize>>::new();
    for &(head, merge) in found {
        let end = place[&merge];
        match nests.last_mut() {
            Some(n) if head < n.end => n.end = n.end.max(end),
            _ => nests.push(head..end),
        }
    }
    let odd = |k: usize, to: usize| nests.iter().any(|n| n.contains(&to) && !n.contains(&k) && (to != n.start || k > to));
    if nests.iter().any(Range::is_empty) || (0..f.len()).any(|k| ways(words, f, place, None, k).into_iter().any(|to| odd(k, to))) {
        return vec![0..f.len()];
    }
    nests
}

/// The next free number for a result.
struct Ids(u32);

impl Ids {
    fn take(&mut self) -> u32 {
        self.0 += 1;
        self.0 - 1
    }

    fn some<const N: usize>(&mut self) -> [u32; N] {
        std::array::from_fn(|_| self.take())
    }
}

/// `words` with a budget of `limit` passes for each outermost loop; none if it has no loop.
pub fn bound(words: &[u32], limit: u32, report: Option<Report>) -> Option<Bounded> {
    let (mut at, mut functions, mut first_function) = (5, Vec::<Vec<Block>>::new(), None);
    let (mut boolean, mut int, mut long, mut physical) = (None, None, None, false);
    let (mut model, mut early, mut demote) = (COMPUTE, false, false);
    while at < words.len() {
        let o = operands(words, at);
        match code(words, at) {
            op::CAPABILITY => demote |= o[0] == DEMOTE,
            op::MEMORY_MODEL => physical = o[0] == ADDRESSING,
            op::ENTRY_POINT => model = o[0],
            op::EXECUTION_MODE => early |= o[1] == EARLY_TESTS,
            op::TYPE_BOOL => boolean = Some(o[0]),
            op::TYPE_INT if o[2] == 0 && o[1] == 32 => int = Some(o[0]),
            op::TYPE_INT if o[2] == 0 && o[1] == 64 => long = Some(o[0]),
            op::FUNCTION => {
                first_function.get_or_insert(at);
                functions.push(Vec::new());
            }
            op::FUNCTION_END => {}
            op::LABEL => functions.last_mut()?.push(Block { label: o[0], body: Vec::new() }),
            _ => {
                if let Some(b) = functions.last_mut().and_then(|f| f.last_mut()) {
                    b.body.push(at);
                }
            }
        }
        at += (words[at] >> 16) as usize;
    }
    let (first_function, boolean, int) = (first_function?, boolean?, int?);
    let report = report.filter(|_| physical && (early && demote || model != FRAGMENT)).zip(long);

    let mut ids = Ids(words[3]);
    let mut globals = Vec::new();
    let constant = |ids: &mut Ids, globals: &mut Vec<u32>, value: u32| {
        let c = ids.take();
        emit(globals, op::CONSTANT, &[int, c, value]);
        c
    };
    let leaf = leaf_limit(model).min(limit);
    let [zero, one, most, most_of_leaf, spent_all] = [0, 1, limit, leaf, limit.saturating_add(1)].map(|v| constant(&mut ids, &mut globals, v));
    let pointer = ids.take();
    emit(&mut globals, op::TYPE_POINTER, &[pointer, IN_FUNCTION, int]);
    let report = report.map(|(r, long)| {
        let [to, at] = ids.some();
        emit(&mut globals, op::TYPE_POINTER, &[to, PHYSICAL, int]);
        emit(&mut globals, op::CONSTANT, &[long, at, r.at as u32, (r.at >> 32) as u32]);
        (to, at)
    });

    // What goes in front of an instruction, and the conditions replaced.
    let (mut before, mut conditions) = (HashMap::<usize, Vec<u32>>::new(), HashMap::<usize, u32>::new());
    let (mut loops, mut open) = (0, Vec::new());
    for f in &functions {
        let place: HashMap<u32, usize> = f.iter().enumerate().map(|(k, b)| (b.label, k)).collect();
        let found: Vec<(usize, u32)> = (0..f.len()).filter_map(|k| f[k].body.iter().find(|&&i| code(words, i) == op::LOOP_MERGE).map(|&i| (k, operands(words, i)[0]))).collect();
        if found.is_empty() {
            continue;
        }
        let nests = nests(words, f, &place, &found);
        let passes: Vec<u32> = nests.iter().map(|_| ids.take()).collect();
        let passes_at = |k: usize| passes[nests.iter().position(|n| n.contains(&k)).unwrap()];
        // An outermost loop with no other inside has the smaller budget itself; one inside others a count of its own.
        let inside = |n: &Range<usize>| found.iter().filter(|(head, _)| n.contains(head)).count();
        let limits: Vec<u32> = nests.iter().map(|n| if inside(n) == 1 { most_of_leaf } else { most }).collect();
        let limit_at = |k: usize| limits[nests.iter().position(|n| n.contains(&k)).unwrap()];
        let own: HashMap<usize, u32> = found
            .iter()
            .filter(|&&(head, merge)| leaf < limit && limit_at(head) == most && inside(&(head..place[&merge])) == 1)
            .map(|&(head, _)| (head, ids.take()))
            .collect();
        let end_of = |k: usize| {
            let body = &f[k].body;
            let merge = body.len().checked_sub(2).map(|i| body[i]).filter(|&i| matches!(code(words, i), op::LOOP_MERGE | op::SELECTION_MERGE));
            merge.unwrap_or(*body.last().unwrap())
        };
        let start = before.entry(f[0].body[0]).or_default();
        found.iter().filter_map(|(head, _)| own.get(head)).for_each(|&p| emit(start, op::VARIABLE, &[pointer, p, IN_FUNCTION, zero]));
        passes.iter().for_each(|&p| emit(start, op::VARIABLE, &[pointer, p, IN_FUNCTION, zero]));
        let after_phis = |b: &Block| *b.body.iter().find(|&&i| code(words, i) != op::PHI && code(words, i) != op::VARIABLE).unwrap();

        // The side of each branch that leaves its loop: to the merge block, or to an arm that only goes there.
        // (In order: the driver only knows a program again by the same words.)
        let mut leaves = BTreeMap::<usize, u32>::new();
        for &(head, merge) in &found {
            let inside = head..place[&merge];
            let last = |k: usize| *f[k].body.last().unwrap();
            let out: HashSet<u32> = inside
                .clone()
                .filter(|&k| code(words, last(k)) == op::BRANCH && operands(words, last(k))[0] == merge)
                .map(|k| f[k].label)
                .chain([merge])
                .collect();
            for k in inside.filter(|&k| code(words, last(k)) == op::BRANCH_CONDITIONAL) {
                let o = operands(words, last(k));
                if out.contains(&o[1]) != out.contains(&o[2]) {
                    leaves.entry(k).or_insert(u32::from(out.contains(&o[2])));
                }
            }
        }
        // With the budget spent no way through the function may come back to where it was. Where one does, the way out is
        // behind other branches: each branch of that loop then takes the side nearer to it.
        for &n in &endless(words, f, &place, &found, &leaves) {
            let (head, merge) = found[n];
            let out = place[&merge];
            let mut far = HashMap::from([(out, 0u32)]);
            while let Some((k, d)) = (head..out).filter(|k| !far.contains_key(k)).find_map(|k| Some((k, ways(words, f, &place, None, k).iter().filter(|&&to| to != head).filter_map(|to| far.get(to)).min()? + 1))) {
                far.insert(k, d);
            }
            // (Settled in any order above: once more until no way is shorter.)
            loop {
                let shorter = (head..out).find_map(|k| {
                    let d = ways(words, f, &place, None, k).iter().filter(|&&to| to != head).filter_map(|to| far.get(to)).min()? + 1;
                    (d < far[&k]).then_some((k, d))
                });
                let Some((k, d)) = shorter else { break };
                far.insert(k, d);
            }
            for k in (head..out).filter(|&k| code(words, *f[k].body.last().unwrap()) == op::BRANCH_CONDITIONAL) {
                let o = operands(words, *f[k].body.last().unwrap());
                let d = [o[1], o[2]].map(|l| place.get(&l).filter(|&&to| to != head).and_then(|to| far.get(to)).copied().unwrap_or(u32::MAX));
                if d[0] != d[1] {
                    leaves.insert(k, u32::from(d[1] < d[0]));
                }
            }
        }
        open.extend(endless(words, f, &place, &found, &leaves).iter().map(|&n| loops + n as u32));

        for &(head, merge) in &found {
            let ([had, mut has], passes) = (ids.some(), passes_at(head));
            let start = before.entry(after_phis(&f[head])).or_default();
            emit(start, op::LOAD, &[int, had, passes]);
            emit(start, op::I_ADD, &[int, has, had, one]);
            if let Some(&own) = own.get(&head) {
                let [own_had, own_has, spent, new] = ids.some();
                emit(start, op::LOAD, &[int, own_had, own]);
                emit(start, op::I_ADD, &[int, own_has, own_had, one]);
                emit(start, op::STORE, &[own, own_has]);
                emit(start, op::U_GREATER, &[boolean, spent, own_has, most_of_leaf]);
                emit(start, op::SELECT, &[int, new, spent, spent_all, has]);
                has = new;
                // Every way to the loop from outside sets its count back.
                for k in (0..f.len()).filter(|k| !(head..place[&merge]).contains(k) && ways(words, f, &place, None, *k).contains(&head)) {
                    emit(before.entry(end_of(k)).or_default(), op::STORE, &[own, zero]);
                }
            }
            emit(before.entry(after_phis(&f[head])).or_default(), op::STORE, &[passes, has]);
        }
        for (&k, &side) in &leaves {
            let branch = *f[k].body.last().unwrap();
            let [has, spent, new] = ids.some();
            let end = before.entry(end_of(k)).or_default();
            emit(end, op::LOAD, &[int, has, passes_at(k)]);
            let (test, join) = if side == 0 { (op::U_GREATER, op::LOGICAL_OR) } else { (op::U_LESS_EQUAL, op::LOGICAL_AND) };
            emit(end, test, &[boolean, spent, has, limit_at(k)]);
            emit(end, join, &[boolean, new, operands(words, branch)[0], spent]);
            conditions.insert(branch, new);
        }
        if let Some((to, at)) = report {
            let numbers: Vec<u32> = nests
                .iter()
                .map(|n| loops + found.iter().position(|(head, _)| n.contains(head)).unwrap() as u32 + 1)
                .map(|n| constant(&mut ids, &mut globals, n))
                .collect();
            for end in f.iter().map(|b| *b.body.last().unwrap()).filter(|&i| matches!(code(words, i), op::RETURN | op::RETURN_VALUE)) {
                let tell = before.entry(end).or_default();
                let mut told = zero;
                for ((&passes, &number), &most) in passes.iter().zip(&numbers).zip(&limits).rev() {
                    let [has, spent, first] = ids.some();
                    emit(tell, op::LOAD, &[int, has, passes]);
                    emit(tell, op::U_GREATER, &[boolean, spent, has, most]);
                    emit(tell, op::SELECT, &[int, first, spent, number, told]);
                    told = first;
                }
                let [mut any, write, target, on] = ids.some();
                emit(tell, op::I_NOT_EQUAL, &[boolean, any, told, zero]);
                if model == FRAGMENT {
                    let [helper, real, both] = ids.some();
                    emit(tell, op::IS_HELPER, &[boolean, helper]);
                    emit(tell, op::LOGICAL_NOT, &[boolean, real, helper]);
                    emit(tell, op::LOGICAL_AND, &[boolean, both, any, real]);
                    any = both;
                }
                emit(tell, op::SELECTION_MERGE, &[on, 0]);
                emit(tell, op::BRANCH_CONDITIONAL, &[any, write, on]);
                emit(tell, op::LABEL, &[write]);
                emit(tell, op::CONVERT_U_TO_PTR, &[to, target, at]);
                emit(tell, op::STORE, &[target, told, 2, 4]);
                emit(tell, op::BRANCH, &[on]);
                emit(tell, op::LABEL, &[on]);
            }
        }

        loops += found.len() as u32;
    }
    if loops == 0 {
        return None;
    }
    open.sort_unstable();
    open.dedup();

    let mut out = Vec::with_capacity(words.len() + words.len() / 8);
    out.extend_from_slice(&words[..first_function]);
    out[3] = ids.0;
    out.extend(globals);
    let mut at = first_function;
    while at < words.len() {
        if let Some(new) = before.get(&at) {
            out.extend_from_slice(new);
        }
        let len = (words[at] >> 16) as usize;
        out.extend_from_slice(&words[at..at + len]);
        if let Some(&c) = conditions.get(&at) {
            let first = out.len() - len + 1;
            out[first] = c;
        }
        at += len;
    }
    Some(Bounded { words: out, loops, open })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOOLEAN: u32 = 1;
    const INT: u32 = 2;
    const TRUE: u32 = 5;
    const FALSE: u32 = 6;
    const ONE: u32 = 7;
    /// The program's own count of the passes it made.
    const COUNT: u32 = 9;
    const AT: u64 = 0x7F_1234_5678;

    /// A program under construction, and the next free number.
    struct Program(Vec<u32>, u32);

    impl Program {
        fn new(model: u32, early: bool) -> Self {
            let mut w = vec![0x0723_0203, 0x1_0600, 0, 0, 0];
            emit(&mut w, op::CAPABILITY, &[1]);
            emit(&mut w, op::CAPABILITY, &[DEMOTE]);
            emit(&mut w, op::MEMORY_MODEL, &[ADDRESSING, 1]);
            emit(&mut w, op::ENTRY_POINT, &[model, 20, 0]);
            if early {
                emit(&mut w, op::EXECUTION_MODE, &[20, EARLY_TESTS]);
            }
            emit(&mut w, op::TYPE_BOOL, &[BOOLEAN]);
            emit(&mut w, op::TYPE_INT, &[INT, 32, 0]);
            emit(&mut w, op::TYPE_INT, &[3, 64, 0]);
            emit(&mut w, op::TYPE_POINTER, &[4, IN_FUNCTION, INT]);
            emit(&mut w, 41, &[BOOLEAN, TRUE]);
            emit(&mut w, 42, &[BOOLEAN, FALSE]);
            emit(&mut w, op::CONSTANT, &[INT, ONE, 1]);
            emit(&mut w, op::FUNCTION, &[8, 20, 0, 8]);
            emit(&mut w, op::LABEL, &[21]);
            emit(&mut w, op::VARIABLE, &[4, COUNT, IN_FUNCTION]);
            Program(w, 30)
        }

        fn emit(&mut self, op: u32, operands: &[u32]) {
            emit(&mut self.0, op, operands);
        }

        /// `do { inside; count += 1; } while (!done);`
        fn looped(&mut self, done: u32, inside: impl FnOnce(&mut Self)) {
            let [head, body, next, merge, had, has] = std::array::from_fn(|k| self.1 + k as u32);
            self.1 += 6;
            self.emit(op::BRANCH, &[head]);
            self.emit(op::LABEL, &[head]);
            self.emit(op::LOOP_MERGE, &[merge, next, 0]);
            self.emit(op::BRANCH, &[body]);
            self.emit(op::LABEL, &[body]);
            inside(self);
            self.emit(op::LOAD, &[INT, had, COUNT]);
            self.emit(op::I_ADD, &[INT, has, had, ONE]);
            self.emit(op::STORE, &[COUNT, has]);
            self.emit(op::BRANCH_CONDITIONAL, &[done, merge, next]);
            self.emit(op::LABEL, &[next]);
            self.emit(op::BRANCH, &[head]);
            self.emit(op::LABEL, &[merge]);
        }

        fn end(mut self) -> Vec<u32> {
            self.emit(op::RETURN, &[]);
            self.emit(op::FUNCTION_END, &[]);
            self.0[3] = self.1;
            self.0
        }
    }

    /// Runs the program: the passes it counted, and what it wrote to memory.
    fn run(w: &[u32]) -> (u64, Vec<(u64, u64)>) {
        run_as(w, false)
    }

    fn run_as(w: &[u32], helper: bool) -> (u64, Vec<(u64, u64)>) {
        let (mut values, mut labels, mut pointers, mut written) = (HashMap::<u32, u64>::new(), HashMap::new(), HashSet::new(), Vec::new());
        let (mut at, mut start) = (5, 0);
        while at < w.len() {
            let o = operands(w, at);
            match code(w, at) {
                41 => _ = values.insert(o[1], 1),
                42 => _ = values.insert(o[1], 0),
                op::CONSTANT => _ = values.insert(o[1], u64::from(o[2]) | u64::from(*o.get(3).unwrap_or(&0)) << 32),
                op::LABEL => _ = labels.insert(o[0], at),
                op::FUNCTION => start = at,
                _ => {}
            }
            at += (w[at] >> 16) as usize;
        }
        at = start;
        for _ in 0..100_000 {
            let o = operands(w, at);
            let v = |k: usize| values[&o[k]];
            let mut next = at + (w[at] >> 16) as usize;
            let made = match code(w, at) {
                op::VARIABLE => o.get(3).map_or(0, |i| values[i]),
                op::LOAD => v(2),
                op::I_ADD => v(2) + v(3),
                op::U_GREATER => u64::from(v(2) > v(3)),
                op::U_LESS_EQUAL => u64::from(v(2) <= v(3)),
                op::I_NOT_EQUAL => u64::from(v(2) != v(3)),
                op::LOGICAL_OR => v(2) | v(3),
                op::LOGICAL_AND => v(2) & v(3),
                op::LOGICAL_NOT => v(2) ^ 1,
                op::IS_HELPER => u64::from(helper),
                op::SELECT => v(if v(2) != 0 { 3 } else { 4 }),
                op::CONVERT_U_TO_PTR => {
                    pointers.insert(o[1]);
                    v(2)
                }
                other => {
                    match other {
                        op::STORE if pointers.contains(&o[0]) => written.push((v(0), v(1))),
                        op::STORE => {
                            let value = v(1);
                            values.insert(o[0], value);
                        }
                        op::BRANCH => next = labels[&o[0]],
                        op::BRANCH_CONDITIONAL => next = labels[&o[if v(0) != 0 { 1 } else { 2 }]],
                        op::RETURN => return (values[&COUNT], written),
                        _ => {}
                    }
                    at = next;
                    continue;
                }
            };
            values.insert(o[1], made);
            at = next;
        }
        panic!("it does not end");
    }

    fn count(w: &[u32], wanted: u32) -> usize {
        let (mut at, mut n) = (5, 0);
        while at < w.len() {
            n += usize::from(code(w, at) == wanted);
            at += (w[at] >> 16) as usize;
        }
        n
    }

    const TELL: Option<Report> = Some(Report { at: AT });

    /// A loop that ends, one with another inside that never do, and one more: each outermost one has a budget of its own,
    /// and the first that spent it is written down, once.
    #[test]
    fn loops_that_never_end_are_ended_and_the_first_is_named() {
        let mut p = Program::new(COMPUTE, false);
        p.looped(TRUE, |_| {});
        p.looped(FALSE, |p| p.looped(FALSE, |_| {}));
        p.looped(FALSE, |_| {});
        let made = bound(&p.end(), 100, TELL).unwrap();
        assert_eq!((made.loops, made.open.len()), (4, 0));
        let (passes, written) = run(&made.words);
        assert_eq!(written, [(AT, 2)]);
        // One; the first pass around, a hundred inside, and both ways out; and a hundred and one of the last.
        assert_eq!(passes, 1 + 101 + 101);
    }

    /// Every way a loop can lie in others, each endless or not: it always ends, and memory is only written when a budget
    /// was spent.
    #[test]
    fn any_nest_ends() {
        fn nest(p: &mut Program, shape: &mut u32, deep: u32) {
            for _ in 0..1 + (*shape & 1) {
                let done = if *shape & 2 != 0 { TRUE } else { FALSE };
                *shape >>= 2;
                p.looped(done, |p| if deep > 0 { nest(p, shape, deep - 1) });
            }
        }
        for shape in 0..1 << 12 {
            let mut p = Program::new(COMPUTE, false);
            nest(&mut p, &mut { shape }, 2);
            let made = bound(&p.end(), 5, TELL).unwrap();
            assert!(made.open.is_empty());
            let (_, written) = run(&made.words);
            assert!(written.len() <= 1 && written.iter().all(|w| w.0 == AT && (1..=u64::from(made.loops)).contains(&w.1)), "{shape:#x}: {written:?}");
        }
    }

    /// A loop with none inside has the smaller budget each time it is come to: one that ends within it goes on as it was,
    /// however often it is come to, and one that does not takes the loops around it along.
    #[test]
    fn a_loop_with_none_inside_has_a_smaller_budget() {
        for (model, most) in [(FRAGMENT, 128), (COMPUTE, 4096), (0, 256)] {
            let mut p = Program::new(model, true);
            p.looped(FALSE, |_| {});
            assert_eq!(run(&bound(&p.end(), 10_000, TELL).unwrap().words), (most + 1, vec![(AT, 1)]));
            let mut p = Program::new(model, true);
            p.looped(FALSE, |p| p.looped(FALSE, |_| {}));
            assert_eq!(run(&bound(&p.end(), 10_000, TELL).unwrap().words), (most + 2, vec![(AT, 1)]));
        }
        // Come to 500 times and ending each time, it spends only the budget around it (passes of both count; the one
        // that goes over it is the outer loop's, which takes the inner one along once more).
        let mut p = Program::new(FRAGMENT, true);
        p.looped(FALSE, |p| p.looped(TRUE, |_| {}));
        assert_eq!(run(&bound(&p.end(), 1000, TELL).unwrap().words), (1002, vec![(AT, 1)]));
    }

    /// The only write to memory is where the program ends, and is not come to while the budgets hold.
    #[test]
    fn a_program_within_its_budget_writes_nothing() {
        let mut p = Program::new(COMPUTE, false);
        p.looped(TRUE, |p| p.looped(TRUE, |_| {}));
        let made = bound(&p.end(), 100, TELL).unwrap().words;
        assert_eq!(count(&made, op::CONVERT_U_TO_PTR), 1);
        assert_eq!(run(&made), (2, vec![]));
    }

    #[test]
    fn a_pixel_program_writes_only_after_early_tests() {
        for (model, early, writes) in [(COMPUTE, false, 1), (FRAGMENT, true, 1), (FRAGMENT, false, 0)] {
            let mut p = Program::new(model, early);
            p.looped(FALSE, |_| {});
            let made = bound(&p.end(), 100, TELL).unwrap().words;
            assert_eq!(count(&made, op::CONVERT_U_TO_PTR), writes);
            assert_eq!(run(&made).1.len(), writes);
        }
    }

    #[test]
    fn a_helper_pixel_writes_nothing() {
        let mut p = Program::new(FRAGMENT, true);
        p.looped(FALSE, |_| {});
        let made = bound(&p.end(), 100, TELL).unwrap().words;
        assert_eq!(run_as(&made, false).1, [(AT, 1)]);
        assert_eq!(run_as(&made, true).1, []);
    }

    /// A way into a loop past its head: one count for the whole function.
    #[test]
    fn loops_that_are_not_apart_share_their_budget() {
        let counts = |odd: bool| {
            let mut p = Program::new(COMPUTE, false);
            p.looped(TRUE, |_| {});
            if odd {
                // To the body of the loop that follows.
                p.emit(op::BRANCH_CONDITIONAL, &[TRUE, p.1 + 2, p.1 + 3]);
                p.emit(op::LABEL, &[p.1]);
                p.1 += 1;
            }
            p.looped(TRUE, |_| {});
            count(&bound(&p.end(), 100, None).unwrap().words, op::VARIABLE) - 1
        };
        assert_eq!((counts(false), counts(true)), (2, 1));
    }

    /// A program's words are the same each time: the driver finds what it compiled before by them.
    #[test]
    fn the_same_program_gets_the_same_words() {
        let (head, first, next, merge) = (31, 32, 60, 61);
        let mut p = Program::new(COMPUTE, false);
        p.emit(op::BRANCH, &[head]);
        p.emit(op::LABEL, &[head]);
        p.emit(op::LOOP_MERGE, &[merge, next, 0]);
        p.emit(op::BRANCH, &[first]);
        // Sixteen ways out of one loop.
        for k in first..first + 16 {
            p.emit(op::LABEL, &[k]);
            p.emit(op::BRANCH_CONDITIONAL, &[TRUE, merge, if k == first + 15 { next } else { k + 1 }]);
        }
        p.emit(op::LABEL, &[next]);
        p.emit(op::BRANCH, &[head]);
        p.emit(op::LABEL, &[merge]);
        p.1 = 62;
        let w = p.end();
        let made = bound(&w, 100, TELL).unwrap();
        assert_eq!((made.loops, made.open.len()), (1, 0));
        assert!((0..4).all(|_| bound(&w, 100, TELL).unwrap().words == made.words));
    }
}
