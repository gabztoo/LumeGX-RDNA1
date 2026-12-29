//! Of the streamed pool, what only the processor reads, for the log.
//!
//! The title counts every chunk of its pool alike: those the card reads (a resource map's physical
//! chunks) and those only the processor does (its virtual ones: animations, collision, the
//! descriptions of models), which take nothing of the card.

use super::*;

#[cfg(not(test))]
mod cell {
    use super::*;
    static HELD: AtomicU64 = AtomicU64::new(0);
    pub(super) fn get() -> u64 {
        HELD.load(Relaxed)
    }
    /// Under the title's lock.
    pub(super) fn set(v: u64) {
        HELD.store(v, Relaxed);
    }
}

/// A test's own: other tests' arenas come and go meanwhile.
#[cfg(test)]
mod cell {
    thread_local! {
        static HELD: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }
    pub(super) fn get() -> u64 {
        HELD.get()
    }
    pub(super) fn set(v: u64) {
        HELD.set(v);
    }
}

/// A block or a small page of the processor's was handed out, or went back.
pub(in super::super) fn took(bytes: u64) {
    cell::set(cell::get() + bytes);
}

pub(in super::super) fn gave_back(bytes: u64) {
    cell::set(cell::get().saturating_sub(bytes));
}

pub(in super::super) fn held() -> u64 {
    cell::get()
}

/// Nothing of another test on this thread.
#[cfg(test)]
pub(in super::super) fn clear() {
    cell::set(0);
}
