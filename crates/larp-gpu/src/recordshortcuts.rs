//! Shortcuts of the mesh records' batch flush (`crate::draw`'s `flush_mesh`), switchable at run
//! time so the old and the new path can be measured in one build.
//!
//! The flush replays a batch of deferred items, and per item and per phase (the compute loop, the
//! draw loop) asked `crate::meshrecords::batch_signature` for the command signature of its
//! ExecuteIndirect: a mutex and a linear search, some 270 to 390 ns a call, 2 x 3,700 calls a
//! frame in the street. A signature is fully determined by its key (the root signature's pointer,
//! the root parameter of the records' address, whether it is the draw's), and about 89% of the
//! items have the key of the item before. [`Reuse`] keeps the last key and signature of one loop
//! for the length of one flush and answers an equal key from it; any other key falls through to
//! `batch_signature`. Nothing survives the flush: the signatures themselves stay in
//! `batch_signature`'s table, which holds the root signature each was made under, so a key's
//! pointer is never another object's while the table has it.
//!
//! `LARP_RECORD_SHORTCUTS=old|new` picks the path (see [`on`] for the default).
//! `LARP_RECORD_SHORTCUTS_ALTERNATE=<n>` switches between them every `n` frame-rate windows (the
//! frame-rate line's), and the line after the frame-rate line says which path the finished window
//! used ([`window`]).
//!
//! The 32-byte record `stand` reads for each entry and that `bytes_word` then reads again is left
//! as it is: the second read is `crate::descriptor::staged_record`'s, which is guarded against a
//! torn read of a record the title or the layer is writing (`read_record`, the stripes); the
//! first is a plain read, so the two are not the same read and the first cannot stand in for the
//! second.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Once, OnceLock};

/// What a command signature is made from (`batch_signature`'s arguments): the root signature's
/// pointer, the root parameter of the records' address, and whether it is the draw's.
pub(crate) type Key = (usize, u32, bool);

/// The last key and signature of one loop of a flush.
///
/// With `on` false it remembers nothing and every call asks `make`, which is the old path.
pub(crate) struct Reuse<S> {
    on: bool,
    last: Option<(Key, S)>,
}

impl<S: PartialEq> Reuse<S> {
    /// A fresh one for one loop of one flush; `on` is [`on`]'s answer read once for the flush.
    pub(crate) fn new(on: bool) -> Self {
        Reuse { on, last: None }
    }

    /// The signature of `key`: the one kept if it is `key`'s, else what `make` gives (kept for
    /// the next call). None, and nothing kept, if `make` gives none.
    ///
    /// Debug builds check a reused signature is the one `make` gives.
    #[inline]
    pub(crate) fn get(&mut self, key: Key, make: impl FnOnce() -> Option<S>) -> Option<&S> {
        if self.on && self.last.as_ref().is_some_and(|(k, _)| *k == key) {
            #[cfg(debug_assertions)]
            {
                let made = make();
                debug_assert!(
                    made.as_ref() == self.last.as_ref().map(|(_, s)| s),
                    "record shortcuts: the signature kept for {key:?} is not the one made for it"
                );
            }
            return self.last.as_ref().map(|(_, s)| s);
        }
        match make() {
            // (Off: held only to lend it; the next call asks again.)
            Some(s) => {
                self.last = Some((key, s));
                self.last.as_ref().map(|(_, s)| s)
            }
            None => {
                self.last = None;
                None
            }
        }
    }
}

/// Whether the shortcuts are on now.
static ON: AtomicBool = AtomicBool::new(false);
static STARTED: Once = Once::new();

/// What `LARP_RECORD_SHORTCUTS` asks for at the start.
fn asked() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED.get_or_init(|| match std::env::var("LARP_RECORD_SHORTCUTS").unwrap_or_default().trim() {
        "old" => false,
        "new" => true,
        "" => DEFAULT_ON,
        other => {
            tracing::warn!("LARP_RECORD_SHORTCUTS={other} is neither old nor new; the default is used");
            DEFAULT_ON
        }
    })
}

/// The path with no `LARP_RECORD_SHORTCUTS`.
const DEFAULT_ON: bool = true;

/// `LARP_RECORD_SHORTCUTS_ALTERNATE=<n>`: the path changes every `n` frame-rate windows.
fn alternate() -> Option<u64> {
    static N: OnceLock<Option<u64>> = OnceLock::new();
    *N.get_or_init(|| {
        std::env::var("LARP_RECORD_SHORTCUTS_ALTERNATE").ok().and_then(|v| v.trim().parse::<u64>().ok()).filter(|&n| n >= 1)
    })
}

/// Whether the shortcuts are used now: one relaxed load once the variable was read.
#[inline]
pub(crate) fn on() -> bool {
    STARTED.call_once(|| ON.store(asked(), Relaxed));
    ON.load(Relaxed)
}

/// Called by the frame-rate line right after it: says which path the window it ended used, and
/// changes the path when the alternation says so. Says nothing unless the variables are set.
pub(crate) fn window() {
    use std::sync::atomic::AtomicU64;
    static WINDOWS: AtomicU64 = AtomicU64::new(0);
    let set = std::env::var_os("LARP_RECORD_SHORTCUTS").is_some();
    if !set && alternate().is_none() {
        return;
    }
    let state = on();
    tracing::info!("record shortcuts window: {}", if state { "new" } else { "old" });
    let Some(n) = alternate() else { return };
    // The window just ended counts; after `n` of them the path changes for the next.
    if WINDOWS.fetch_add(1, Relaxed) + 1 >= n {
        WINDOWS.store(0, Relaxed);
        ON.store(!state, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// A stand-in for a command signature: its identity is its number.
    #[derive(PartialEq, Debug)]
    struct Sig(u32);

    #[test]
    fn equal_key_is_answered_from_the_last() {
        let calls = Cell::new(0);
        let mut r = Reuse::new(true);
        let key = (0x1000, 3, false);
        for _ in 0..5 {
            let s = r.get(key, || {
                calls.set(calls.get() + 1);
                Some(Sig(7))
            });
            assert_eq!(s, Some(&Sig(7)));
        }
        // In release builds only the first call asks; debug builds ask again to compare.
        if !cfg!(debug_assertions) {
            assert_eq!(calls.get(), 1);
        }
    }

    #[test]
    fn another_key_asks_again() {
        let mut r = Reuse::new(true);
        assert_eq!(r.get((1, 0, false), || Some(Sig(1))), Some(&Sig(1)));
        // Each part of the key counts: the root, the parameter, the draw flag.
        assert_eq!(r.get((2, 0, false), || Some(Sig(2))), Some(&Sig(2)));
        assert_eq!(r.get((2, 1, false), || Some(Sig(3))), Some(&Sig(3)));
        assert_eq!(r.get((2, 1, true), || Some(Sig(4))), Some(&Sig(4)));
        // Back to an earlier key is not remembered (one place only): asked again.
        assert_eq!(r.get((2, 0, false), || Some(Sig(2))), Some(&Sig(2)));
    }

    #[test]
    fn off_asks_every_time() {
        let calls = Cell::new(0);
        let mut r = Reuse::new(false);
        for _ in 0..4 {
            r.get((1, 0, true), || {
                calls.set(calls.get() + 1);
                Some(Sig(1))
            });
        }
        assert_eq!(calls.get(), 4);
    }

    #[test]
    fn a_failure_is_not_kept() {
        let mut r = Reuse::new(true);
        assert_eq!(r.get((1, 0, true), || Some(Sig(1))), Some(&Sig(1)));
        assert_eq!(r.get((2, 0, true), || None::<Sig>), None);
        // The key that failed is asked again, and the one before it is not taken for it.
        assert_eq!(r.get((2, 0, true), || None::<Sig>), None);
        assert_eq!(r.get((1, 0, true), || Some(Sig(1))), Some(&Sig(1)));
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "not the one made")]
    fn debug_catches_a_wrong_reuse() {
        let mut r = Reuse::new(true);
        r.get((1, 0, true), || Some(Sig(1)));
        // The same key but another signature: what the shortcut must never do.
        r.get((1, 0, true), || Some(Sig(2)));
    }
}
