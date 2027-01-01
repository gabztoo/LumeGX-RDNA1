//! Marks a compute program leaves of its way, put into its finished SPIR-V: ahead of what may never come back (reads and
//! writes by address, of images) each invocation writes down where it is. When the card stands, the marks say which
//! invocations have not ended, and in front of what.

use std::collections::{HashMap, HashSet};

/// Work groups with marks of their own (by the first number of their id), and the invocations of each.
pub const GROUPS: u32 = 4096;
pub const LANES: u32 = 256;
/// The bytes of all marks, a word for each invocation.
pub const BYTES: u64 = (GROUPS * LANES) as u64 * 4;
/// The mark of an invocation that ended. The others are places in the module as it was: the word an instruction starts at.
pub const ENDED: u32 = u32::MAX;
/// Reads by address between two marks.
const READS: u32 = 8;

fn code(w: &[u32], at: usize) -> u32 {
    w[at] & 0xFFFF
}

fn emit(out: &mut Vec<u32>, op: u32, operands: &[u32]) {
    out.push((operands.len() as u32 + 1) << 16 | op);
    out.extend_from_slice(operands);
}

/// `words` with marks at address `at`; none if it is no program this can be done to: one entry point of compute with the
/// ids of its group and of the invocation in it, 16 wide.
pub fn put(words: &[u32], at: u64) -> Option<Vec<u32>> {
    const PHYSICAL: u32 = 5349;
    let (mut int, mut long, mut group, mut local, mut function) = (None, None, None, None, None);
    let (mut vectors, mut buffers) = (HashMap::new(), HashSet::new());
    let mut i = 5;
    while i < words.len() {
        let n = (words[i] >> 16) as usize;
        let o = &words[i + 1..i + n];
        match code(words, i) {
            14 if o[0] != 5348 => return None,
            15 if o[0] != 5 => return None,
            21 if o[1] == 32 && o[2] == 0 => int = Some(o[0]),
            21 if o[1] == 64 && o[2] == 0 => long = Some(o[0]),
            23 => _ = vectors.insert((o[1], o[2]), o[0]),
            71 if o[1] == 11 && o[2] == 26 => group = Some(o[0]),
            71 if o[1] == 11 && o[2] == 27 => local = Some(o[0]),
            // (Uniform and storage buffers.)
            59 if function.is_none() && matches!(o[2], 2 | 12) => _ = buffers.insert(o[1]),
            54 if function.is_some() => return None,
            54 => function = Some(i),
            _ => {}
        }
        i += n;
    }
    let (int, long, group, local, function) = (int?, long?, group?, local?, function?);
    let three = *vectors.get(&(int, 3))?;

    let mut next = words[3];
    let mut id = || {
        next += 1;
        next - 1
    };
    let mut globals = Vec::new();
    let pointer = id();
    emit(&mut globals, 32, &[pointer, PHYSICAL, int]);
    let base = id();
    emit(&mut globals, 43, &[long, base, at as u32, (at >> 32) as u32]);
    let mut numbers = HashMap::new();
    let mut body = Vec::with_capacity(words.len() * 2);
    let mut target = None;
    let mut physical = HashSet::new();
    let (mut started, mut reads) = (false, 0);
    let mut i = function;
    while i < words.len() {
        let n = (words[i] >> 16) as usize;
        let (op, o) = (code(words, i), &words[i + 1..i + n]);
        let mut number = |id: &mut dyn FnMut() -> u32, value: u32| *numbers.entry(value).or_insert_with(|| {
            let c = id();
            emit(&mut globals, 43, &[int, c, value]);
            c
        });
        if op == 248 {
            started = false;
        } else if !started && !matches!(op, 54 | 59 | 245) {
            started = true;
            reads = 0;
        }
        if started && target.is_none() {
            let [all, g, held, first, inside, x, y, row, lane, word, bytes, wide, to, ptr] = std::array::from_fn(|_| id());
            let (most, lanes, sixteen, four) = (number(&mut id, GROUPS - 1), number(&mut id, LANES), number(&mut id, 16), number(&mut id, 4));
            emit(&mut body, 61, &[three, all, group]);
            emit(&mut body, 81, &[int, g, all, 0]);
            emit(&mut body, 199, &[int, held, g, most]);
            emit(&mut body, 132, &[int, first, held, lanes]);
            emit(&mut body, 61, &[three, inside, local]);
            emit(&mut body, 81, &[int, x, inside, 0]);
            emit(&mut body, 81, &[int, y, inside, 1]);
            emit(&mut body, 132, &[int, row, y, sixteen]);
            emit(&mut body, 128, &[int, lane, row, x]);
            emit(&mut body, 128, &[int, word, first, lane]);
            emit(&mut body, 132, &[int, bytes, word, four]);
            emit(&mut body, 113, &[long, wide, bytes]);
            emit(&mut body, 128, &[long, to, base, wide]);
            emit(&mut body, 120, &[pointer, ptr, to]);
            target = Some(ptr);
        }
        let by_address = (op == 61 && physical.contains(&o[2])) || (op == 62 && physical.contains(&o[0]));
        if by_address {
            reads += 1;
        }
        // (Samples, fetches, gathers, reads and writes of images.)
        let mark = match op {
            87..=99 => Some(i as u32),
            _ if by_address && reads % READS == 1 => Some(i as u32),
            253 => Some(ENDED),
            _ => None,
        };
        if let (Some(value), Some(target)) = (mark, target) {
            let value = number(&mut id, value);
            // (Volatile: written at once and as often as said.)
            emit(&mut body, 62, &[target, value, 3, 4]);
        }
        if op == 120 || (matches!(op, 65 | 66) && buffers.contains(&o[2])) {
            physical.insert(o[1]);
        }
        body.extend_from_slice(&words[i..i + n]);
        i += n;
    }
    let mut out = words[..function].to_vec();
    out.extend(globals);
    out.extend(body);
    out[3] = next;
    Some(out)
}

/// Makes every read by address of a module (the `OpLoad`s that name an alignment) volatile; how many.
pub fn volatile_reads(words: &mut [u32]) -> u32 {
    const LOAD: u32 = 61;
    const VOLATILE: u32 = 1;
    const ALIGNED: u32 = 2;
    let (mut i, mut n) = (5, 0);
    while let Some(&head) = words.get(i) {
        let len = (head >> 16) as usize;
        if len == 0 {
            break;
        }
        if head & 0xFFFF == LOAD && len >= 6 && words.get(i + 4).is_some_and(|m| m & ALIGNED != 0) {
            words[i + 4] |= VOLATILE;
            n += 1;
        }
        i += len;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `LGX_MARKS_OF`: a module to put marks in, written beside it as `.marked.spv` for the validator.
    #[test]
    #[ignore = "needs a module"]
    fn a_module_with_marks_is_written() {
        let path = std::env::var("LGX_MARKS_OF").unwrap();
        let words: Vec<u32> = std::fs::read(&path).unwrap().chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect();
        let with = put(&words, 0x7F_FF00_0000).expect("a compute program with the ids");
        assert!(with.len() > words.len());
        std::fs::write(format!("{path}.marked.spv"), with.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<_>>()).unwrap();
    }

    #[test]
    fn reads_by_address_become_volatile() {
        // A load by address (Aligned 4), and one of a variable.
        let mut words = [0, 0, 0, 0, 0, 6 << 16 | 61, 1, 2, 3, 2, 4, 4 << 16 | 61, 1, 5, 6];
        assert_eq!(super::volatile_reads(&mut words), 1);
        assert_eq!((words[9], words[11..].to_vec()), (3, vec![4 << 16 | 61, 1, 5, 6]));
    }
}
