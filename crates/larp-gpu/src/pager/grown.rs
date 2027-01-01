//! The pool's budget raised by what the card is seen to have free (`LARP_POOL_GROWS`, on; `0`: it stays).
//!
//! A card of 6 or 8 GB gets a fixed budget at the start (`super::auto_budget_mb`), and the title's texture detail goes by
//! that budget alone. Card memory saved elsewhere is therefore no detail by itself: loads may have it (`super::needed`),
//! and what they leave fills with old texture levels kept in case they are wanted again (`crate::mips`). In a scene with
//! some 200 MB saved the title's detail stayed the same to 2 MB, and those levels held about 120 MB more.
//!
//! So the budget goes up, with the categories' in its ratio, by what was free the whole time:
//! - **What is free** is what Windows' budget for the card leaves, with the kept levels counted as free: they go as soon
//!   as room is wanted.
//! - **Seen for** [`WATCH`] seconds of play, menus and the title's streaming pause left out. The least of them counts, and
//!   half of what that is past the distance ([`leave`]) is given, [`STEP`] at the most. Then it is watched anew: what
//!   the pool took by then is in the use.
//! - **The distance** is what loads leave free, and [`SPARE`]: the raise takes nothing from them, nor from what comes
//!   back or is made later under their line (`crate::cardmem::LOADS_LEAVE`).
//! - **Back** by [`BACK`] a second, with the card past its target for [`OVER`] seconds though no level is kept, until it is
//!   under it again. That it was too much is remembered: the next raise waits [`REST`], then twice that, and after
//!   [`FALLS`] times there is none any more. The use is over the budget then for a while: as after any loan the budget
//!   goes down with the use, and nothing is refused for it that was not before.
//! - Never under the budget of the start, nor past the title's own, nor more than [`MOST`] in all. With Windows short of
//!   memory to commit nothing is raised: what the pool holds is the PC's memory too.
//!
//! The automatic limit of 1.0.12 (`super::limit`, off) cut detail to a floor for a goal it could not reach. This cuts
//! nothing below what there is without it.
//!
//! Not together with a limit of the textures' own (`LARP_TEXTURE_LIMIT`), and only where the budget was lowered
//! by itself (`--stream-budget auto`): one the player gave in MB stays as it is.

use super::*;

static GROWS: larp_core::turns::Switch = larp_core::turns::Switch::still("LARP_POOL_GROWS", true);

const MB: u64 = 1 << 20;
const WATCH: u32 = 120;
const STEP: u64 = 128 * MB;
/// Less than this is not worth a change of ten budgets.
const LEAST: u64 = 32 * MB;
const SPARE: u64 = 64 * MB;
const MOST: u64 = 400 * MB;
const OVER: u32 = 2;
const BACK: u64 = 64 * MB;
const REST: u32 = 600;
const FALLS: u32 = 3;

/// What stays free under the card's budget, whose target is `margin` under it: with `lines` as
/// `cardmem::LOADS_LEAVE` has it, else the target's margin and what loads leave on top.
fn leave(lines: bool, margin: u64) -> u64 {
    margin + needed::leaves(lines, margin) + SPARE
}

/// A second of play as the rule sees it.
#[derive(Clone, Copy, Debug)]
struct Second {
    /// The card's use, its target and its budget, and of the use the texture levels kept past theirs.
    used: u64,
    target: u64,
    budget: u64,
    kept: u64,
    /// Windows has enough to commit.
    commit: bool,
    lines: bool,
}

#[derive(Debug, Default)]
struct Grown {
    /// Past the budget of the start.
    now: u64,
    /// The seconds watched, and the least that was free.
    seen: u32,
    least: u64,
    over: u32,
    falling: bool,
    falls: u32,
    rest: u32,
}

impl Grown {
    /// The raise from now on, `most` at the most.
    fn step(&mut self, s: Second, most: u64) -> u64 {
        let held = s.used.saturating_sub(s.kept);
        self.rest = self.rest.saturating_sub(1);
        self.over = if held > s.target { self.over + 1 } else { 0 };
        if self.over == 0 {
            self.falling = false;
        }
        if self.over >= OVER {
            self.seen = 0;
            if self.now != 0 {
                if !std::mem::replace(&mut self.falling, true) {
                    self.rest = REST << self.falls.min(FALLS);
                    self.falls += 1;
                }
                self.now = self.now.saturating_sub(BACK);
            }
            return self.now;
        }
        if !s.commit || self.rest != 0 || self.falls >= FALLS {
            self.seen = 0;
            return self.now;
        }
        let free = s.budget.saturating_sub(held);
        self.least = if self.seen == 0 { free } else { self.least.min(free) };
        self.seen += 1;
        if self.seen < WATCH {
            return self.now;
        }
        self.seen = 0;
        let more = (self.least.saturating_sub(leave(s.lines, s.budget.saturating_sub(s.target))) / 2).min(STEP) & !0xFFFF;
        if more >= LEAST && self.now < most {
            self.now = (self.now + more).min(most);
        }
        self.now
    }
}

static STATE: Mutex<Option<Grown>> = Mutex::new(None);
/// Since the last line, in the seconds of play alone: what a raise is to end.
static REFUSED: Mutex<Refused> = Mutex::new(Refused { last: None, frames: 0, refused: 0 });

/// Frames, and those of them that refused texture detail for want of budget ([`limit::detail_frames_ever`]).
struct Refused {
    /// Both counts at the last second.
    last: Option<(u64, u64)>,
    frames: u64,
    refused: u64,
}

impl Refused {
    /// A second has passed, of play or not, with the counts since the start at `now`.
    fn second(&mut self, now: (u64, u64), play: bool) {
        if let Some(last) = self.last.replace(now)
            && play
        {
            self.frames += now.0.saturating_sub(last.0);
            self.refused += now.1.saturating_sub(last.1);
        }
    }

    /// Both since the last line.
    fn take(&mut self) -> (u64, u64) {
        (std::mem::take(&mut self.frames), std::mem::take(&mut self.refused))
    }
}
/// The title's ten category budgets, its own pool budget and the one of the start.
static START: OnceLock<([u64; CATEGORIES], u64, u64)> = OnceLock::new();

/// The budgets were lowered at the start.
pub(super) fn lowered(categories: [u64; CATEGORIES], own: u64, to: u64) {
    let _ = START.set((categories, own, to));
}

/// Once a second, out of the title's locks, with the card's use and target.
pub(super) fn second(t: &'static Title, card: Option<(u64, u64)>) {
    let (Some(&(categories, own, start)), Some((used, target))) = (START.get(), card) else { return };
    if !GROWS.on() || limit::limited() {
        return;
    }
    let play = !t.streaming_pause() && !in_menu() && pressure::in_world();
    let mut refused = REFUSED.lock().unwrap_or_else(|e| e.into_inner());
    refused.second((crate::frame::current(), limit::detail_frames_ever()), play);
    if !play {
        return;
    }
    let s = Second {
        used,
        target,
        budget: target + crate::cardmem::margin(),
        kept: crate::mips::kept_bytes(),
        commit: crate::commitmem::level() == crate::commitmem::Pressure::None,
        lines: needed::lines(),
    };
    let most = MOST.min(own.saturating_sub(start)) & !0xFFFF;
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let g = state.get_or_insert_with(|| {
        tracing::info!(
            budget_mb = start >> 20,
            most_mb = (start + most) >> 20,
            leave_mb = leave(s.lines, crate::cardmem::margin()) >> 20,
            "streamed memory: the pool's budget goes up by what the card has free over {WATCH} s of play (LARP_POOL_GROWS)"
        );
        Grown::default()
    });
    let (was, watched) = (g.now, g.seen);
    let now = g.step(s, most);
    let mb = |b: u64| b >> 20;
    if now != was {
        set(t, categories, own, start + now);
    }
    if now != was || watched + 1 == WATCH {
        let (frames, refused) = refused.take();
        tracing::info!(
            budget_mb = mb(start + now),
            was_mb = mb(start + was),
            least_free_mb = mb(g.least),
            card_mb = mb(used),
            card_budget_mb = mb(s.budget),
            kept_levels_mb = mb(s.kept),
            pool_mb = mb(t.used()),
            detail_mb = mb(needed::detail()),
            frames,
            detail_refused_frames = refused,
            falls = g.falls,
            "streamed memory: the pool's budget {} (LARP_POOL_GROWS; least_free_mb: under Windows' budget over the last {WATCH} s \
             of play, with the kept levels counted as free; detail_refused_frames: of the frames of play since the last such line \
             those in which texture detail did not fit the budget)",
            match now.cmp(&was) {
                std::cmp::Ordering::Greater => "goes up by what stayed free",
                std::cmp::Ordering::Less => "goes back, the card is past its target",
                std::cmp::Ordering::Equal => "stays",
            }
        );
    }
}

/// The pool's budget is `to` from now on, the categories' in its ratio, as at the start.
fn set(t: &'static Title, categories: [u64; CATEGORIES], own: u64, to: u64) {
    let lowered = category_budgets(categories, to, own);
    let locked = Locked::take();
    for (i, &c) in lowered.iter().enumerate() {
        // SAFETY: the title's ten budgets, eight bytes each on eight, in its mapped image; it only reads them, each by
        // itself.
        unsafe { ((t.categories + i * 8) as *mut u64).write_volatile(c) };
    }
    LOWERED.store(to, Relaxed);
    needed::SHARE.store(lowered.iter().sum(), Relaxed);
    // (Up at once; down with the use, as after a loan. A settle with nothing lent looks only for another budget.)
    locked.settle();
}

#[cfg(test)]
mod tests {
    use super::*;

    const TARGET: u64 = 6816 * MB;
    const BUDGET: u64 = 7270 * MB;
    const CAP: u64 = 400 * MB;

    fn at(used: u64, kept: u64) -> Second {
        Second { used: used * MB, target: TARGET, budget: BUDGET, kept: kept * MB, commit: true, lines: true }
    }

    fn run(g: &mut Grown, s: Second, seconds: u32) -> u64 {
        (0..seconds).map(|_| g.step(s, CAP)).last().unwrap() / MB
    }

    #[test]
    fn half_of_what_stayed_free_is_given_after_the_watch() {
        // 7270 - 6600 + 100 = 770 are free. (The target is further under the budget than the loads' line: 32 MB more stay.)
        let left = leave(true, BUDGET - TARGET) / MB;
        assert_eq!(left, 454 + 32 + 64);
        let mut g = Grown::default();
        assert_eq!(run(&mut g, at(6600, 100), WATCH - 1), 0);
        assert_eq!(run(&mut g, at(6600, 100), 1), (770 - left) / 2);
        // One second with less free is what counts.
        let mut g = Grown::default();
        run(&mut g, at(6600, 100), 60);
        run(&mut g, at(6640, 0), 1);
        assert_eq!(run(&mut g, at(6600, 100), WATCH), (630 - left) / 2);
        let mut g = Grown::default();
        run(&mut g, at(6600, 100), 60);
        run(&mut g, at(6700, 0), 1);
        assert_eq!(run(&mut g, at(6600, 100), 59), 0, "too little to be worth it");
    }

    #[test]
    fn without_the_loads_line_more_stays_free() {
        let margin = BUDGET - TARGET;
        assert_eq!(leave(false, margin) / MB, 454 + 256 + 64);
        // A small margin: the loads' line itself.
        assert_eq!(leave(true, 300 * MB) / MB, 448 + 64);
    }

    #[test]
    fn it_ends_at_the_most_and_takes_what_the_pool_took_into_account() {
        let mut g = Grown::default();
        assert_eq!(run(&mut g, at(4000, 0), 20 * WATCH), CAP / MB);
        // The pool fills what it was given: it settles, and leaves the distance.
        let (mut g, mut used) = (Grown::default(), 6300u64);
        for _ in 0..40 * WATCH {
            used = 6300 + g.step(at(used, 0), CAP) / MB;
        }
        let left = leave(true, BUDGET - TARGET) / MB;
        assert!(used + left <= BUDGET / MB && used > 6300 + 32, "{used}");
    }

    #[test]
    fn a_full_card_takes_it_back_and_the_third_time_for_good() {
        let mut g = Grown::default();
        assert_eq!(run(&mut g, at(6200, 0), WATCH), 128);
        assert_eq!(run(&mut g, at(6900, 0), 1), 128, "a moment is none");
        assert_eq!(run(&mut g, at(6900, 0), 1), 64);
        assert_eq!(run(&mut g, at(6900, 100), 5), 64, "kept levels make room by themselves");
        assert_eq!(run(&mut g, at(6900, 0), 20), 0, "back to the start's, not under it");
        let mut g = Grown { now: 128 * MB, ..Grown::default() };
        for fall in 1..=FALLS {
            run(&mut g, at(6900, 0), 20);
            assert_eq!((g.now, g.falls), (0, fall));
            let rest = REST << (fall - 1);
            let raised = run(&mut g, at(6200, 0), rest - 20);
            assert_eq!(raised, 0);
            let raised = run(&mut g, at(6200, 0), WATCH + 20);
            assert_eq!(raised != 0, fall < FALLS, "{fall}");
        }
        assert_eq!(run(&mut g, at(4000, 0), 10_000), 0);
    }

    #[test]
    fn refused_detail_is_counted_in_play_from_line_to_line() {
        let mut r = Refused { last: None, frames: 0, refused: 0 };
        r.second((1_000, 50), true);
        assert_eq!(r.take(), (0, 0), "nothing is known of the time before");
        r.second((1_030, 55), true);
        r.second((1_090, 75), false);
        r.second((1_120, 76), true);
        assert_eq!(r.take(), (60, 6));
        r.second((1_150, 76), true);
        assert_eq!(r.take(), (30, 0));
    }

    #[test]
    fn nothing_is_raised_with_windows_short_of_memory() {
        let mut g = Grown::default();
        assert_eq!(run(&mut g, Second { commit: false, ..at(4000, 0) }, 1000), 0);
        assert_eq!(run(&mut g, at(4000, 0), WATCH - 1), 0, "watched anew");
        assert_eq!(run(&mut g, at(4000, 0), 1), 128);
    }
}
