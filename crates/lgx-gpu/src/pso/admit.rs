//! The admission gate (`LGX_ADMIT`): the title's programs the layer runs, a scope at a time. With the switch set to a
//! file of the shader index's program names (32 hex digits a line, `#` comments), a pipeline whose programs are not
//! all listed is not made: its draws and dispatches are skipped (counted, `admit.refused`), its programs named once in
//! the log, and nothing of it is compiled. Unset, every program is admitted. A name followed by `later` is admitted, but
//! its pipelines are made at their first use, not when the title creates them: it creates thousands it never draws with.
//!
//! A program's name is a 128-bit hash of the container the title passes (two SipHash-1-3 passes of the standard
//! hasher, seeded, over its length and bytes).

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

use super::key::Hash;
use crate::counters::{Counter, bump};

pub const ADMIT: &str = "LGX_ADMIT";

/// The shader index's name of a program container.
pub fn index_name(container: &[u8]) -> u128 {
    use std::hash::Hasher;
    let half = |seed: u64| {
        let mut h = std::hash::DefaultHasher::new();
        h.write_u64(seed);
        h.write_usize(container.len());
        h.write(container);
        h.finish()
    };
    (u128::from(half(0x584e_575f_6861_7368)) << 64) | u128::from(half(0x9e37_79b9_7f4a_7c15))
}

/// The admitted names, if the gate is on; whether each is for later.
pub(super) fn listed() -> Option<&'static HashMap<u128, bool>> {
    gate().map(|g| &g.programs)
}

struct Gate {
    programs: HashMap<u128, bool>,
    native: bool,
    fallback: bool,
}

/// A restricted list must explicitly cover ray programs and, for software, the title's builder.
pub(crate) fn light_paths() -> (bool, bool) {
    gate().map_or((true, true), |g| (g.native, g.fallback))
}

fn read_gate(text: &str) -> Gate {
    let programs = parse(text);
    let permits = |tag| !programs.is_empty() && text.lines().any(|l| l.trim() == tag);
    Gate { native: permits("# lgx-light native"), fallback: permits("# lgx-light fallback"), programs }
}

fn gate() -> Option<&'static Gate> {
    static L: OnceLock<Option<Gate>> = OnceLock::new();
    L.get_or_init(|| {
        let path = std::env::var(ADMIT).ok().filter(|p| !p.trim().is_empty())?;
        match std::fs::read_to_string(path.trim()) {
            Ok(text) => {
                let gate = read_gate(&text);
                let set = &gate.programs;
                tracing::info!(path = path.trim(), programs = set.len(), later = set.values().filter(|&&l| l).count(), "lgx admit: the gate is on; only listed programs run");
                Some(gate)
            }
            Err(e) => {
                tracing::error!(path = path.trim(), error = %e, "lgx admit: the list could not be read; every program is refused");
                Some(Gate { programs: HashMap::new(), native: false, fallback: false })
            }
        }
    })
    .as_ref()
}

/// The names of a list file, 32 hex digits at the start of each line, and whether `later` follows; blank lines and `#`
/// comments skipped.
pub fn parse(text: &str) -> HashMap<u128, bool> {
    let words = text.lines().map(|l| l.split('#').next().unwrap_or("").split_whitespace());
    words.filter_map(|mut w| Some((u128::from_str_radix(w.next()?, 16).ok()?, w.next() == Some("later")))).collect()
}

/// Whether a pipeline of `programs` is made when the title creates it: none of them is for later.
pub fn at_creation(programs: &[Hash]) -> bool {
    let Some(list) = listed() else { return true };
    let n = names().lock().unwrap_or_else(|e| e.into_inner());
    !programs.iter().filter_map(|h| n.get(h)).any(|x| list.get(x) == Some(&true))
}

/// The index name of a program the layer has seen.
pub fn name(hash: &Hash) -> Option<u128> {
    names().lock().unwrap_or_else(|e| e.into_inner()).get(hash).copied()
}

/// Index names of the programs the layer has seen, by its own hash.
fn names() -> &'static Mutex<HashMap<Hash, u128>> {
    static N: OnceLock<Mutex<HashMap<Hash, u128>>> = OnceLock::new();
    N.get_or_init(Mutex::default)
}

/// A program the title made: its container's index name is kept for the gate and the logs.
pub fn seen(hash: Hash, container: &[u8]) {
    let name = index_name(container);
    names().lock().unwrap_or_else(|e| e.into_inner()).insert(hash, name);
}

/// The index name of program `hash`, as 32 hex digits.
pub fn name_of(hash: &Hash) -> Option<String> {
    names().lock().unwrap_or_else(|e| e.into_inner()).get(hash).map(|n| format!("{n:032x}"))
}

/// Whether a pipeline of `programs` (zero hashes: no stage) runs: every program listed, or the gate off. A refusal is
/// counted and named once per program set.
pub fn admitted(what: &str, programs: &[Hash]) -> bool {
    if super::fog_lamps::on() && programs.iter().filter_map(name).any(super::fog_lamps::is_one) {
        return false;
    }
    if programs.iter().filter_map(name).any(super::wild::is_one) {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::info!(what, "lgx pso: programs that read where no memory is are left out on this card (LARP_DECAL_CUT, LARP_MIRROR_PREPASS keep them)"));
        return false;
    }
    if programs.iter().any(super::simple::left_out) {
        return false;
    }
    let Some(list) = listed() else { return true };
    let n = names().lock().unwrap_or_else(|e| e.into_inner());
    let named: Vec<Option<u128>> = programs.iter().filter(|h| **h != [0; 32]).map(|h| n.get(h).copied()).collect();
    drop(n);
    if named.iter().all(|x| x.is_some_and(|x| list.contains_key(&x))) {
        return true;
    }
    bump(Counter::AdmitRefused);
    static SAID: Mutex<Option<HashSet<Vec<Option<u128>>>>> = Mutex::new(None);
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.get_or_insert_with(Default::default).insert(named.clone()) {
        let text: Vec<String> = named.iter().map(|x| x.map_or_else(|| "unknown".into(), |x| format!("{x:032x}"))).collect();
        tracing::info!(what, programs = %text.join(" "), "lgx admit: refused (not on the list)");
    }
    false
}

#[cfg(test)]
mod tests {
    #[test]
    fn paths_do_not_widen_the_program_list() {
        let original = super::read_gate("1234 later");
        assert!(!original.native && !original.fallback);
        let tagged = super::read_gate("# lgx-light fallback\n1234 later");
        assert!(!tagged.native && tagged.fallback);
        assert_eq!(tagged.programs, original.programs);
        assert!(!super::read_gate("# lgx-light native").native);
        assert!(super::read_gate("# lgx-light native\n1234").native);
    }

    /// Names parse from the start of lines, comments and blanks skipped; the hash is the same for the same bytes and
    /// differs for others.
    #[test]
    fn list_and_names() {
        let s = super::parse("# 2D layer\ncd5be8e76869079f4c0d960859a7b3de VS_Bink\n\n74b8fcf4560804b59e7b8fa9c45f4d37 later\nnot a hash\n");
        assert_eq!(s.len(), 2);
        assert_eq!((s[&0xcd5be8e76869079f4c0d960859a7b3de], s[&0x74b8fcf4560804b59e7b8fa9c45f4d37]), (false, true));
        assert_eq!(super::index_name(b"abc"), super::index_name(b"abc"));
        assert_ne!(super::index_name(b"abc"), super::index_name(b"abd"));
    }
}
