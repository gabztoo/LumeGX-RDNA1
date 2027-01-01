//! Who draws: the recorder all of the frame, or one pass alone ([`Side::Sun`]), and then which of the title's recording
//! threads is in it.
//!
//! What is the recorder's is so whole: each of the title's ten draw functions and three dispatches is answered by [`crate::recorder`]; a draw it
//! cannot make goes back to the title's function, which is told that everything changed, and so is the recorder after it.
//! What else a pass does (barriers, clears, waits) stays the title's.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::border::Why;
use crate::cut::Kind;

/// Who draws.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Side {
    /// By `larp-gpu`, from the title's console list.
    #[default]
    Lists,
    /// The recorder, every draw.
    Native,
    /// The recorder in the sun's shadow cascades alone: to tell where a fault comes from.
    Sun,
}

thread_local! {
    static NOW: Cell<Side> = const { Cell::new(Side::Lists) };
}

/// Who draws on this thread now.
#[inline(always)]
pub fn now() -> Side {
    NOW.get()
}

/// The thread is in a pass drawn by `side` until this goes.
pub struct Within(Side);

pub fn enter(side: Side) -> Within {
    Within(NOW.replace(side))
}

impl Drop for Within {
    fn drop(&mut self) {
        NOW.set(self.0);
    }
}

/// Since the start: passes (or parts of a thread's drawing), draws of ours, those with no pipeline of the title's, and those given back by why.
#[derive(Default)]
pub struct Counts {
    pub passes: AtomicU64,
    pub draws: AtomicU64,
    /// Those by [`Kind`]'s place.
    pub kinds: [AtomicU64; DRAWS],
    pub no_pipeline: AtomicU64,
    pub back: [AtomicU64; Why::ALL.len()],
}

/// The kinds of [`Kind`].
pub const DRAWS: usize = 8;

pub static COUNTS: Counts =
    Counts { passes: AtomicU64::new(0), draws: AtomicU64::new(0), kinds: [const { AtomicU64::new(0) }; DRAWS], no_pipeline: AtomicU64::new(0), back: [const { AtomicU64::new(0) }; Why::ALL.len()] };

/// A pass's own numbers, added to all once at its end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub draws: u64,
    pub kinds: [u64; DRAWS],
    pub no_pipeline: u64,
    pub back: [u64; Why::ALL.len()],
}

impl Counts {
    /// Adds a pass's. The passes so far.
    pub fn add(&self, of: &Tally) -> u64 {
        self.draws.fetch_add(of.draws, Relaxed);
        self.no_pipeline.fetch_add(of.no_pipeline, Relaxed);
        for (sum, n) in self.back.iter().zip(of.back).chain(self.kinds.iter().zip(of.kinds)) {
            if n != 0 {
                sum.fetch_add(n, Relaxed);
            }
        }
        self.passes.fetch_add(1, Relaxed) + 1
    }

    /// For the log: all so far.
    pub fn line(&self) -> String {
        let n = |a: &AtomicU64| a.load(Relaxed);
        let mut line = format!("{} draws in {} parts, {} of them with no pipeline of the game's", n(&self.draws), n(&self.passes), n(&self.no_pipeline));
        for (kind, sum) in Kind::ALL.iter().zip(&self.kinds) {
            line += &format!("; {kind:?} {}", n(sum));
        }
        for why in Why::ALL {
            line += &format!("; given back, {}: {}", why.words(), n(&self.back[why as usize]));
        }
        line
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pass_is_over_when_its_guard_goes_and_an_outer_one_goes_on() {
        assert_eq!(now(), Side::Lists);
        {
            let _outer = enter(Side::Native);
            assert_eq!(now(), Side::Native);
            {
                let _inner = enter(Side::Lists);
                assert_eq!(now(), Side::Lists);
            }
            assert_eq!(now(), Side::Native);
            // Another thread is in no pass.
            std::thread::spawn(|| assert_eq!(now(), Side::Lists)).join().unwrap();
        }
        assert_eq!(now(), Side::Lists);
    }

    #[test]
    fn a_draw_given_back_is_counted_by_why() {
        let c = Counts::default();
        assert_eq!(c.add(&Tally { draws: 5, kinds: [4, 0, 1, 0, 0, 0, 0, 0], no_pipeline: 1, back: [2, 0] }), 1);
        assert_eq!(c.add(&Tally { draws: 3, ..Default::default() }), 2);
        assert_eq!(c.line(), "8 draws in 2 parts, 1 of them with no pipeline of the game's; Draw 4; DrawIndexed 0; Mesh 1; DrawIndirect 0; DrawIndexedIndirect 0; MeshIndirect 0; Dispatch 0; DispatchIndirect 0; given back, a program reads a table by its place in the title's heap: 2; given back, the list has no host list: 0");
    }
}
