//! Scalar loads from the first 4 GiB, sent to a second view of them.
//!
//! The title reads at offsets from pointers that are null. The console gives zeros there. A PC card has nothing mapped so low
//! and is lost to a scalar load; and what lies so low cannot be had, as Windows holds parts of it. So the layer shows the first
//! 4 GiB a second time, `high` times 4 GiB further up, with zeros wherever the title has nothing, and every scalar load whose
//! address has an upper half of 0 is to read there.
//!
//! - **A pointer of 32 bits**, whose upper half the program sets to 0 itself for its loads and for nothing else: it sets `high`.
//! - **Any other pointer**: a copy with the upper half looked at, in registers of ours, kept as long as it holds.
//! - **A buffer's descriptor the program put together**: its address looked at in place, and put back behind the load. (One read
//!   whole from a table is the layer's own, which has no such address.)

use std::collections::{HashMap, HashSet};

use larp_shader::gfx10::{Encoding, Fields, Instruction, Operand};

use crate::XlateError;
use crate::navi10::{bits, effects, far, target_of};

type R<T> = Result<T, XlateError>;

/// The flag of scalar compares, beside the scalar registers in a set of them. (The number of `null`, which no set has.)
const SCC: u128 = 1 << 125;
/// `s_mov_b32 s0, 0`.
const MOVE_ZERO: u32 = 0xBE80_0380;

/// What changes in a program, by the places of its instructions.
#[derive(Default, Debug)]
pub(crate) struct Low {
    pub before: HashMap<usize, Vec<Vec<u32>>>,
    pub after: HashMap<usize, Vec<Vec<u32>>>,
    /// The first words of instructions that have others.
    pub words: HashMap<usize, u32>,
}

/// Whether a scalar instruction reads and writes the flag.
fn flag(i: &Instruction) -> (bool, bool) {
    let n = i.name().unwrap_or_default();
    let is = |l: &[&str]| l.iter().any(|p| n.starts_with(p));
    let reads = is(&["s_cselect", "s_cmov", "s_addc", "s_subb", "s_cbranch_scc"]);
    // (What is not named here is taken not to write it: that keeps it alive for longer.)
    let writes = match i.encoding {
        Encoding::Sopc => is(&["s_cmp_", "s_bitcmp"]),
        Encoding::Sop2 => is(&["s_add_", "s_sub_", "s_addc_", "s_subb_", "s_and_b", "s_or_b", "s_xor_b", "s_andn2_b", "s_orn2_b", "s_nand_b", "s_nor_b", "s_xnor_b", "s_lshl_b", "s_lshr_b", "s_ashr_i", "s_min_", "s_max_", "s_bfe_"]),
        Encoding::Sopk => is(&["s_cmpk_", "s_addk_"]),
        _ => false,
    };
    (reads, writes)
}

/// The base register of a scalar load by address (`false`) or by a buffer's descriptor (`true`).
fn load(i: &Instruction, wave64: bool) -> Option<(u8, bool)> {
    let name = i.name()?;
    let buffer = name.starts_with("s_buffer_load_dword");
    if !buffer && !name.starts_with("s_load_dword") {
        return None;
    }
    let Fields::Smem { base: Operand::Scalar { code, .. }, .. } = i.fields(wave64) else { return None };
    Some((code, buffer))
}

/// Sets joined where they meet.
struct Joined(Vec<u32>);

impl Joined {
    fn of(&mut self, mut a: usize) -> usize {
        while self.0[a] as usize != a {
            self.0[a] = self.0[self.0[a] as usize];
            a = self.0[a] as usize;
        }
        a
    }
    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.of(a), self.of(b));
        self.0[a] = b as u32;
    }
}

/// The changes to `list`. `high`: how far up the second view lies, 1 to 63; `targets`: the offsets something jumps to. Registers
/// it uses are lost in a ray node test.
pub(crate) fn plan(list: &[Instruction], targets: &HashSet<usize>, wave64: bool, high: u8) -> R<Low> {
    assert!((1..64).contains(&high));
    let mut low = Low::default();
    let loads: Vec<Option<(u8, bool)>> = list.iter().map(|i| load(i, wave64)).collect();
    if loads.iter().all(Option::is_none) {
        return Ok(low);
    }
    let n = list.len();
    let (mut read, mut write) = (vec![0u128; n], vec![0u128; n]);
    let mut used = 0u128;
    let node = |i: &Instruction| i.name().is_some_and(|n| n.starts_with("image_bvh"));
    for (k, i) in list.iter().enumerate() {
        match i.name() {
            Some(_) if node(i) => {
                let Fields::Image { rsrc, .. } = i.fields(wave64) else { continue };
                read[k] = bits(&rsrc);
            }
            Some("s_getpc_b64") => write[k] = 3 << (i.words[0] >> 16 & 0x7F),
            Some("s_setpc_b64") => read[k] = 3 << (i.words[0] & 0xFF),
            _ => {
                let x = effects(i, wave64)?;
                (read[k], write[k]) = (x.read, x.write);
            }
        }
        used |= read[k] | write[k];
        let (r, w) = flag(i);
        read[k] |= if r { SCC } else { 0 };
        write[k] |= if w { SCC } else { 0 };
    }
    // Where each goes on.
    let at: HashMap<usize, usize> = list.iter().enumerate().map(|(k, i)| (i.offset, k)).collect();
    let next: Vec<[Option<usize>; 2]> = (0..n)
        .map(|k| {
            let name = list[k].name().unwrap_or_default();
            let to = match name {
                "s_setpc_b64" => far(list, k).map(|f| f.0),
                _ if list[k].encoding == Encoding::Sopp && (name == "s_branch" || name.starts_with("s_cbranch")) => Some(target_of(&list[k])),
                _ => None,
            };
            let ends = matches!(name, "s_setpc_b64" | "s_branch" | "s_endpgm");
            [(!ends && k + 1 < n).then_some(k + 1), to.and_then(|t| at.get(&t).copied())]
        })
        .collect();
    // What is needed from each instruction on.
    let mut live = vec![0u128; n];
    loop {
        let mut again = false;
        for k in (0..n).rev() {
            let out = next[k].iter().flatten().fold(0, |m, &t| m | live[t]);
            let l = read[k] | out & !write[k];
            again |= l != live[k];
            live[k] = l;
        }
        if !again {
            break;
        }
    }

    // Upper halves that are 0 by the program's word, and used for loads by address only: by register, the values joined where
    // they meet. (Places 0 to n: what comes to an instruction; from n on: what it writes.)
    let mut settled = vec![false; n];
    let uppers = loads.iter().flatten().filter(|l| !l.1).fold(0u128, |m, l| m | 1 << (l.0 + 1));
    for r in (0..108u8).filter(|r| uppers >> r & 1 != 0) {
        let mut sets = Joined((0..2 * n as u32).collect());
        for k in 0..n {
            let from = if write[k] >> r & 1 != 0 { n + k } else { k };
            for &t in next[k].iter().flatten().filter(|t| live[**t] >> r & 1 != 0) {
                sets.join(from, t);
            }
        }
        let mut spoilt: HashSet<usize> = HashSet::new();
        if live[0] >> r & 1 != 0 {
            spoilt.insert(sets.of(0));
        }
        for k in 0..n {
            let as_upper = matches!(loads[k], Some((b, false)) if b + 1 == r);
            // (An offset in the same register is another use of it.)
            let offset = list[k].encoding == Encoding::Smem && list[k].words[1] >> 25 == u32::from(r);
            if read[k] >> r & 1 != 0 && (!as_upper || offset) {
                spoilt.insert(sets.of(k));
            }
            if write[k] >> r & 1 != 0 && list[k].words != [MOVE_ZERO | u32::from(r) << 16] {
                spoilt.insert(sets.of(n + k));
            }
        }
        for k in 0..n {
            if matches!(loads[k], Some((b, false)) if b + 1 == r) && !spoilt.contains(&sets.of(k)) {
                settled[k] = true;
                let set = sets.of(k);
                for d in 0..n {
                    if write[d] >> r & 1 != 0 && sets.of(n + d) == set {
                        low.words.insert(d, MOVE_ZERO + u32::from(high) | u32::from(r) << 16);
                    }
                }
            }
        }
    }

    // Registers read whole from memory on every way: a descriptor in them is the layer's.
    let mut loaded: Vec<Option<u128>> = vec![None; n];
    loaded[0] = Some(0);
    let mut todo = vec![0usize];
    while let Some(k) = todo.pop() {
        let Some(s) = loaded[k] else { continue };
        let s = if loads[k].is_some() { s | write[k] } else { s & !write[k] };
        for &t in next[k].iter().flatten() {
            let new = loaded[t].map_or(s, |l| l & s);
            if loaded[t] != Some(new) {
                loaded[t] = Some(new);
                todo.push(t);
            }
        }
    }
    let table = |k: usize, b: u8| loaded[k].is_none_or(|l| l >> b & 0xF == 0xF);
    let open: Vec<Option<(u8, bool)>> = (0..n).map(|k| loads[k].filter(|&(b, buffer)| if buffer { !table(k, b) } else { !settled[k] })).collect();
    if open.iter().all(Option::is_none) {
        return Ok(low);
    }

    let none = || XlateError::Registers("no scalar registers left for addresses".into());
    let free = |r: u8| used >> r & 1 == 0;
    let pair = (0..106u8).step_by(2).find(|&r| free(r) && free(r + 1)).ok_or_else(none)?;
    // (One more where the flag has to be kept, and for descriptors.)
    let one = (0..108u8).find(|&r| free(r) && r != pair && r != pair + 1);
    let (pair, high) = (u32::from(pair), 0x80 + u32::from(high));
    let keep = |to: u32| vec![0x8500_0000 | to << 16 | 0x80 << 8 | 0x81]; // s_cselect_b32 to, 1, 0
    let back = |from: u32| vec![0xBF07_0000 | 0x80 << 8 | from]; // s_cmp_lg_u32 from, 0
    // The pointer `pair` stands for.
    let mut have: Option<u8> = None;
    for k in 0..n {
        if targets.contains(&list[k].offset) || node(&list[k]) {
            have = None;
        }
        if list[k].name() == Some("s_clause") {
            // Nothing of ours may stand in a clause.
            let len = (list[k].words[0] & 0x3F) as usize + 1;
            if open[k + 1..].iter().take(len).any(Option::is_some) {
                low.words.insert(k, 0xBF80_0000);
            }
        }
        if let Some((b, buffer)) = open[k] {
            let (lower, upper) = (u32::from(b), u32::from(b) + 1);
            if b > 104 {
                return Err(XlateError::Registers("an address in registers it cannot be in".into()));
            }
            let mut put: Vec<Vec<u32>> = Vec::new();
            let flagged = live[k] & SCC != 0;
            let one = if buffer || flagged && have != Some(b) { u32::from(one.ok_or_else(none)?) } else { 0 };
            if buffer {
                have = None;
                put.extend(flagged.then(|| keep(pair)));
                put.push(vec![0x8700_0000 | one << 16 | 0xFF << 8 | upper, 0xFFFF]); // s_and_b32 one, upper, 0xffff
                put.push(vec![0x8500_0000 | one << 16 | high << 8 | 0x80]); // s_cselect_b32 one, 0, high
                put.push(vec![0x8800_0000 | upper << 16 | one << 8 | upper]); // s_or_b32 upper, upper, one
                let mut after: Vec<Vec<u32>> = Vec::new();
                if write[k] >> upper & 1 == 0 {
                    after.push(vec![0x8A00_0000 | upper << 16 | one << 8 | upper]); // s_andn2_b32 upper, upper, one
                }
                after.extend(flagged.then(|| back(pair)));
                low.after.insert(k, after);
            } else {
                if have != Some(b) {
                    put.extend(flagged.then(|| keep(one)));
                    put.push(vec![0xBF06_0000 | 0x80 << 8 | upper]); // s_cmp_eq_u32 upper, 0
                    put.push(vec![0x8500_0000 | pair + 1 << 16 | upper << 8 | high]); // s_cselect_b32 pair+1, high, upper
                    put.push(vec![0xBE80_0300 | pair << 16 | lower]); // s_mov_b32 pair, lower
                    put.extend(flagged.then(|| back(one)));
                    have = Some(b);
                }
                low.words.insert(k, list[k].words[0] & !0x3F | pair >> 1);
            }
            if !put.is_empty() {
                low.before.insert(k, put);
            }
        }
        if have.is_some_and(|b| write[k] >> b & 3 != 0) {
            have = None;
        }
    }
    Ok(low)
}
