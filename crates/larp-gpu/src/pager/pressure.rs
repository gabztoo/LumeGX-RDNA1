//! What the title does about a full pool, and how full its own heaps are: two lines of the log.
//!
//! Once a frame the title looks whether its pool was refused (`xmem_stream_pressure_frame_update_q`).
//! While it was, it goes up a ladder of seven rungs (0 to 6), each giving more back than the one
//! before; past the last it counts the passes that found nothing more to give, and from the third
//! one on the resources that wait to be thrown out. Its counters are read right after its look, on
//! its own thread, which is the one that writes them: no lock is needed. A line says a rung higher
//! than those said in the last minute, and one a minute what there was in it, only with pressure.
//!
//! **Blocking loads.** The title breaks into the debugger over a full pool in its streaming pause, and
//! as well while it loads with its game held and no pause ([`blocking`]). Such a load counts as the
//! pause does, but only from the moment the pool refused something in it ([`Locked::counts_as_pause`]):
//! a short one, or one with room, lends nothing. It ends with the title's flag.
//!
//! **The last net.** With the loans at their end (the title's own budget in use, or none lowered) a
//! hold can still not end: the title breaks, or, in the wait that follows a blocking load's refusal
//! (title+0x2596530), sleeps until every load is in, with no check of the pool and no end of its
//! own. So the break is a no-op that is counted ([`breaks`]), and where one was passed, or where
//! every hand-out of a hold was refused for [`STUCK_FOR`], the pool may go past the title's own
//! budget in that hold, by [`STEP`] at a time and [`PAST`] at the most ([`Locked::go_past`]). Memory
//! past the budget is a slower moment; a hold without end is a lost game. It goes back as any loan.
//!
//! The title's heaps (its arenas) are made at the start and never grow. Each keeps its size, what
//! is free and the least that ever was free; one line has them all.

use super::*;
use std::fmt::Write;

/// Where the title keeps what is read here: addresses in its image.
#[derive(Clone, Copy, Debug)]
pub struct Watch {
    /// Up (bit 0) while the title loads with its game held and no pause (a byte).
    pub blocking: usize,
    /// The table of its heaps: [`ARENAS`] pointers.
    pub arenas: usize,
    /// The classes (vtables) of the heaps that keep their figures at [`FIGURES`].
    pub heap_classes: [usize; 2],
    /// The write-combined heap, whose class keeps others: its size at +48, in use at +88.
    pub wc_heap: usize,
}

static WATCH: OnceLock<Watch> = OnceLock::new();

/// Called once, before the title runs.
pub fn install(watch: Watch) {
    let _ = WATCH.set(watch);
}

/// Whether there is a player in a world.
static WORLD: OnceLock<fn() -> bool> = OnceLock::new();

/// The front end's answer to whether a world is loaded.
pub fn set_world_probe(probe: fn() -> bool) {
    let _ = WORLD.set(probe);
}

/// Whether there is a player in a world, where the front end can tell.
pub(crate) fn in_world() -> bool {
    WORLD.get().is_some_and(|there| there())
}

/// Whether the title loads with its game held and no pause.
pub(super) fn blocking() -> bool {
    // SAFETY: the title's flag, a byte in its image.
    WATCH
        .get()
        .is_some_and(|w| unsafe { (w.blocking as *const u8).read_volatile() } & 1 != 0)
}

/// The pool refused something in the blocking load held now.
static WANTED: AtomicU8 = AtomicU8::new(0);

/// Whether the title is in a blocking load that counts as its streaming pause.
pub(super) fn blocking_wants() -> bool {
    WANTED.load(Relaxed) != 0 && blocking()
}

/// Whether a refusal now would make the blocking load count as the pause.
pub(super) fn may_count() -> bool {
    WANTED.load(Relaxed) == 0 && LOWERED.load(Relaxed) != 0 && stream_loan_on() && blocking()
}

impl Locked {
    /// Something was refused: from here on the blocking load held counts as the pause. True where
    /// that is new.
    pub(super) fn counts_as_pause(&self) -> bool {
        if !may_count() {
            return false;
        }
        WANTED.store(1, Relaxed);
        true
    }
    /// `asked` bytes were refused at the loans' end: true where the hold does not end by itself and
    /// the ceiling of its loans was raised past the title's own budget. With no budget lowered the
    /// title's own is from here on the one that is lent past and gone back to.
    pub(super) fn go_past(&self, asked: u64) -> bool {
        if !may_go_past(self) {
            return false;
        }
        if LOWERED.load(Relaxed) == 0 {
            let (own, share) = limit::titles();
            if own == 0 {
                return false;
            }
            needed::SHARE.store(share, Relaxed);
            OWN.store(own, Relaxed);
            LOWERED.store(own, Relaxed);
        }
        if blocking() {
            WANTED.store(1, Relaxed);
        }
        let before = EXTRA.load(Relaxed);
        let to = before.saturating_add(STEP.max(asked)).min(PAST);
        EXTRA.store(to, Relaxed);
        // The next settle sets it anew.
        CEILING.store(0, Relaxed);
        if before == 0 {
            tracing::warn!(
                in_use_mb = self.used() >> 20,
                blocking_load = blocking(),
                "streamed memory: the game is held by a load and its full pool lets nothing in: until the load is \
                 over it is lent for up to {} MB, {} MB past the game's own budget, whatever the card has free",
                (OWN.load(Relaxed) + PAST) >> 20,
                PAST >> 20
            );
        }
        true
    }
}

/// A hold in which nothing was handed out for this long, refusals not further apart than the
/// second, does not end by itself. In ms.
const STUCK_FOR: u64 = 3_000;
const STUCK_GAP: u64 = 1_000;
/// What the pool may take past the title's own budget in such a hold, at once and in all.
const STEP: u64 = 256 << 20;
const PAST: u64 = 1 << 30;

/// The first and the last of the refusals in a row of the hold held now (0: none).
static STUCK: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// What the pool may take past the title's own budget in the hold held now.
static EXTRA: AtomicU64 = AtomicU64::new(0);
/// Times the title came to its break, which is a no-op that counts here, and those seen.
static BREAKS: AtomicU32 = AtomicU32::new(0);
static BREAKS_SEEN: AtomicU32 = AtomicU32::new(0);
/// It came there in the hold held now.
static BROKE: AtomicU8 = AtomicU8::new(0);

/// Where the no-op in the place of the title's break counts.
pub fn breaks() -> &'static AtomicU32 {
    &BREAKS
}

/// `LARP_STREAM_LAST_NET`, on unless `0` or `off`; off with the other loans.
pub fn net_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let off = std::env::var("LARP_STREAM_LAST_NET").is_ok_and(|v| {
            let v = v.trim();
            v == "0" || v.eq_ignore_ascii_case("off")
        });
        !off && stream_loan_on()
    })
}

/// The time in ms, which a test sets forward.
fn now() -> u64 {
    #[cfg(test)]
    {
        1_000_000 + tests::LATER.get()
    }
    #[cfg(not(test))]
    {
        tick()
    }
}

/// Whether the title holds its game in a way its break ends.
pub(super) fn held(t: &Title) -> bool {
    // SAFETY: the title's pause reasons, a byte in its image.
    let pause =
        t.pause != 0 && unsafe { (t.pause as *const u8).read_volatile() } & STREAMING_PAUSE != 0;
    pause || blocking()
}

/// The pool was refused.
pub(super) fn refused(t: &Title) {
    if !held(t) {
        return;
    }
    let now = now();
    if now.saturating_sub(STUCK[1].swap(now, Relaxed)) > STUCK_GAP {
        STUCK[0].store(now, Relaxed);
    }
}

/// Windows had no memory for a hand-out, or one is left out for that. In a hold it counts as a
/// refusal: what the hold waits for has not come in, whatever refused it, and the pool may be full
/// as well, which nothing asks while the load is left out.
pub(super) fn short_of_commit(t: &Title) {
    if held(t) {
        SHORT_AT.store(now(), Relaxed);
        refused(t);
    }
}

/// When a hold last had to do without a hand-out for want of Windows' memory (ms).
static SHORT_AT: AtomicU64 = AtomicU64::new(0);
/// A hold that lets nothing in for so long for want of Windows' memory is told of in it (ms).
const TOLD_AFTER: u64 = 10_000;

/// Whether the title is held by a load that lets nothing in, and has for [`TOLD_AFTER`], for want
/// of Windows' memory: the player would look at a load screen that does not end, with no reason.
pub(crate) fn held_for_commit() -> bool {
    let (now, last) = (now(), STUCK[1].load(Relaxed));
    last != 0
        && now.saturating_sub(last) <= STUCK_GAP
        && now.saturating_sub(SHORT_AT.load(Relaxed)) <= STUCK_GAP
        && now.saturating_sub(STUCK[0].load(Relaxed)) >= TOLD_AFTER
        && TITLE.get().is_some_and(held)
}

/// Something was handed out.
pub(super) fn handed_out() {
    if STUCK[1].load(Relaxed) != 0 {
        STUCK[1].store(0, Relaxed);
    }
}

/// What the pool may take past the title's own budget now.
pub(super) fn extra() -> u64 {
    EXTRA.load(Relaxed)
}

/// Whether a refusal now would let the pool past the title's own budget ([`Locked::go_past`]).
pub(super) fn may_go_past(t: &Title) -> bool {
    let (extra, last) = (EXTRA.load(Relaxed), STUCK[1].load(Relaxed));
    let sure = extra != 0 || BROKE.load(Relaxed) != 0;
    if extra >= PAST || !sure && last == 0 {
        return false;
    }
    let now = now();
    let stuck = last != 0
        && now.saturating_sub(last) <= STUCK_GAP
        && now.saturating_sub(STUCK[0].load(Relaxed)) >= STUCK_FOR;
    (sure || stuck) && held(t) && net_on()
}

/// Nothing holds the title's game: what was known of the hold is over.
pub(super) fn hold_over(t: &Title) {
    if WANTED.load(Relaxed) != 0 && !blocking() {
        WANTED.store(0, Relaxed);
    }
    let known = EXTRA.load(Relaxed) != 0 || STUCK[1].load(Relaxed) != 0 || BROKE.load(Relaxed) != 0;
    if known && !held(t) {
        EXTRA.store(0, Relaxed);
        STUCK[1].store(0, Relaxed);
        BROKE.store(0, Relaxed);
    }
}

/// Whether the title has come to its break since this was last asked, for the first time in a hold.
fn broke() -> bool {
    let count = BREAKS.load(Relaxed);
    BREAKS_SEEN.swap(count, Relaxed) != count && BROKE.swap(1, Relaxed) == 0
}

/// Offsets in the object of the title's look: refused now, passes past the last rung with nothing
/// to give back, resources that wait to be thrown out as last counted, the rung (-1: none).
const REFUSED: usize = 0x4A4;
const PASSES: usize = 0xDF0;
const UNUSED: usize = 0xDF8;
const RUNG: usize = 0xDFC;

/// The title's counters right after one of its looks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Look {
    refused: bool,
    passes: u32,
    unused: u32,
    rung: i32,
    blocking: bool,
}

/// The least between two lines, and what the second kind sums up, in ms.
const APART: u64 = 5_000;
const MINUTE: u64 = 60_000;

/// What was seen since the last sum.
struct Seen {
    /// The highest rung said, and one that is still to be said, with when.
    said: i32,
    owed: Option<Look>,
    said_at: Option<u64>,
    from: u64,
    frames: u32,
    refused: u32,
    blocking: u32,
    rung: i32,
    passes: u32,
}

#[derive(PartialEq, Eq, Debug)]
enum Say {
    Rung(Look),
    Minute {
        frames: u32,
        refused: u32,
        blocking: u32,
        rung: i32,
        passes: u32,
        /// Frames in which no load was refused and texture detail did not fit, and whether the
        /// title is told of those (they are then in `refused` too).
        detail_frames: u32,
        told_of_detail: bool,
    },
}

impl Seen {
    const fn new(from: u64) -> Seen {
        Seen {
            said: -1,
            owed: None,
            said_at: None,
            from,
            frames: 0,
            refused: 0,
            blocking: 0,
            rung: -1,
            passes: 0,
        }
    }
    /// A frame's look at `now`; what is to be said.
    fn look(&mut self, now: u64, l: Look) -> Option<Say> {
        self.frames += 1;
        self.refused += u32::from(l.refused);
        self.blocking += u32::from(l.refused && l.blocking);
        self.rung = self.rung.max(l.rung);
        self.passes = self.passes.max(l.passes);
        if l.rung > self.said && self.owed.is_none_or(|o| l.rung > o.rung) {
            self.owed = Some(l);
        }
        if self.said_at.is_none_or(|at| now >= at + APART)
            && let Some(l) = self.owed.take()
        {
            (self.said, self.said_at) = (l.rung, Some(now));
            return Some(Say::Rung(l));
        }
        if now < self.from + MINUTE {
            return None;
        }
        let (detail_frames, told_of_detail) = limit::detail_frames();
        let Seen {
            said_at,
            frames,
            refused,
            blocking,
            rung,
            passes,
            ..
        } = *self;
        *self = Seen {
            said_at,
            ..Seen::new(now)
        };
        (refused != 0 || detail_frames != 0).then_some(Say::Minute {
            frames,
            refused,
            blocking,
            rung,
            passes,
            detail_frames,
            told_of_detail,
        })
    }
}

static SEEN: Mutex<Option<Seen>> = Mutex::new(None);

/// The load last refused (its number and bytes, the pool's use and budget then, and when, in ms),
/// and tries refused since the last sum.
static LAST: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
static TRIES: AtomicU64 = AtomicU64::new(0);

/// The pool's budget refused the load `id` of `size` bytes.
pub(super) fn load_refused(id: u32, size: u64) {
    LAST[0].store(u64::from(id), Relaxed);
    LAST[1].store(size, Relaxed);
    if let Some((used, budget)) = pool_now() {
        LAST[2].store(used, Relaxed);
        LAST[3].store(budget, Relaxed);
    }
    LAST[4].store(crate::host::now_us() / 1_000, Relaxed);
    TRIES.fetch_add(1, Relaxed);
}

/// The load last refused, for a line, with the pool as it was then: the line's own figures are of
/// the moment it is written, which can be most of a minute later.
fn last_refused() -> String {
    match LAST[1].load(Relaxed) {
        0 => "none".into(),
        size => format!(
            "{} of {} KB, {:.1} s ago with {} of {} MB in use",
            needed::store_name(LAST[0].load(Relaxed) as u32),
            size >> 10,
            (crate::host::now_us() / 1_000).saturating_sub(LAST[4].load(Relaxed)) as f64 / 1e3,
            LAST[2].load(Relaxed) >> 20,
            LAST[3].load(Relaxed) >> 20
        ),
    }
}

/// After the title's look at its pool, on its thread. `object` is what the look keeps its counters
/// in.
///
/// # Safety
/// `object` is null or the object the title's look was just given.
pub unsafe fn after_check(object: usize) {
    if object == 0 || !object.is_multiple_of(8) {
        return;
    }
    // SAFETY: the title's own look has just read and written these on this thread.
    let l = unsafe {
        let at = object as *const u8;
        let word = |o: usize| at.add(o).cast::<u32>().read_volatile();
        Look {
            refused: at.add(REFUSED).read_volatile() != 0,
            passes: word(PASSES),
            unused: word(UNUSED),
            rung: word(RUNG) as i32,
            blocking: blocking(),
        }
    };
    let now = tick();
    let say = SEEN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(|| Seen::new(now))
        .look(now, l);
    let mb = |f: fn((u64, u64)) -> u64| pool_now().map_or(0, f) >> 20;
    match say {
        None => {}
        Some(Say::Rung(l)) => tracing::info!(
            in_use_mb = mb(|p| p.0),
            budget_mb = mb(|p| p.1),
            blocking_load = l.blocking,
            unused = l.unused,
            "streamed memory: the game's pool is refused: step {} of 6 of what it does for room, {} passes with nothing \
             left to give; last refused load: {}",
            l.rung,
            l.passes,
            last_refused()
        ),
        Some(Say::Minute {
            frames,
            refused,
            blocking,
            rung,
            passes,
            detail_frames,
            told_of_detail,
        }) => tracing::info!(
            in_use_mb = mb(|p| p.0),
            budget_mb = mb(|p| p.1),
            tries = TRIES.swap(0, Relaxed),
            "streamed memory: in the last minute the game's pool was refused in {refused} of {frames} frames ({blocking} in \
             a blocking load), {}, {passes} passes with nothing left to give (tries: of that minute, in_use_mb: now); last refused load: {}; frames in which no load was refused \
             and only texture detail did not fit: {detail_frames}, {}",
            highest(rung),
            last_refused(),
            if told_of_detail { "told to the game as a refused pool all the same" } else { "not told to the game (LARP_POOL_TELL_LOADS)" }
        ),
    }
    if broke() {
        tracing::warn!(
            "streamed memory: the game took its full pool for deadlocked in a load and would have ended here (its \
             breakpoint, 0x80000003); it goes on, and more memory is lent"
        );
    }
    heaps_now(now);
}

/// The highest step of a minute in words; below nought the title took none.
fn highest(rung: i32) -> String {
    if rung < 0 { "no step taken for room".to_owned() } else { format!("up to step {rung} of 6") }
}

/// The title's heaps.
const ARENAS: usize = 9;
/// Where a heap's object keeps its size, what is in use (16 bytes from the start), what is free
/// and the least that ever was free: eight bytes each.
const FIGURES: usize = 0x1230;
const FIRST_USE: u64 = 16;

/// The most in use of the write-combined heap at any look: its class keeps no least of its own.
static WC_MOST: AtomicU64 = AtomicU64::new(0);

/// The heaps' line comes this long after a world is first there, then as often as the second.
const SETTLED: u64 = 10_000;
const HEAPS_EVERY: u64 = 600_000;

/// When the world was first asked for, and when the heaps' line is next due (0: no world yet).
static ASKED_AT: AtomicU64 = AtomicU64::new(0);
static HEAPS_DUE: AtomicU64 = AtomicU64::new(0);

fn heaps_now(now: u64) {
    let Some(w) = WATCH.get() else { return };
    // SAFETY: the write-combined heap's object is in the title's image; one counter of eight bytes.
    WC_MOST.fetch_max(
        unsafe { ((w.wc_heap + 88) as *const u64).read_volatile() },
        Relaxed,
    );
    spare_second(w, now);
    match HEAPS_DUE.load(Relaxed) {
        0 => {
            if now >= ASKED_AT.load(Relaxed) + 1000 {
                ASKED_AT.store(now, Relaxed);
                if in_world() {
                    HEAPS_DUE.store(now + SETTLED, Relaxed);
                }
            }
        }
        due if now >= due => {
            HEAPS_DUE.store(now + HEAPS_EVERY, Relaxed);
            heaps_line("in play");
        }
        _ => {}
    }
}

/// The run ends in order: the heaps once more, and what the title's full loader held back.
pub fn at_end() {
    needed::held::at_end();
    if WATCH.get().is_some() {
        heaps_line("at the end");
    }
}

/// The number of the title's heap that nothing is known to use (`LARP_SPARE_HEAP`).
const SPARE: usize = 4;

/// Whether a heap with so much in use, free now and free at the least was ever allocated from.
fn touched(used: u64, free: u64, least: u64) -> bool {
    used > FIRST_USE || least != free
}

/// Once a second: says it, once, when the title first takes memory from [`SPARE`], which then
/// cannot be left out.
fn spare_second(w: &Watch, now: u64) {
    /// When it is looked at next; `u64::MAX`: it was said.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if now < NEXT.load(Relaxed) {
        return;
    }
    NEXT.store(now + 1000, Relaxed);
    let eight = |at: usize| needed::peek::<8>(at).map(u64::from_le_bytes);
    let Some(at) = eight(w.arenas + 8 * SPARE).filter(|&at| at != 0).map(|at| at as usize) else { return };
    if !eight(at).is_some_and(|class| w.heap_classes.contains(&(class as usize))) {
        return;
    }
    let [_, Some(used), Some(free), Some(least)] = [0, 8, 16, 24].map(|o| eight(at + FIGURES + o)) else { return };
    if touched(used, free, least) {
        NEXT.store(u64::MAX, Relaxed);
        tracing::warn!(
            "the game's own heap {SPARE} is used: {} KB in use now, {} KB at most so far (it needs LARP_SPARE_HEAP=1)",
            used >> 10,
            (used + free).saturating_sub(least) >> 10
        );
    }
}

fn heaps_line(when: &str) {
    let Some(w) = WATCH.get() else { return };
    tracing::info!("the game's own heaps {when}, in MB: {}", heaps(w));
}

/// Each heap by its number: size, free now, the least free so far. Read as the kernel reads: what
/// is not there is left out.
fn heaps(w: &Watch) -> String {
    let eight = |at: usize| needed::peek::<8>(at).map(u64::from_le_bytes);
    let mb = |b: u64| b as f64 / 1048576.0;
    let mut line = String::new();
    for i in 0..ARENAS {
        let Some(at) = eight(w.arenas + 8 * i)
            .filter(|&at| at != 0)
            .map(|at| at as usize)
        else {
            continue;
        };
        let _ = if at == w.wc_heap {
            let (Some(size), Some(used)) = (eight(at + 48), eight(at + 88)) else {
                continue;
            };
            let least = size.saturating_sub(WC_MOST.load(Relaxed).max(used));
            write!(
                line,
                "{i}: {:.0}, free {:.1}, least {:.1} (by the frame); ",
                mb(size),
                mb(size.saturating_sub(used)),
                mb(least)
            )
        } else {
            // A part of no size is an object of another class.
            if !eight(at).is_some_and(|class| w.heap_classes.contains(&(class as usize))) {
                continue;
            }
            let figures = [0, 8, 16, 24].map(|o| eight(at + FIGURES + o));
            let [Some(size), Some(used), Some(free), Some(least)] = figures else {
                continue;
            };
            if !touched(used, free, least) {
                write!(line, "{i}: {:.0}, never touched; ", mb(size))
            } else {
                write!(
                    line,
                    "{i}: {:.0}, free {:.1}, least {:.1}; ",
                    mb(size),
                    mb(free),
                    mb(least)
                )
            }
        };
    }
    line.truncate(line.trim_end_matches("; ").len());
    if line.is_empty() {
        "none found".into()
    } else {
        line
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::tests::{MIB, PAST_ROOM, try_map};
    use super::*;

    /// The title's flag of a blocking load.
    static T_BLOCKING: AtomicU8 = AtomicU8::new(0);
    static T_WC: [AtomicU64; 12] = [const { AtomicU64::new(0) }; 12];

    /// As the title starts, for the tests that take its lock.
    pub(in super::super) fn clear() {
        let (blocking, wc_heap) = (T_BLOCKING.as_ptr() as usize, T_WC.as_ptr() as usize);
        install(Watch {
            blocking,
            arenas: 0,
            heap_classes: [0; 2],
            wc_heap,
        });
        T_BLOCKING.store(0, Relaxed);
        WANTED.store(0, Relaxed);
        EXTRA.store(0, Relaxed);
        STUCK[1].store(0, Relaxed);
        SHORT_AT.store(0, Relaxed);
        BROKE.store(0, Relaxed);
        BREAKS_SEEN.store(BREAKS.load(Relaxed), Relaxed);
        LATER.set(0);
    }

    thread_local! {
        /// How far [`now`] is set forward on this test thread.
        pub(super) static LATER: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }

    #[test]
    fn a_heap_is_touched_once_anything_was_ever_taken_from_it() {
        let size = 0xC20_0000;
        assert!(!touched(FIRST_USE, size - FIRST_USE, size - FIRST_USE));
        assert!(touched(FIRST_USE + 64, size - 80, size - 80));
        // All of it was given back: the least that was free says so.
        assert!(touched(FIRST_USE, size - FIRST_USE, size - 4096));
    }

    pub(in super::super) fn wait(ms: u64) {
        LATER.set(LATER.get() + ms);
    }

    const OWN_MB: u64 = 3977 * MIB;

    /// A hand-out is tried every 100 ms until it fits or `tries` are over; how many were refused.
    fn tries(size: u64, tries: u32) -> u32 {
        (0..tries)
            .find(|_| {
                wait(100);
                let t = Locked::take();
                let fits = t.used() + size <= t.budget() || t.lend(size);
                if fits {
                    t.set_used(t.used() + size);
                    handed_out();
                } else {
                    t.starve();
                }
                t.settle();
                fits
            })
            .unwrap_or(tries)
    }

    #[test]
    fn a_hold_the_titles_own_budget_does_not_end_is_lent_past_it() {
        for by_pause in [true, false] {
            // A lowered budget lent to its end, and the title's own with none lowered.
            for lowered in [LOW, 0] {
                let _serial = title_of_statics(OWN_MB, LOW);
                PAST_ROOM.set(true);
                crate::cardmem::set_room(Some(0));
                LOWERED.store(lowered, Relaxed);
                title_budget(OWN_MB);
                // In play: refused, for as long as it takes.
                assert_eq!(tries(MIB, 100), 100);
                hold(by_pause, true);
                let refused = tries(MIB, 100);
                assert!((30..=32).contains(&refused), "{refused}");
                assert!(budget() > OWN_MB && budget() <= OWN_MB + PAST);
                // What else the hold waits for goes in without a wait, up to the bound.
                assert_eq!(tries(300 * MIB, 5), 0);
                assert_eq!(tries(600 * MIB, 5), 0);
                assert_eq!(tries(300 * MIB, 50), 50);
                assert!(budget() <= OWN_MB + PAST);
                // Over: the budget follows the use down, and stays at the one before.
                hold(by_pause, false);
                before_pressure_check();
                assert_eq!(budget(), title().used());
                assert_eq!(extra(), 0);
                let t = Locked::take();
                t.set_used(LOW - MIB);
                t.settle();
                assert_eq!(budget(), if lowered == 0 { OWN_MB } else { LOW });
                PAST_ROOM.set(false);
            }
        }
    }

    #[test]
    fn a_hold_in_which_something_comes_in_is_not_lent_past_the_titles_budget() {
        let _serial = title_of_statics(OWN_MB, LOW);
        PAST_ROOM.set(true);
        title_budget(OWN_MB);
        hold(true, true);
        for _ in 0..10 {
            assert_eq!(tries(MIB, 25), 25);
            // The title gave something back.
            let t = Locked::take();
            t.set_used(OWN_MB - MIB);
            assert_eq!(tries(MIB, 1), 0);
        }
        // Refusals far apart are no wait.
        for _ in 0..10 {
            wait(2 * STUCK_GAP);
            assert_eq!(tries(MIB, 1), 1);
        }
        assert_eq!(extra(), 0);
        PAST_ROOM.set(false);
    }

    /// The title's own reservations are refused by the title itself: its flag alone tells, at its
    /// check once a frame.
    #[test]
    fn the_titles_own_reservations_get_past_a_full_pool_too() {
        for lowered in [LOW, 0] {
            let _serial = title_of_statics(OWN_MB, LOW);
            PAST_ROOM.set(true);
            LOWERED.store(lowered, Relaxed);
            title_budget(OWN_MB);
            hold(true, true);
            let mut frames = 0;
            while budget() < title().used() + LOAN_STEP {
                frames += 1;
                assert!(frames < 1000);
                wait(16);
                title().starve();
                before_pressure_check();
            }
            assert!(frames >= STUCK_FOR / 16, "{frames}");
            assert!(!Locked::take().starved());
            PAST_ROOM.set(false);
        }
    }

    #[test]
    fn the_titles_break_is_enough_to_go_past() {
        let _serial = title_of_statics(OWN_MB, LOW);
        PAST_ROOM.set(true);
        title_budget(OWN_MB);
        hold(true, true);
        assert_eq!(tries(MIB, 2), 2);
        assert!(!broke());
        breaks().fetch_add(1, Relaxed);
        assert!(broke() && !broke());
        assert_eq!(tries(MIB, 2), 0);
        // Told once a hold.
        breaks().fetch_add(1, Relaxed);
        assert!(!broke());
        PAST_ROOM.set(false);
    }

    /// Holds the title's game, by its streaming pause or by a blocking load.
    pub(in super::super) fn hold(by_pause: bool, on: bool) {
        let of = if by_pause {
            &super::super::tests::T_PAUSE
        } else {
            &T_BLOCKING
        };
        of.store(
            if on {
                if by_pause { STREAMING_PAUSE } else { 1 }
            } else {
                0
            },
            Relaxed,
        );
    }

    fn title_budget(to: u64) {
        Locked::take().set_budget(to);
    }

    const LOW: u64 = 2000 * MIB;

    fn budget() -> u64 {
        title().budget()
    }

    #[test]
    fn a_blocking_load_with_room_lends_nothing() {
        let _serial = title_of_statics(LOW - 100 * MIB, LOW);
        T_BLOCKING.store(1, Relaxed);
        assert!(Locked::take().lend(MIB));
        for _ in 0..10 {
            before_pressure_check();
        }
        assert_eq!((budget(), LOANS.load(Relaxed)), (LOW, 0));
        // Nor does play, full.
        T_BLOCKING.store(0, Relaxed);
        assert!(!Locked::take().lend(200 * MIB));
        before_pressure_check();
        assert_eq!((budget(), LOANS.load(Relaxed)), (LOW, 0));
    }

    #[test]
    fn a_blocking_load_that_is_refused_is_lent_for_and_the_loan_goes_back_after_it() {
        let _serial = title_of_statics(LOW, LOW);
        T_BLOCKING.store(1, Relaxed);
        assert!(Locked::take().lend(4 * MIB));
        assert_eq!(budget(), LOW + 4 * MIB + LOAN_STEP);
        // The card's room is the bound, as in the pause.
        crate::cardmem::set_room(Some(50 * MIB));
        let t = Locked::take();
        assert!(!t.lend(51 * MIB));
        assert!(t.budget() <= LOW + 50 * MIB);
        t.set_used(LOW + 20 * MIB);
        // Over: with the use, then whole.
        T_BLOCKING.store(0, Relaxed);
        before_pressure_check();
        assert_eq!(budget(), LOW + 20 * MIB);
        t.set_used(LOW - MIB);
        t.settle();
        assert_eq!(budget(), LOW);
        assert_eq!(
            (
                WANTED.load(Relaxed),
                CEILING.load(Relaxed),
                PAUSE_SAID.load(Relaxed)
            ),
            (0, 0, 0)
        );
        // The next one with room lends nothing.
        T_BLOCKING.store(1, Relaxed);
        before_pressure_check();
        assert_eq!(budget(), LOW);
    }

    #[test]
    fn a_pool_refused_before_a_blocking_load_passes_the_titles_check_in_it() {
        let _serial = title_of_statics(LOW - MIB, LOW);
        PAST_ROOM.set(true);
        crate::cardmem::set_room(Some(0));
        let t = Locked::take();
        // The title's own reservations are refused by itself: only its flag tells.
        t.starve();
        before_pressure_check();
        assert!(
            t.starved() && budget() == LOW,
            "in play the title copes by its own means"
        );
        T_BLOCKING.store(1, Relaxed);
        before_pressure_check();
        assert!(!t.starved());
        assert!(budget() >= t.used() + LOAN_STEP);
        PAST_ROOM.set(false);
    }

    /// A thread refused in play tries again without the lock: not once a blocking load began.
    #[test]
    fn a_retry_sees_that_a_blocking_load_began() {
        let _serial = title_of_statics(LOW, LOW);
        assert!(!try_map(MIB));
        assert!(stays_refused(title(), MIB));
        T_BLOCKING.store(1, Relaxed);
        assert!(!stays_refused(title(), MIB));
        assert!(Locked::take().lend(MIB));
    }

    fn title_of_statics(used: u64, lowered: u64) -> std::sync::MutexGuard<'static, ()> {
        super::super::tests::title_of_statics(used, lowered)
    }

    fn at(rung: i32, passes: u32) -> Look {
        Look {
            refused: rung >= 0,
            passes,
            unused: 7,
            rung,
            blocking: false,
        }
    }

    #[test]
    fn a_rung_is_said_once_a_minute_and_the_minute_only_with_pressure() {
        let _serial = title_of_statics(LOW, LOW);
        let mut s = Seen::new(1000);
        assert_eq!(s.look(1000, at(-1, 0)), None);
        assert_eq!(s.look(1100, at(0, 0)), Some(Say::Rung(at(0, 0))));
        // Higher ones within the next seconds: the highest of them, once.
        for (now, rung) in [(1200, 1), (1300, 3), (1400, -1), (1500, 2)] {
            assert_eq!(s.look(now, at(rung, 0)), None);
        }
        assert_eq!(s.look(6100, at(-1, 0)), Some(Say::Rung(at(3, 0))));
        // As high as said: not again in this minute.
        assert_eq!(s.look(20_000, at(3, 0)), None);
        assert_eq!(s.look(30_000, at(6, 2)), Some(Say::Rung(at(6, 2))));
        let blocked = Look {
            blocking: true,
            ..at(6, 9)
        };
        assert_eq!(s.look(31_000, blocked), None);
        let sum = Say::Minute {
            frames: 11,
            refused: 7,
            blocking: 1,
            rung: 6,
            passes: 9,
            detail_frames: 0,
            told_of_detail: true,
        };
        assert_eq!(s.look(61_000, at(-1, 0)), Some(sum));
        // The next minute: nothing to say, then the ladder from the start.
        assert_eq!(s.look(70_000, at(-1, 0)), None);
        assert_eq!(s.look(121_000, at(-1, 0)), None);
        assert_eq!(s.look(121_100, at(2, 0)), Some(Say::Rung(at(2, 0))));
    }

    #[test]
    fn a_minute_without_a_step_does_not_name_one() {
        assert_eq!([-1, 0, 6].map(highest), ["no step taken for room", "up to step 0 of 6", "up to step 6 of 6"]);
    }

    #[test]
    fn the_counters_are_read_where_the_title_keeps_them() {
        let mut object = vec![0u64; 0x200];
        let at = object.as_mut_ptr() as usize;
        for null in [0, 4] {
            // SAFETY: nothing is read of either.
            unsafe { after_check(null) };
        }
        // SAFETY: the test's own block, larger than the last offset.
        unsafe {
            ((at + RUNG) as *mut i32).write(-1);
            after_check(at);
        }
    }

    #[test]
    fn the_heaps_line_tells_an_untouched_heap_and_leaves_out_what_is_none() {
        const MB: u64 = 1 << 20;
        let heap = |class: u64, figures: [u64; 4]| {
            let mut o = vec![0u64; FIGURES / 8 + 4];
            o[0] = class;
            o[FIGURES / 8..].copy_from_slice(&figures);
            o
        };
        let main = heap(100, [1180 * MB, 700 * MB, 480 * MB, 400 * MB]);
        let spare = heap(200, [194 * MB, 16, 194 * MB - 16, 194 * MB - 16]);
        // Used once and all given back.
        let once = heap(200, [258 * MB, 16, 258 * MB - 16, 200 * MB]);
        let stub = heap(300, [0; 4]);
        let mut wc = vec![0u64; 20];
        (wc[6], wc[11]) = (2048 * MB, 1000 * MB);
        let p = |v: &Vec<u64>| v.as_ptr() as u64;
        // 6 names memory that is not there.
        let table = [p(&main), p(&stub), p(&wc), 0, p(&spare), p(&once), 8, 0, 0];
        let w = Watch {
            blocking: 0,
            arenas: table.as_ptr() as usize,
            heap_classes: [100, 200],
            wc_heap: p(&wc) as usize,
        };
        assert_eq!(
            heaps(&w),
            "0: 1180, free 480.0, least 400.0; 2: 2048, free 1048.0, least 1048.0 (by the frame); \
             4: 194, never touched; 5: 258, free 258.0, least 200.0"
        );
        let none = [0u64; ARENAS];
        assert_eq!(
            heaps(&Watch {
                arenas: none.as_ptr() as usize,
                ..w
            }),
            "none found"
        );
    }
}
