//! For tests alone (`crate::draw`'s bench of one whole call): which part of a call its time goes to, each moment to one
//! part, and what reaches the host list. Both off unless a test asks; then a look at a flag in passing.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Where a call's time goes.
#[derive(Clone, Copy, PartialEq, Debug)]
#[repr(usize)]
pub(crate) enum Part {
    /// Nothing below: the way in, locks, what holds the parts together.
    Rest,
    /// The title's own: its flush with the table fill, and what notes a fill.
    Title,
    /// Its calls that set state on the list.
    Setters,
    /// Tables filled for one draw; lasting tables.
    Filled,
    Lasting,
    /// Root views and constants.
    Roots,
    /// Pipeline, root signature, buffers, targets.
    State,
    /// Calls of the host list.
    Host,
}
pub(crate) const PARTS: usize = Part::Host as usize + 1;

pub(crate) static TIMING: AtomicBool = AtomicBool::new(false);
pub(crate) static LOGGING: AtomicBool = AtomicBool::new(false);
/// The arguments a bind gave are noted for the tests that compare them (`crate::draw`).
pub(crate) static ASKING: AtomicBool = AtomicBool::new(true);

/// What a call gave the host list.
#[derive(Clone, PartialEq, Debug)]
pub(crate) enum Gave {
    /// A call by its kind (`crate::drawcalls::Call`).
    Kind(usize),
    /// A root argument: parameter, kind, value.
    Arg(u32, u8, u64),
    /// Constants: parameter, all of them, the span of them sent.
    Words(u32, Vec<u32>, Option<(usize, usize)>),
}

thread_local! {
    static NOW: Cell<(usize, u64)> = const { Cell::new((0, 0)) };
    static SUMS: [Cell<(u64, u64)>; PARTS] = const { [const { Cell::new((0, 0)) }; PARTS] };
    static GAVE: RefCell<Vec<Gave>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn clock() -> u64 {
    // SAFETY: reads the processor's clock.
    unsafe { std::arch::x86_64::_rdtsc() }
}

/// The time from here on is `part`'s: the part before.
fn turn(part: usize) -> usize {
    let (was, since) = NOW.get();
    let now = clock();
    SUMS.with(|s| s[was].set((s[was].get().0 + now - since, s[was].get().1 + 1)));
    NOW.set((part, now));
    was
}

pub(crate) struct Turn(usize);

impl Drop for Turn {
    #[inline(always)]
    fn drop(&mut self) {
        if self.0 != usize::MAX {
            turn(self.0);
        }
    }
}

/// The time until the answer goes is `part`'s.
#[inline(always)]
pub(crate) fn part(part: Part) -> Turn {
    Turn(if TIMING.load(Relaxed) { turn(part as usize) } else { usize::MAX })
}

/// Begins anew on this thread.
pub(crate) fn begin() {
    SUMS.with(|s| s.iter().for_each(|s| s.set((0, 0))));
    NOW.set((0, clock()));
}

/// The clocks of each part since [`begin`], and how often it ended.
pub(crate) fn sums() -> [(u64, u64); PARTS] {
    turn(0);
    SUMS.with(|s| std::array::from_fn(|k| s[k].get()))
}

#[inline(always)]
pub(crate) fn gave(what: impl FnOnce() -> Gave) {
    if LOGGING.load(Relaxed) {
        GAVE.with_borrow_mut(|g| g.push(what()));
    }
}

/// What this thread's calls gave since it was last asked.
pub(crate) fn taken() -> Vec<Gave> {
    GAVE.take()
}
