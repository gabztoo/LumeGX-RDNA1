//! Whether the times of this run say anything about the layer's speed: only while the memory the card reads all the time is
//! known to be the card's. What must hold is said by who made it so ([`holds`]); whoever has to fall back to RAM says that
//! at once ([`void`]), and it stays said. The log has the state every 600 presents, whatever it is: a run counts if its
//! last such line says so and no line after it takes that back. No line: it does not count.

use std::collections::BTreeSet;
use std::sync::{Mutex, MutexGuard};

/// The title's write-combined heap is laid out by class, with a part on the card.
pub const HEAP: &str = "the title's heap by class";
/// The title's frame heaps have card memory, and it is filled.
pub const FRAMES: &str = "the frame heaps on the card";
/// The layer's own descriptors are card memory.
pub const DESCRIPTORS: &str = "the layer's descriptors on the card";
/// Windows reports none of the card's memory moved into the PC's ([`super::seat`]), when last asked.
pub const SEAT: &str = "Windows' word that no card memory is moved off the card";
const NEEDED: [&str; 4] = [HEAP, FRAMES, DESCRIPTORS, SEAT];

#[derive(Default)]
struct State {
    held: BTreeSet<&'static str>,
    void: BTreeSet<&'static str>,
}

impl State {
    fn missing(&self) -> Vec<&'static str> {
        NEEDED.into_iter().filter(|n| !self.held.contains(n)).collect()
    }

    fn counts(&self) -> bool {
        self.void.is_empty() && self.missing().is_empty()
    }
}

static STATE: Mutex<State> = Mutex::new(State { held: BTreeSet::new(), void: BTreeSet::new() });

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// `what`, one of those needed, is so.
pub fn holds(what: &'static str) {
    state().held.insert(what);
}

/// `what` is not so now; it may be again.
pub fn lacks(what: &'static str) {
    state().held.remove(what);
}

/// Something lies in RAM that belongs on the card, or is used otherwise than its making said: from now on the run does not
/// count.
pub fn void(why: &'static str) {
    if state().void.insert(why) {
        tracing::error!("lgx speed: THIS RUN DOES NOT COUNT from here on: {why}");
    }
}

/// Logs the state, always.
pub fn report(presents: u64) {
    let s = state();
    if s.counts() {
        tracing::info!(presents, "lgx speed: this run counts so far");
    } else {
        tracing::error!(presents, fell_back = %s.void.iter().copied().collect::<Vec<_>>().join("; "), missing = %s.missing().join("; "), "lgx speed: THIS RUN DOES NOT COUNT");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_counts_only_with_all_proofs_and_no_fallback() {
        let mut s = State::default();
        assert!(!s.counts(), "nothing known is no proof");
        s.held.extend([HEAP, FRAMES, SEAT]);
        assert_eq!((s.counts(), s.missing()), (false, vec![DESCRIPTORS]));
        s.held.insert(DESCRIPTORS);
        assert!(s.counts());
        s.void.insert("x");
        assert!(!s.counts());
    }
}
