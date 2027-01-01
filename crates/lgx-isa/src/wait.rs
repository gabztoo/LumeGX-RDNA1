//! GFX10 wait counters -> gfx1201 ones.
//!
//! GFX10 `vmcnt` counts vector memory loads, samples and BVH ops in one in-order queue, `lgkmcnt` scalar memory and
//! LDS; gfx1201 has a counter per kind (`loadcnt`, `samplecnt`, `bvhcnt`, `kmcnt`, `dscnt`). A `vmcnt(N)` means "all
//! but the newest N issued are done": with the issue order known (a forward dataflow over the program), each kind waits
//! for all but the ones of that kind among the newest N. Where paths disagree on the order, the kind waits to zero.
//! `vscnt` (stores) and `expcnt` keep one kind each and pass through.

use larp_shader::gfx10::{Encoding, Instruction};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Kind {
    Load = 0,
    Sample = 1,
    Bvh = 2,
    Km = 3,
    Ds = 4,
}

const VM: [Kind; 3] = [Kind::Load, Kind::Sample, Kind::Bvh];
const LGKM: [Kind; 2] = [Kind::Km, Kind::Ds];

fn wait_name(k: Kind) -> &'static str {
    match k {
        Kind::Load => "s_wait_loadcnt",
        Kind::Sample => "s_wait_samplecnt",
        Kind::Bvh => "s_wait_bvhcnt",
        Kind::Km => "s_wait_kmcnt",
        Kind::Ds => "s_wait_dscnt",
    }
}

/// One in-order queue (newest last), or unknown order with a set of kinds that may be pending.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Queue {
    ops: Vec<Kind>,
    exact: bool,
    maybe: u8,
}

impl Queue {
    fn empty() -> Self {
        Self { ops: Vec::new(), exact: true, maybe: 0 }
    }
    fn push(&mut self, k: Kind) {
        self.maybe |= 1 << k as u8;
        if self.exact {
            self.ops.push(k);
            if self.ops.len() > 64 {
                self.ops.remove(0);
            }
        }
    }
    fn join(&mut self, o: &Queue) -> bool {
        if self == o {
            return false;
        }
        let maybe = self.maybe | o.maybe;
        let new = Queue { ops: Vec::new(), exact: false, maybe };
        let changed = *self != new;
        *self = new;
        changed
    }
    /// Waits for all but the newest `n`, returns (kind, allowed) for kinds that must wait.
    fn wait(&mut self, n: usize, kinds: &[Kind], out: &mut Vec<(&'static str, u16)>) {
        for &k in kinds {
            let (pending, allowed) = if self.exact {
                let pending = self.ops.iter().filter(|&&o| o == k).count();
                let newest = &self.ops[self.ops.len().saturating_sub(n)..];
                (pending, newest.iter().filter(|&&o| o == k).count())
            } else {
                (if self.maybe >> k as u8 & 1 != 0 { usize::MAX } else { 0 }, 0)
            };
            // Scalar memory returns out of order: only a full wait is meaningful.
            let allowed = if k == Kind::Km { 0 } else { allowed };
            if pending > allowed {
                out.push((wait_name(k), allowed as u16));
                if self.exact {
                    let mut keep = allowed;
                    let mut kept = Vec::with_capacity(self.ops.len());
                    for &o in self.ops.iter().rev() {
                        if o != k {
                            kept.push(o);
                        } else if keep > 0 {
                            keep -= 1;
                            kept.push(o);
                        }
                    }
                    kept.reverse();
                    self.ops = kept;
                    if !self.ops.contains(&k) {
                        self.maybe &= !(1 << k as u8);
                    }
                } else if allowed == 0 {
                    self.maybe &= !(1 << k as u8);
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct State {
    vm: Queue,
    lgkm: Queue,
}

impl State {
    fn empty() -> Self {
        Self { vm: Queue::empty(), lgkm: Queue::empty() }
    }
    fn join(&mut self, o: &State) -> bool {
        let a = self.vm.join(&o.vm);
        let b = self.lgkm.join(&o.lgkm);
        a || b
    }
}

/// The counters a GFX10 instruction adds to.
fn events(i: &Instruction) -> (Option<Kind>, Option<Kind>) {
    let name = i.name().unwrap_or("");
    let returns = |atomic_glc: bool| !name.contains("store") && (!name.contains("atomic") || atomic_glc);
    match i.encoding {
        Encoding::Smem => (None, (!name.starts_with("s_dcache") && name != "s_gl1_inv").then_some(Kind::Km)),
        Encoding::Ds => (None, Some(Kind::Ds)),
        Encoding::Mubuf | Encoding::Mtbuf => {
            let glc = i.words[0] >> 14 & 1 != 0;
            (returns(glc).then_some(Kind::Load), None)
        }
        Encoding::Mimg => {
            let glc = i.words[0] >> 13 & 1 != 0;
            let k = if name.starts_with("image_sample") || name.starts_with("image_gather") || name == "image_get_lod" {
                Kind::Sample
            } else if name.contains("bvh") {
                Kind::Bvh
            } else {
                Kind::Load
            };
            (returns(glc).then_some(k), None)
        }
        Encoding::Global | Encoding::Scratch => {
            let glc = i.words[0] >> 16 & 1 != 0;
            (returns(glc).then_some(Kind::Load), None)
        }
        Encoding::Flat => {
            let glc = i.words[0] >> 16 & 1 != 0;
            (returns(glc).then_some(Kind::Load), Some(Kind::Ds))
        }
        Encoding::Sopp if name == "s_sendmsg" || name == "s_sendmsghalt" => (None, Some(Kind::Km)),
        _ => (None, None),
    }
}

/// The gfx1201 waits for each instruction (by index): empty for instructions that are not waits.
/// `succ[i]` lists the successors of instruction i (indices; `usize::MAX` none).
pub(crate) fn plan(insts: &[Instruction], succ: &[Vec<usize>]) -> Vec<Vec<(&'static str, u16)>> {
    let n = insts.len();
    let mut inn: Vec<Option<State>> = vec![None; n];
    if n > 0 {
        inn[0] = Some(State::empty());
    }
    for _ in 0..16 {
        let mut changed = false;
        for i in 0..n {
            let Some(mut st) = inn[i].clone() else { continue };
            step(&insts[i], &mut st);
            for &s in &succ[i] {
                if s >= n {
                    continue;
                }
                match &mut inn[s] {
                    None => {
                        inn[s] = Some(st.clone());
                        changed = true;
                    }
                    Some(t) => changed |= t.join(&st),
                }
            }
        }
        if !changed {
            break;
        }
    }
    (0..n)
        .map(|i| inn[i].clone().map_or_else(Vec::new, |mut st| step(&insts[i], &mut st)))
        .collect()
}

fn step(i: &Instruction, st: &mut State) -> Vec<(&'static str, u16)> {
    let name = i.name().unwrap_or("");
    let mut w = Vec::new();
    match (i.encoding, name) {
        (Encoding::Sopp, "s_waitcnt") => {
            let imm = i.words[0] & 0xFFFF;
            let vm = (imm & 0xF) | (imm >> 14 & 3) << 4;
            let exp = imm >> 4 & 7;
            let lgkm = imm >> 8 & 0x3F;
            if vm < 63 {
                st.vm.wait(vm as usize, &VM, &mut w);
            }
            if exp < 7 {
                w.push(("s_wait_expcnt", exp as u16));
            }
            if lgkm < 63 {
                st.lgkm.wait(lgkm as usize, &LGKM, &mut w);
            }
        }
        (Encoding::Sopk, "s_waitcnt_vmcnt" | "s_waitcnt_lgkmcnt" | "s_waitcnt_expcnt" | "s_waitcnt_vscnt") => {
            // With an SGPR other than null the count is a register value: wait for all.
            let sreg = i.words[0] >> 16 & 0x7F;
            let imm = if sreg == 125 { (i.words[0] & 0xFFFF) as usize } else { 0 };
            match name {
                "s_waitcnt_vmcnt" => st.vm.wait(imm.min(63), &VM, &mut w),
                "s_waitcnt_lgkmcnt" => st.lgkm.wait(imm.min(63), &LGKM, &mut w),
                "s_waitcnt_expcnt" => w.push(("s_wait_expcnt", imm.min(7) as u16)),
                _ => w.push(("s_wait_storecnt", imm.min(63) as u16)),
            }
        }
        _ => {
            let (vm, lgkm) = events(i);
            if let Some(k) = vm {
                st.vm.push(k);
            }
            if let Some(k) = lgkm {
                st.lgkm.push(k);
            }
        }
    }
    w
}
