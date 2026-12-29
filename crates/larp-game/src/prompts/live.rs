//! Prompts that follow the device in use: an icon that shows a pad's button or the keys bound to
//! its action, and changes while it is on screen.
//!
//! The title picks an icon by a number, one for each pad control. Which keys belong there depends
//! on the action too, so that each pair of a pad's icon and keys gets a number of its own here
//! ([`pair`]). The icon movie served has a class for each ([`super::hook`]).

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The number of the first pair; the title's own icons are below 64.
pub(crate) const FIRST: u32 = 1024;
/// The most pairs: about one a key and pad button in use.
const MOST: usize = 2048;

/// What one number shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pair {
    /// The title's icon while a pad is in use; 0 for none, the keys then show for a pad too.
    pub(crate) pad: u32,
    /// What the key cap says, a word for each key; none for a blank.
    pub(crate) keys: Vec<String>,
}

static PAIRS: Mutex<Vec<Pair>> = Mutex::new(Vec::new());
static KEYS: AtomicBool = AtomicBool::new(true);

fn pairs() -> MutexGuard<'static, Vec<Pair>> {
    PAIRS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn number_in(pairs: &mut Vec<Pair>, pad: u32, keys: &[String]) -> u32 {
    let at = pairs.iter().position(|p| p.pad == pad && p.keys == keys).or_else(|| {
        (pairs.len() < MOST).then(|| {
            pairs.push(Pair { pad, keys: keys.to_vec() });
            pairs.len() - 1
        })
    });
    at.map_or(pad, |at| FIRST + at as u32)
}

/// The number of the icon that shows the title's icon `pad` or `keys`.
pub fn pair(pad: u32, keys: &[String]) -> u32 {
    number_in(&mut pairs(), pad, keys)
}

/// The pair with this number.
#[cfg(any(windows, test))]
pub(crate) fn of(number: u32) -> Option<Pair> {
    pairs().get(number.checked_sub(FIRST)? as usize).cloned()
}

/// How many pairs there are.
#[cfg(any(windows, test))]
pub(crate) fn count() -> usize {
    pairs().len()
}

/// Every pair so far, in the order of their numbers.
#[cfg(any(windows, test))]
pub(crate) fn all() -> Vec<Pair> {
    pairs().clone()
}

/// The device in use from now on: keyboard and mouse, or a pad.
pub fn use_keys(keys: bool) {
    if KEYS.load(Ordering::Relaxed) != keys {
        KEYS.store(keys, Ordering::Relaxed);
    }
}

/// Whether prompts show keys now.
pub fn keys_in_use() -> bool {
    match ALWAYS.load(Ordering::Relaxed) {
        ALWAYS_PAD => false,
        ALWAYS_KEYS => true,
        _ => KEYS.load(Ordering::Relaxed),
    }
}

const ALWAYS_PAD: u8 = 1;
const ALWAYS_KEYS: u8 = 2;
static ALWAYS: AtomicU8 = AtomicU8::new(0);

/// One look whatever is in use (`LARP_PROMPTS` with a style).
pub fn always(keys: bool) {
    ALWAYS.store(if keys { ALWAYS_KEYS } else { ALWAYS_PAD }, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pair_keeps_its_number() {
        let mut pairs = Vec::new();
        let space = ["Space".to_owned()];
        assert_eq!(number_in(&mut pairs, 32, &space), FIRST);
        assert_eq!(number_in(&mut pairs, 30, &space), FIRST + 1);
        assert_eq!(number_in(&mut pairs, 32, &[]), FIRST + 2);
        assert_eq!(number_in(&mut pairs, 32, &space), FIRST);
        assert_eq!(pairs.len(), 3);
    }

    #[test]
    fn past_the_most_the_titles_icon_stands() {
        let mut pairs = vec![Pair { pad: 1, keys: Vec::new() }; MOST];
        assert_eq!(number_in(&mut pairs, 32, &[]), 32);
    }
}
