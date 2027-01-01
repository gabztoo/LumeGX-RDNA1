//! Mip fields of a T# read by the program itself. Two of them moved between the generations: BASE_LEVEL from word 3
//! bits 12-15 to word 1 bits 25-29, LAST_LEVEL from word 3 bits 16-19 to word 3 bits 15-19. The title reads them with
//! `s_bfe_u32 d, <word 3>, 0x4000c | 0x40010` to shift the size of a view's first mip; the descriptors are the card's,
//! so the read is pointed at the card's place for the field.
//!
//! The same extracts are used on other data (constant-buffer flags), so a read counts only where its source holds word
//! 3 of an 8-dword descriptor load on every way there ([`plan`]).

use larp_shader::gfx10::{Encoding, Fields, Instruction, Operand};

use crate::XlateError;

/// `s_bfe_u32` operands (offset | width << 16): the console's, then the card's.
const BASE_10: u32 = 12 | 4 << 16;
const LAST_10: u32 = 16 | 4 << 16;
const BASE_12: u32 = 25 | 5 << 16;
const LAST_12: u32 = 15 | 5 << 16;

/// Console SGPRs followed.
const REGS: usize = 106;

/// Where a descriptor came from: the load, or the place where the ways from several loads into the same registers meet.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum From {
    Load(usize),
    Met(usize, u8),
}

/// What an SGPR holds: nothing seen yet, dword `.1` of a T#, or anything else.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Holds {
    Unseen,
    Word(From, u8),
    Other,
}

type State = [Holds; REGS];

fn meet(a: Holds, b: Holds, at: usize, reg: usize) -> Holds {
    match (a, b) {
        (Holds::Unseen, x) | (x, Holds::Unseen) => x,
        (a, b) if a == b => a,
        // The same dword of descriptors loaded into the same registers.
        (Holds::Word(_, j), Holds::Word(_, k)) if j == k && reg >= usize::from(k) => Holds::Word(From::Met(at, (reg - usize::from(k)) as u8), k),
        _ => Holds::Other,
    }
}

/// The instructions at which [`plan`] keeps a state: the first, and any reached otherwise than by going on from the one
/// before it alone.
fn leaders(succ: &[Vec<usize>]) -> Vec<bool> {
    let n = succ.len();
    let (mut ways, mut jumped) = (vec![0u32; n], vec![false; n]);
    for (k, to) in succ.iter().enumerate() {
        for &s in to.iter().filter(|&&s| s < n) {
            ways[s] += 1;
            jumped[s] |= s != k + 1 || to.len() != 1;
        }
    }
    (0..n).map(|k| k == 0 || ways[k] != 1 || jumped[k]).collect()
}

/// The new sources of each mip read of a T# (instruction index, register, literal). An error where the card's word is
/// no longer in a register.
pub(crate) fn plan(insts: &[Instruction], fields: &[Fields], succ: &[Vec<usize>], writes: impl Fn(usize) -> Vec<usize>) -> Result<Vec<(usize, u8, u32)>, XlateError> {
    let read = |k: usize| match &fields[k] {
        Fields::Sop { src, .. } if insts[k].name() == Some("s_bfe_u32") => match src[..] {
            [Operand::Scalar { code, dwords: 1 }, Operand::Literal(l @ (BASE_10 | LAST_10))] if usize::from(code) < REGS => Some((code, l)),
            _ => None,
        },
        _ => None,
    };
    if !(0..insts.len()).any(|k| read(k).is_some()) {
        return Ok(Vec::new());
    }
    let n = insts.len();
    if n == 0 {
        return Ok(Vec::new());
    }
    // A state is 106 registers' worth: kept only where ways meet, jumps land and blocks begin, not at every instruction.
    let lead = leaders(succ);
    let mut slot = vec![usize::MAX; n];
    let mut states: Vec<State> = Vec::new();
    for k in (0..n).filter(|&k| lead[k]) {
        slot[k] = states.len();
        states.push([Holds::Unseen; REGS]);
    }
    states[0] = [Holds::Other; REGS];
    let step = |k: usize, state: &mut State| {
        for r in writes(k) {
            state[r] = Holds::Other;
        }
        if let (Encoding::Smem, Some("s_load_dwordx8"), Fields::Smem { data: Some(Operand::Scalar { code, .. }), .. }) = (insts[k].encoding, insts[k].name(), &fields[k]) {
            for w in 0..8 {
                if let Some(o) = state.get_mut(usize::from(*code + w)) {
                    *o = Holds::Word(From::Load(k), w);
                }
            }
        }
    };
    let mut todo = vec![0usize];
    while let Some(mut k) = todo.pop() {
        let mut out = states[slot[k]];
        loop {
            step(k, &mut out);
            if k + 1 >= n || lead[k + 1] || succ[k][..] != [k + 1] {
                break;
            }
            k += 1;
        }
        for &s in succ[k].iter().filter(|&&s| s < n) {
            let mut new = states[slot[s]];
            for (r, v) in new.iter_mut().enumerate() {
                *v = meet(*v, out[r], s, r);
            }
            if new != states[slot[s]] {
                states[slot[s]] = new;
                todo.push(s);
            }
        }
    }
    let mut found = Vec::new();
    let mut state = states[0];
    for k in 0..n {
        if lead[k] {
            state = states[slot[k]];
        }
        if let Some((code, lit)) = read(k)
            && let Holds::Word(from, 3) = state[usize::from(code)]
        {
            if lit == LAST_10 {
                found.push((k, code, LAST_12));
            } else {
                let word1 = state.iter().position(|h| *h == Holds::Word(from, 1));
                let Some(r) = word1 else { return Err(XlateError::Feature("a T#'s first mip read after its word 1 was overwritten".into())) };
                found.push((k, r as u8, BASE_12));
            }
        }
        // (What is never reached holds nothing, loads or not.)
        if state[0] != Holds::Unseen {
            step(k, &mut state);
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use larp_shader::gfx10;

    // GFX10: s_load_dwordx8 s[4 + 4 * r ..], s[0:1], 0
    const LOAD_S8: [u32; 2] = [0xF40C_0200, 0xFA00_0000];
    const LOAD_S0: [u32; 2] = [0xF40C_0000, 0xFA00_0000];
    /// `s_bfe_u32 s20, s<from>, lit`.
    fn bfe(from: u32, lit: u32) -> [u32; 2] {
        [0x9394_FF00 | from, lit]
    }
    fn mov(d: u32, s: u32) -> u32 {
        0xBE80_0300 | d << 16 | s
    }
    const END: u32 = 0xBF81_0000;

    fn planned(words: &[u32]) -> Result<Vec<(usize, u8, u32)>, XlateError> {
        let code: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let insts = gfx10::decode(&code).unwrap();
        let fields: Vec<Fields> = insts.iter().map(|i| i.fields(true)).collect();
        let index = |at: usize| insts.iter().position(|i| i.offset == at).unwrap();
        let succ: Vec<Vec<usize>> = insts
            .iter()
            .enumerate()
            .map(|(k, i)| {
                let to = || index((i.offset as i64 + 4 + 4 * i64::from(i.words[0] as u16 as i16)) as usize);
                match i.name() {
                    Some("s_endpgm") => vec![],
                    Some("s_branch") => vec![to()],
                    Some(n) if n.starts_with("s_cbranch") => vec![k + 1, to()],
                    _ => vec![k + 1],
                }
            })
            .collect();
        plan(&insts, &fields, &succ, |k| match &fields[k] {
            Fields::Sop { dst: Some(Operand::Scalar { code, dwords }), .. } | Fields::Smem { data: Some(Operand::Scalar { code, dwords }), .. } => (*code..*code + *dwords).map(usize::from).collect(),
            _ => Vec::new(),
        })
    }

    #[test]
    fn mip_reads_go_to_the_cards_fields() {
        let w = [&LOAD_S8[..], &bfe(11, BASE_10), &bfe(11, LAST_10), &[END]].concat();
        assert_eq!(planned(&w).unwrap(), [(1, 9, BASE_12), (2, 11, LAST_12)]);
    }

    #[test]
    fn the_same_extracts_of_other_data_stay() {
        // another word of the descriptor, a register nothing loaded, word 3 overwritten, another field of word 3
        for w in [
            [&LOAD_S8[..], &bfe(10, BASE_10), &[END]].concat(),
            [&LOAD_S8[..], &bfe(30, BASE_10), &[END]].concat(),
            [&LOAD_S8[..], &[mov(11, 30)], &bfe(11, BASE_10), &[END]].concat(),
            [&LOAD_S8[..], &bfe(11, 14 << 16), &[END]].concat(),
        ] {
            assert_eq!(planned(&w).unwrap(), []);
        }
    }

    #[test]
    fn word_one_must_still_be_there() {
        let gone = [&LOAD_S8[..], &[mov(9, 30)], &bfe(11, BASE_10), &[END]].concat();
        assert!(matches!(planned(&gone), Err(XlateError::Feature(_))));
        let last = [&LOAD_S8[..], &[mov(9, 30)], &bfe(11, LAST_10), &[END]].concat();
        assert_eq!(planned(&last).unwrap(), [(2, 11, LAST_12)]);
    }

    /// Two ways load different descriptors into the same registers: still a T#; one way only: not.
    #[test]
    fn ways_that_meet() {
        // s_cbranch_scc0 +3; load; s_branch +2; load; bfe
        let both = [&[0xBF84_0003][..], &LOAD_S8, &[0xBF82_0002], &LOAD_S8, &bfe(11, BASE_10), &[END]].concat();
        assert_eq!(planned(&both).unwrap(), [(4, 9, BASE_12)]);
        let one = [&[0xBF84_0003][..], &LOAD_S8, &[0xBF82_0002], &LOAD_S0, &bfe(11, BASE_10), &[END]].concat();
        assert_eq!(planned(&one).unwrap(), []);
    }
}
