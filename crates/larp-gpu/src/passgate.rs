//! Which list brings the buffers of the view heap up to date for a frame, the ones that shaders
//! pick by an index (`crate::draw`'s heap pass).
//!
//! It is done once a frame, by the first list *recorded* that asks. What it brings up to date is
//! up to date from that list's submission on, and lists are not submitted in the order they are
//! recorded: six threads record at once, and the frame's number moves on the thread that submits.
//! Where the card is the limit that thread is behind, the number moves with half the frame
//! recorded, and the lists before were submitted with the buffers of the frame before: a frame old,
//! or, of a copy made since, never filled.
//!
//! So the submission has the last word: the first submission of a frame with a list that asks
//! must carry the pass, whoever recorded it. One that does not is given it there
//! ([`Gate::missing`]), and the frame's lists recorded from then on do without. So there is one a
//! frame as a rule, and two where a recording thread took it between the number's move and that
//! submission. In a frame whose first asker carries it nothing is done but to read a byte of each
//! list.
//!
//! `LARP_HEAP_PASS_SUBMIT=0`: the first list recorded alone, as up to 1.0.14.

use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};

/// Whether the submission has the last word (`LARP_HEAP_PASS_SUBMIT`, on unless `0`). Said once,
/// at the first submission.
pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::perf_flags::speed_on("LARP_HEAP_PASS_SUBMIT");
        tracing::info!(
            "buffer views picked by index: brought up to date {}",
            if on {
                "ahead of the first list submitted that reads them"
            } else {
                "by the first list recorded, whenever it is submitted (LARP_HEAP_PASS_SUBMIT=0)"
            }
        );
        on
    })
}

/// What a list has to do with the pass, until its reset.
#[derive(Default)]
pub(crate) struct Mark(AtomicU8);

const ASKS: u8 = 1;
const CARRIES: u8 = 2;

impl Mark {
    /// The list has a shader that picks buffers by index.
    pub(crate) fn asks(&self) {
        self.0.fetch_or(ASKS, Relaxed);
    }

    /// The list brings them up to date when it is submitted.
    pub(crate) fn carries(&self) {
        self.0.fetch_or(CARRIES, Relaxed);
    }

    pub(crate) fn clear(&self) {
        self.0.store(0, Relaxed);
    }

    pub(crate) fn is_asking(&self) -> bool {
        self.0.load(Relaxed) & ASKS != 0
    }
}

pub(crate) struct Gate {
    /// The latest frame whose pass was taken, by a list as it was recorded or at a submission, and
    /// one more (0: none yet). Never set back: a thread may come with the number it read before
    /// another took the next frame's.
    taken: AtomicU64,
    /// The latest frame in which a list that carries a pass was submitted, likewise.
    sent: AtomicU64,
}

pub(crate) static GATE: Gate = Gate::new();

impl Gate {
    const fn new() -> Gate {
        Gate { taken: AtomicU64::new(0), sent: AtomicU64::new(0) }
    }

    /// Whether the pass of `frame` is still to be taken: true once a frame, and never for a frame
    /// before one whose pass was taken.
    pub(crate) fn take(&self, frame: u64) -> bool {
        self.taken.fetch_max(frame + 1, Relaxed) <= frame
    }

    /// The latest frame whose pass was taken.
    pub(crate) fn last(&self) -> Option<u64> {
        self.taken.load(Relaxed).checked_sub(1)
    }

    /// The place in `lists`, a submission about to be made in `frame`, of the first that asks,
    /// where neither they nor a submission of the frame before them carry the pass.
    ///
    /// Within a submission the order does not matter: all its refreshes are done before its lists run.
    pub(crate) fn missing<'a>(&self, frame: u64, lists: impl Iterator<Item = &'a Mark>) -> Option<usize> {
        if self.sent.load(Relaxed) > frame {
            return None;
        }
        let mut first = None;
        for (i, list) in lists.enumerate() {
            let mark = list.0.load(Relaxed);
            if mark & CARRIES != 0 {
                return None;
            }
            if mark & ASKS != 0 && first.is_none() {
                first = Some(i);
            }
        }
        first
    }

    /// `lists` are submitted in `frame`: with the submission lock held, so that no submission that
    /// overtakes this one is told of the pass before it is on its way.
    pub(crate) fn submitted<'a>(&self, frame: u64, mut lists: impl Iterator<Item = &'a Mark>) {
        if self.sent.load(Relaxed) <= frame && lists.any(|l| l.0.load(Relaxed) & CARRIES != 0) {
            self.sent.fetch_max(frame + 1, Relaxed);
        }
    }
}

/// The world's first seconds, in which most copies are new: whether lists were submitted ahead of
/// the pass while slots showed copies that nothing had filled yet. One line in the log, when they
/// are over or at a lost card. (That a list *picked* such a copy is not known: the index is the
/// shader's.)
pub(crate) struct Early {
    since: std::sync::OnceLock<std::time::Instant>,
    said: std::sync::atomic::AtomicBool,
    /// Submissions with a list that asks ahead of the pass; of them with unfilled copies in slots;
    /// lists that ask in those (with the pass made at the submission: not counted); the most such
    /// copies at once; the most with those the pass itself found; submissions not looked at, a pass
    /// being under way.
    counts: [AtomicU64; 6],
}

pub(crate) static EARLY: Early = Early::new();

const EARLY_FOR: std::time::Duration = std::time::Duration::from_secs(10);

impl Early {
    const fn new() -> Early {
        Early {
            since: std::sync::OnceLock::new(),
            said: std::sync::atomic::AtomicBool::new(false),
            counts: [const { AtomicU64::new(0) }; 6],
        }
    }

    /// The world's first pass is made.
    pub(crate) fn begin(&self) {
        self.since.get_or_init(std::time::Instant::now);
    }

    /// Whether these are the world's first seconds.
    pub(crate) fn now(&self) -> bool {
        self.since.get().is_some_and(|since| since.elapsed() < EARLY_FOR)
    }

    /// A submission ahead of the frame's pass, with `lists` that ask: `shown` unfilled copies in
    /// slots (`None`: not looked at), `all` with those a pass made there found.
    pub(crate) fn met(&self, lists: usize, shown: Option<usize>, all: usize) {
        let add = |i: usize, n: u64| self.counts[i].fetch_add(n, Relaxed);
        add(0, 1);
        match shown {
            None => {
                add(5, 1);
            }
            Some(shown) => {
                if shown > 0 {
                    add(1, 1);
                    add(2, lists as u64);
                }
                self.counts[3].fetch_max(shown as u64, Relaxed);
                self.counts[4].fetch_max(all as u64, Relaxed);
            }
        }
    }

    /// The line, once: when the time is over, or before it at a lost card (`now`).
    pub(crate) fn text(&self, now: bool) -> Option<String> {
        let since = self.since.get()?.elapsed();
        if (!now && since < EARLY_FOR) || self.said.swap(true, Relaxed) {
            return None;
        }
        let [met, unfilled, lists, most, all, busy] = std::array::from_fn(|i| self.counts[i].load(Relaxed));
        let over = since.min(EARLY_FOR).as_secs_f64();
        Some(if on() {
            format!(
                "buffer views picked by index, the world's first {over:.1} s: {met} submissions came ahead of the frame's \
                 refresh and were given it; at {unfilled} of them slots showed copies never filled before, {most} at most \
                 ({all} with those just found)"
            )
        } else {
            format!(
                "buffer views picked by index, the world's first {over:.1} s (LARP_HEAP_PASS_SUBMIT=0): {met} submissions \
                 went ahead of the frame's refresh; at {unfilled} of them slots showed copies never filled, {most} at \
                 most, and {lists} of their lists could have read one; {busy} not looked at"
            )
        })
    }
}

/// Passes made at a submission since the last line, their microseconds, and all of the run; since the
/// last line, those of a frame whose pass a recording thread had taken already, the microseconds
/// they waited for another thread's pass, and the slots they looked at.
static AGAIN: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// One was made: `second`, the frame's pass was a recording thread's already; `waited` for a pass
/// under way, within `took`; `slots` looked at.
pub(crate) fn again(took: std::time::Duration, second: bool, waited: std::time::Duration, slots: usize) {
    AGAIN[0].fetch_add(1, Relaxed);
    AGAIN[1].fetch_add(took.as_micros() as u64, Relaxed);
    AGAIN[3].fetch_add(u64::from(second), Relaxed);
    AGAIN[4].fetch_add(waited.as_micros() as u64, Relaxed);
    AGAIN[5].fetch_add(slots as u64, Relaxed);
    if AGAIN[2].fetch_add(1, Relaxed) == 0 {
        tracing::info!(
            frame = crate::frame::current(),
            "buffer views picked by index: a submission's lists read them ahead of the list that brings them up to date; \
             done at that submission, here and from now on (said once)"
        );
    }
}

/// With the frame-rate line, where any was made since the last.
pub(crate) fn line() {
    if let Some(text) = EARLY.text(false) {
        tracing::info!("{text}");
    }
    let [n, us, second, waited, slots] = [0, 1, 3, 4, 5].map(|i| AGAIN[i].swap(0, Relaxed));
    if n > 0 {
        tracing::info!(
            "buffer views picked by index: refresh made at the submission, ahead of lists that would have read the frame \
             before's: {n} times since the last line, {:.2} ms each; {} in the run; {second} of them a frame's second, \
             {:.2} ms each waiting for another thread's, {} slots each",
            us as f64 / 1e3 / n as f64,
            AGAIN[2].load(Relaxed),
            waited as f64 / 1e3 / n as f64,
            slots / n
        );
    }
}

#[cfg(test)]
mod tests;
