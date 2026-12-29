//! The lists that may name streamed geometry and were not sent yet (`LARP_GEOMETRY_HOLD`).
//!
//! The title releases a buffer without a look at the lists it has recorded and not submitted. The
//! submissions started at the release say nothing of those, so the buffer's space could be another's,
//! or on no memory at all, by the time such a list runs: wrong vertices at best, a page fault of the
//! card at worst. With the switch a list takes a number when it first binds anything ([`Names`]) and
//! gives it up once it is part of a started submission, is reset or goes; a space released meanwhile
//! waits for all numbers given by then (`super::State::held`).
//!
//! - A list whose calls are written down first (`crate::thin`) has its number from its first call on,
//!   and the host list takes one of its own before that is given up.
//! - Any bind counts, not only one that finds a piece: programs also reach pieces through records and
//!   tables no bind looks through.
//! - A list the title sends a second time without a reset has no number the second time.
//! - Not begun lists are not waited for: an open list with nothing in it, idle for many frames, would
//!   keep all that is released.
//!
//! Off by default: it holds more of the card's memory for a while. (The gap was closed first by the
//! Mandy project; this is another way to do it.)

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering::*};
use std::sync::{Mutex, OnceLock};

struct Lists {
    /// The last number given (0: none yet).
    last: u64,
    /// The numbers of the lists not sent.
    unsent: BTreeSet<u64>,
}

static LISTS: Mutex<Lists> = Mutex::new(Lists { last: 0, unsent: BTreeSet::new() });
/// The lowest of [`Lists::unsent`], and the number the first held space waits for (none: the highest
/// value), for a look without a lock.
static OLDEST: AtomicU64 = AtomicU64::new(u64::MAX);
static HELD: AtomicU64 = AtomicU64::new(u64::MAX);

/// `LARP_GEOMETRY_HOLD=1`.
#[inline]
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_GEOMETRY_HOLD").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!("pieces: a released space waits for the lists recorded before it and not sent yet (LARP_GEOMETRY_HOLD)");
        }
        on
    })
}

impl Lists {
    fn enter(&mut self) -> u64 {
        self.last += 1;
        self.unsent.insert(self.last);
        self.last
    }

    /// The last number given, if any list is not sent.
    fn waiting(&self) -> Option<u64> {
        (!self.unsent.is_empty()).then_some(self.last)
    }

    fn oldest(&self) -> u64 {
        self.unsent.first().copied().unwrap_or(u64::MAX)
    }
}

fn lists() -> std::sync::MutexGuard<'static, Lists> {
    LISTS.lock().unwrap_or_else(|e| e.into_inner())
}

/// A list's number while it may name pieces and was not sent (0: none).
#[derive(Default)]
pub(crate) struct Names(AtomicU64);

impl Names {
    /// The list may name pieces from here on: before any address is looked up for it.
    #[inline]
    pub(crate) fn begin(&self) {
        if on() && self.0.load(Relaxed) == 0 {
            self.enter();
        }
    }

    #[cold]
    fn enter(&self) {
        let mut l = lists();
        if self.0.load(Relaxed) == 0 {
            self.0.store(l.enter(), Relaxed);
            OLDEST.store(l.oldest(), Release);
        }
    }

    /// The list was sent (its submission has started), or names nothing any more.
    #[inline]
    pub(crate) fn end(&self) {
        if self.0.load(Relaxed) != 0 {
            self.leave();
        }
    }

    #[cold]
    fn leave(&self) {
        let mut l = lists();
        let number = self.0.swap(0, Relaxed);
        l.unsent.remove(&number);
        OLDEST.store(l.oldest(), Release);
    }
}

impl Drop for Names {
    fn drop(&mut self) {
        self.end();
    }
}

/// The number a space released now waits for, if any list is not sent yet.
pub(super) fn waiting() -> Option<u64> {
    if on() { lists().waiting() } else { None }
}

/// The lowest number of a list not sent yet.
pub(super) fn oldest() -> u64 {
    lists().oldest()
}

/// What the first held space waits for.
pub(super) fn first_held(number: Option<u64>) {
    HELD.store(number.unwrap_or(u64::MAX), Release);
}

/// Whether a held space waits for no list any more.
#[inline]
pub(super) fn some_ready() -> bool {
    HELD.load(Acquire) < OLDEST.load(Acquire)
}

/// `held` spaces wait: said once where they are so many that a list must have been forgotten.
pub(super) fn many(held: usize) {
    if held >= 1 << 16 {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(held, "pieces: released spaces wait for a list recorded long ago and never sent (LARP_GEOMETRY_HOLD; said once)");
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A release waits for the lists begun before it, whichever is sent first, and for none begun later.
    #[test]
    fn a_release_waits_for_the_lists_begun_before_it() {
        let mut l = Lists { last: 0, unsent: BTreeSet::new() };
        assert_eq!((l.waiting(), l.oldest()), (None, u64::MAX));
        let (a, b) = (l.enter(), l.enter());
        let released = l.waiting().expect("two lists");
        let later = l.enter();
        l.unsent.remove(&b);
        assert!(released >= l.oldest(), "the first is not sent");
        l.unsent.remove(&a);
        assert!(released < l.oldest(), "only the later one is left");
        assert_eq!(l.oldest(), later);
    }

    /// A number is taken once, and given up at the end or with the list.
    #[test]
    fn a_list_has_one_number_until_it_ends() {
        let names = Names::default();
        names.enter();
        let number = names.0.load(Relaxed);
        names.enter();
        assert_eq!(names.0.load(Relaxed), number);
        assert!(lists().unsent.contains(&number));
        names.end();
        names.end();
        assert!(!lists().unsent.contains(&number));
        names.enter();
        let again = names.0.load(Relaxed);
        assert!(again > number);
        drop(names);
        assert!(!lists().unsent.contains(&again));
    }
}
