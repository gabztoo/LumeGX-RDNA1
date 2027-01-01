//! Draws and dispatches left out because no descriptor slot was free, and what the log says of it.
//!
//! A refused ask alone says nothing: slots are asked for in blocks, and one alone may still be had
//! (`crate::draw`'s `single`). What counts is a draw or dispatch that was left out for want of one.
//! Where the slot was missing it is only noted for the thread ([`missing`]); where the bind gave up
//! it counts ([`bound`]), and the line is written there, with no lock of a heap held.
//!
//! **Indirect executions are left out for a while then** ([`rests`], `LARP_SLOT_GUARD`): in the frame
//! a draw or dispatch was left out for a slot and in the two after it. What was left out may have
//! been the dispatch that writes the counts of an execution behind it; that one would run with
//! whatever the memory held, on a card that takes any number. A lost card stood at such a chain
//! (meshlet culling, whose counts a dispatch before it sets to zero); that this was its cause is
//! likely, not shown.
//!
//! It makes that less likely and does not rule it out. The question is asked where an execution is
//! recorded for the host, so one that another thread recorded before the slot was missing is in its
//! list already, and one recorded once the time is over may still meet old counts. The cure is that
//! the slots do not run out (`crate::landpile`).
//!
//! **The same for a compute pipeline that is not there** ([`unmade`], `LARP_UNMADE_BOUND`): its dispatch is
//! left out too, for as long as the host refuses it (no memory, a program that does not compile). What reads
//! its counts is not left out then, as that could last: it is bounded on the card, record by record, and one
//! that asks for more than any of the game's runs nothing ([`crate::indirect::bound_alone`]). The same limits
//! hold: a list recorded before is not reached. Not for native mesh draws, whose records nothing bounds so;
//! those run as records are bounded always.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

thread_local! {
    /// The frame, plus one, in which this thread last found no slot (0: never).
    static MISSING: Cell<u64> = const { Cell::new(0) };
}

/// Draws and dispatches left out for want of a slot since the start.
static LEFT: AtomicU64 = AtomicU64::new(0);
/// Indirect executions left out since the start because others had been.
static RESTED: AtomicU64 = AtomicU64::new(0);
/// The first frame in which indirect executions run again.
static REST: Rest = Rest(AtomicU64::new(0));

/// The first frame in which the records of indirect executions run as they are again ([`unmade`]).
static UNSURE: Rest = Rest(AtomicU64::new(0));
/// Dispatches left out since the start for want of their pipeline.
static UNMADE: AtomicU64 = AtomicU64::new(0);
/// The frames after such a dispatch in which its counts may still be read.
const UNSURE_FRAMES: u64 = 60;

struct Rest(AtomicU64);

impl Rest {
    /// Something was left out in `frame`.
    fn began(&self, frame: u64) {
        self.began_for(frame, 2);
    }

    /// The same, for that frame and `more` after it.
    fn began_for(&self, frame: u64, more: u64) {
        self.0.fetch_max(frame.saturating_add(more + 1), Relaxed);
    }

    fn lasts(&self, frame: impl FnOnce() -> u64) -> bool {
        // (0 but for a run in which slots ran out.)
        let until = self.0.load(Relaxed);
        until != 0 && frame() < until
    }
}

/// Whether indirect executions rest after a slot was missing (`LARP_SLOT_GUARD`, on; `0`: never).
fn guard() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::env_bool(&ON, "LARP_SLOT_GUARD", "indirect executions are left out for a moment after a draw or dispatch had no descriptor slot")
}

/// Whether an indirect execution recorded now is to be left out; counted if so. The execution alone:
/// its list, its waits and its queries stay.
#[inline]
pub(crate) fn rests() -> bool {
    REST.lasts(crate::frame::current) && {
        RESTED.fetch_add(1, Relaxed);
        true
    }
}

/// Whether records are bounded while a compute pipeline is missing: `LARP_UNMADE_BOUND`, where it says 0
/// or 1; else on an RX 5000 (`rdna1`), the cards that were lost in indirect works.
fn bounds_wanted(set: Option<&str>, rdna1: bool) -> bool {
    match set.map(str::trim) {
        Some("0") => false,
        Some("1") => true,
        _ => rdna1,
    }
}

/// [`bounds_wanted`] here, chosen once.
fn bounds() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let rdna1 = crate::host::host().is_some_and(|h| h.caps.amd_generation == Some(crate::amdgen::AmdGen::Rdna1));
        bounds_wanted(std::env::var("LARP_UNMADE_BOUND").ok().as_deref(), rdna1)
    })
}

/// A dispatch of `pipeline` was left out as the host has no pipeline for it. Nothing for one that is left
/// out on purpose.
#[cold]
pub(crate) fn unmade(pipeline: crate::object::This) {
    if !crate::pipeline::wants_compute(pipeline) {
        return;
    }
    let on = bounds();
    if on {
        UNSURE.began_for(crate::frame::current(), UNSURE_FRAMES);
    }
    let left = UNMADE.fetch_add(1, Relaxed) + 1;
    if 10u64.pow(left.ilog10()) == left {
        tracing::warn!(
            left,
            bounded = on && crate::indirect::bounds_at_all(),
            programs = crate::pipeline::programs(pipeline),
            "dispatch: left out, its pipeline could not be made; the counts it would have written may be old. `bounded`: \
             indirect works are checked on the card for {UNSURE_FRAMES} frames (LARP_UNMADE_BOUND)"
        );
    }
}

/// Whether the record of an indirect execution recorded now may be one nothing wrote ([`unmade`]).
#[inline]
pub(crate) fn unsure() -> bool {
    UNSURE.lasts(crate::frame::current)
}

/// Not even one slot was free for what this thread binds.
#[cold]
pub(crate) fn missing() {
    MISSING.set(crate::frame::current() + 1);
}

/// A bind on this thread ended: `ran` false if its draw or dispatch is left out. Asks nothing more
/// of one that is not.
#[inline]
pub(crate) fn bound(ran: bool) {
    if !ran {
        gave_up();
    }
}

#[cold]
fn gave_up() {
    let frame = crate::frame::current();
    if for_a_slot(MISSING.replace(0), frame) {
        if guard() {
            REST.began(frame);
        }
        say(LEFT.fetch_add(1, Relaxed) + 1);
    }
}

/// Whether a draw left out in `frame` was so for a slot, by what the thread noted.
fn for_a_slot(noted: u64, frame: u64) -> bool {
    noted == frame + 1
}

/// At most one line in this many ms.
const APART_MS: u64 = 30_000;

/// The first time, and then sparsely: what waits to be given back.
fn say(left: u64) {
    static SAID: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_us() / 1000 + 1;
    let said = SAID.load(Relaxed);
    if !due(said, now) || SAID.compare_exchange(said, now, Relaxed, Relaxed).is_err() {
        return;
    }
    // (Waits for no lock: a list's state is locked here. Without an answer the next one says it.)
    let Some(waiting) = crate::host::waits_to_be_given_back() else {
        SAID.store(said, Relaxed);
        return;
    };
    tracing::warn!(
        left,
        rested = RESTED.load(Relaxed),
        "descriptor slots: none free, so draws and dispatches are left out, and indirect ones rest for three frames \
         (LARP_SLOT_GUARD={}); {waiting}",
        u8::from(guard())
    );
}

fn due(said: u64, now: u64) -> bool {
    said == 0 || now >= said + APART_MS
}

/// Draws and dispatches left out for want of a slot since the start.
pub(crate) fn left() -> u64 {
    LEFT.load(Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_was_left_out_for_a_slot_counts() {
        assert!(for_a_slot(8, 7) && for_a_slot(1, 0));
        // Never missing, or missing in an earlier frame.
        assert!(!for_a_slot(0, 0) && !for_a_slot(0, 7) && !for_a_slot(7, 7));
    }

    #[test]
    fn indirect_executions_rest_in_that_frame_and_the_two_after_the_last_one() {
        let rest = Rest(AtomicU64::new(0));
        assert!((0..20).all(|frame| !rest.lasts(|| frame)));
        // Two in one run of frames: one time, from the first to two frames past the last.
        rest.began(10);
        assert!(rest.lasts(|| 10) && rest.lasts(|| 12) && !rest.lasts(|| 13));
        rest.began(12);
        rest.began(11);
        assert_eq!((10..20).filter(|&frame| rest.lasts(|| frame)).collect::<Vec<_>>(), [10, 11, 12, 13, 14]);
        // Again later; and in the first frame of all.
        rest.began(30);
        assert!(rest.lasts(|| 32) && !rest.lasts(|| 33));
        let first = Rest(AtomicU64::new(0));
        first.began(0);
        assert_eq!((0..9).filter(|&frame| first.lasts(|| frame)).collect::<Vec<_>>(), [0, 1, 2]);
    }

    #[test]
    fn records_are_bounded_from_a_missing_pipeline_to_sixty_frames_after_the_last_time() {
        let unsure = Rest(AtomicU64::new(0));
        assert!((0..200).all(|frame| !unsure.lasts(|| frame)));
        unsure.began_for(10, UNSURE_FRAMES);
        assert!(unsure.lasts(|| 10) && unsure.lasts(|| 70) && !unsure.lasts(|| 71));
        unsure.began_for(40, UNSURE_FRAMES);
        unsure.began_for(20, UNSURE_FRAMES);
        assert!(unsure.lasts(|| 100) && !unsure.lasts(|| 101));
    }

    #[test]
    fn they_are_on_an_rx_5000_by_itself_and_elsewhere_if_asked() {
        assert!(bounds_wanted(None, true) && !bounds_wanted(None, false));
        assert!(!bounds_wanted(Some("0"), true) && bounds_wanted(Some(" 1 "), false));
    }

    #[test]
    fn it_is_said_at_once_and_then_sparsely() {
        assert!(due(0, 1) && !due(1, 2) && !due(1, APART_MS) && due(1, 1 + APART_MS));
    }
}
