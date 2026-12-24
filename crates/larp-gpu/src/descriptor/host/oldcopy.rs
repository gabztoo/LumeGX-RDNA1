//! When a slot that shows an older copy of its memory is made again ([`HostHeap::show_copy`]).
//!
//! Lists on the card pick such a slot by its number and nothing says which do. Made again where the pass finds it, it
//! would show those lists the new copy before the pass's own list has filled it: a frame of wrong geometry. So the slot
//! goes on showing the old copy, as it did all along, until the fill has run:
//!
//! 1. A pass finds it, and from then on brings the new copy up to date. The slot is named for the next pass again.
//! 2. The pass's list is sent, in submission N ([`sent`]).
//! 3. The first pass after N and all before it have finished makes the slot again.
//!
//! Lists that run while it is written came after the fill: both copies are whole for them. (Looks made ahead, in a load
//! or a menu, fill nothing: the first pass from then on does.)

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// The last passes, oldest first: the frame of each, its list, and the submission that took it, once one has.
struct Passes(VecDeque<(u64, u64, Option<u64>)>);

/// The passes kept. One whose list was thrown away unsent is passed over once it is out of them.
const PASSES_KEPT: usize = 16;

static PASSES: Mutex<Passes> = Mutex::new(Passes(VecDeque::new()));
/// Of them, those not sent.
static UNSENT: AtomicUsize = AtomicUsize::new(0);

impl Passes {
    fn begun(&mut self, frame: u64, list: u64) {
        if self.0.len() == PASSES_KEPT {
            self.0.pop_front();
        }
        self.0.push_back((frame, list, None));
    }

    fn sent(&mut self, list: u64, number: u64) {
        if let Some(pass) = self.0.iter_mut().find(|p| p.1 == list && p.2.is_none()) {
            pass.2 = Some(number);
        }
    }

    fn unsent(&self) -> usize {
        self.0.iter().filter(|p| p.2.is_none()).count()
    }

    /// The submission with the fill of a copy first looked up in frame `since`: the first pass's from then on.
    fn fill(&self, since: u64) -> Option<u64> {
        self.0.iter().find(|p| p.0 >= since)?.2
    }
}

/// List `list` runs the pass of `frame`; before its looks.
pub(crate) fn pass_begun(frame: u64, list: u64) {
    let mut passes = PASSES.lock().unwrap_or_else(|e| e.into_inner());
    passes.begun(frame, list);
    UNSENT.store(passes.unsent(), Relaxed);
}

/// List `list` goes with submission `number`.
pub(crate) fn sent(list: u64, number: u64) {
    if UNSENT.load(Relaxed) != 0 {
        let mut passes = PASSES.lock().unwrap_or_else(|e| e.into_inner());
        passes.sent(list, number);
        UNSENT.store(passes.unsent(), Relaxed);
    }
}

struct Old {
    /// The copy to show, and the record the slot was made from: with another of either the wait begins anew.
    what: What,
    /// The frame of the first look.
    since: u64,
}

/// What a slot should show: the resource and the part of it, and the record it was made from.
type What = (super::ShownKey, u64);

/// The slots that wait.
#[derive(Default)]
pub(super) struct Olds {
    waiting: Mutex<HashMap<u32, Old>>,
    n: AtomicUsize,
}

impl Olds {
    /// A look in `frame` found that slot `index` does not show what it should, `what`: whether it may be made again now,
    /// with every submission up to `finished` over.
    pub(super) fn due(&self, index: u32, what: What, frame: u64, finished: u64) -> bool {
        self.due_after(index, what, frame, |since| {
            PASSES.lock().unwrap_or_else(|e| e.into_inner()).fill(since).is_some_and(|n| finished >= n)
        })
    }

    /// [`Olds::due`], with whether the fill of a copy first looked up in a frame has run.
    fn due_after(&self, index: u32, what: What, frame: u64, filled: impl Fn(u64) -> bool) -> bool {
        let mut waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
        let old = waiting.entry(index).or_insert(Old { what, since: frame });
        if old.what != what {
            *old = Old { what, since: frame };
        }
        let due = filled(old.since);
        if due {
            waiting.remove(&index);
        }
        self.n.store(waiting.len(), Relaxed);
        due
    }

    #[cfg(test)]
    pub(super) fn waits_for(&self, index: u32, part: super::ShownKey) -> bool {
        self.waiting.lock().unwrap().get(&index).is_some_and(|old| old.what.0 == part)
    }

    /// Slot `index` shows what it should, whoever made it: it waits no more.
    pub(super) fn over(&self, index: u32) {
        if self.n.load(Relaxed) != 0 {
            let mut waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
            waiting.remove(&index);
            self.n.store(waiting.len(), Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slot_waits_until_the_fill_has_run() {
        let (olds, mut passes) = (Olds::default(), Passes(VecDeque::new()));
        let look = |passes: &Passes, frame, finished| {
            olds.due_after(3, ((1, 0), 1), frame, |since| passes.fill(since).is_some_and(|n| finished >= n))
        };
        passes.begun(9, 100);
        passes.sent(100, 5);
        // Found in frame 10's pass, whose list 101 is sent late: whatever has finished, the fill has not run.
        passes.begun(10, 101);
        assert!(!look(&passes, 10, 5));
        passes.begun(11, 102);
        passes.begun(14, 103);
        assert!(!look(&passes, 14, 8) && passes.unsent() == 3);
        passes.sent(101, 9);
        assert!(!look(&passes, 15, 8), "sent, not over");
        assert!(look(&passes, 15, 9));
        assert_eq!(olds.n.load(Relaxed), 0);
        // Found by a look ahead of any pass: the next pass fills.
        assert!(!look(&passes, 20, 9));
        passes.begun(25, 104);
        passes.sent(104, 12);
        assert!(!look(&passes, 26, 11) && look(&passes, 26, 12));
    }

    #[test]
    fn a_list_thrown_away_unsent_holds_a_slot_back_for_a_while_only() {
        let mut passes = Passes(VecDeque::new());
        for i in 0..PASSES_KEPT as u64 + 1 {
            assert_eq!(passes.fill(0), None);
            passes.begun(i, 100 + i);
            if i > 0 {
                passes.sent(100 + i, i);
            }
        }
        assert_eq!((passes.fill(0), passes.unsent()), (Some(1), 0));
    }

    #[test]
    fn another_copy_or_record_begins_the_wait_anew() {
        let olds = Olds::default();
        // (The fill has run two frames after the first look.)
        let look = |index, what, frame| olds.due_after(index, what, frame, |since| frame >= since + 2);
        assert!(!look(3, ((1, 0), 1), 10));
        assert!(!look(3, ((2, 0), 1), 12), "another copy");
        assert!(!look(3, ((2, 0), 9), 14), "another record");
        assert!(look(3, ((2, 0), 9), 16));
        // A slot that shows the copy again is forgotten; other slots go on waiting.
        assert!(!look(3, ((1, 0), 1), 20) && !look(4, ((1, 0), 1), 20));
        olds.over(3);
        assert!(!look(3, ((1, 0), 1), 22) && look(4, ((1, 0), 1), 22));
    }
}
