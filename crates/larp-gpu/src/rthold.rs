//! `LARP_RT_BOOKS_HOLD` (on with the light by our rays, `crate::lightset`; `0`: every frame walks): while no probe asks our tree (`crate::swrt`), render phase 78 does not walk over the title's
//! ray-tracing scene. Its records are held meanwhile, so the tree stays whole and nothing is made anew when a room comes into view.
//!
//! The phase empties one half of its two tables, writes the frame's records into it, takes over what it finds in the other, and frees
//! what is left there. In a held frame it is told that no scene is there (as with `LARP_RT_BOOKS=1`), and in the place of the freeing the
//! two halves change places: just what a walk that met every object again would leave (`apps/larp`, `rtbooks.rs`). Every few seconds one
//! frame walks over everything ([`Frame::Look`]), and our thread goes on with what that one had (`Tops` in `crate::swrt`).
//!
//! What counts as asking is a probe whose rays the title lights, in a room, on what moves or in the street by night ([`traced`]). The
//! sun's rays for the title's cache (`crate::swrtsun`, a few a frame by day) ask too and wake nothing: their answers are then up to
//! [`EVERY`] old. Without word from the card nothing rests.
//!
//! Memory the streaming takes back is asked for before each frame is chosen: a record knows its things by key and counts, not by where
//! their vertices lie, so one held over a change of hands would be taken for the new owner's. That very frame is a look, which leaves
//! such a record the same single frame it has always had.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// What a run of phase 78 does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Frame {
    /// As the title has it.
    Whole = 1,
    /// The same, within a rest: our thread keeps what it has.
    Look,
    /// No walk; the records stay.
    Held,
}
/// Why a look came.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    Begins,
    Streamed,
    Empty,
    Time,
    Way,
}

/// So long nobody has asked before it rests, and so long a look holds (seconds).
const QUIET: f64 = 5.0;
const EVERY: f64 = 5.0;
/// The camera's way since the last look, and within one frame (a cut), in metres.
const WAY: f32 = 40.0;
const CUT: f32 = 20.0;

/// What a frame is chosen by.
struct Now {
    /// Seconds.
    at: f64,
    /// Whether a probe has asked the tree of late; None: no word from the card.
    asked: Option<bool>,
    /// The tree is whole and nothing waits for it.
    settled: bool,
    camera: [f32; 3],
    /// The half that would be held has no records.
    empty: bool,
    /// The streaming took something back that a record may name.
    streamed: bool,
}

struct Rest {
    quiet: Option<f64>,
    /// The last look, while it rests.
    looked: Option<(f64, [f32; 3])>,
    camera: [f32; 3],
}
impl Rest {
    const fn new() -> Rest {
        Rest { quiet: None, looked: None, camera: [0.0; 3] }
    }
    fn next(&mut self, n: &Now) -> (Frame, Option<Why>) {
        let way = |from: [f32; 3]| (0..3).map(|k| (n.camera[k] - from[k]).powi(2)).sum::<f32>().sqrt();
        // (A place that is no number is a cut.)
        let cut = !(way(std::mem::replace(&mut self.camera, n.camera)) <= CUT);
        if cut || n.asked != Some(false) {
            (self.quiet, self.looked) = (None, None);
            return (Frame::Whole, None);
        }
        let since = *self.quiet.get_or_insert(n.at);
        let Some((at, from)) = self.looked else {
            if n.at - since < QUIET || !n.settled {
                return (Frame::Whole, None);
            }
            self.looked = Some((n.at, n.camera));
            return (Frame::Look, Some(Why::Begins));
        };
        let why = [(n.streamed, Why::Streamed), (n.empty, Why::Empty), (n.at - at >= EVERY, Why::Time), (way(from) >= WAY, Why::Way)].into_iter().find(|w| w.0).map(|w| w.1);
        if why.is_none() {
            return (Frame::Held, None);
        }
        self.looked = Some((n.at, n.camera));
        (Frame::Look, why)
    }
}

fn asked_from(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}
/// Whether `LARP_RT_BOOKS_HOLD` asks for it, by itself or with the light's set.
pub fn asked() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED.get_or_init(|| asked_from(crate::lightset::var("LARP_RT_BOOKS_HOLD").as_deref()))
}
/// Settled once the host and whose light the rooms have are known.
static ON: OnceLock<bool> = OnceLock::new();

/// Whether it is and may be: nothing but our own rays reads the records, and the title's light says whether they are asked.
fn on() -> bool {
    if !asked() || !crate::scenepass::is_host_known() || !crate::swrttitle::settled() {
        return false;
    }
    *ON.get_or_init(|| {
        let others = crate::rtbooks::other_readers()
            .or((!crate::swrttitle::on()).then_some("only the title's light says whether our rays are asked (LARP_SWRT_LIGHT=title)"))
            .or(crate::rtbooks::near_asked().then_some("not beside LARP_RT_BOOKS_NEAR=1"))
            .or(crate::swrt::pictured().then_some("pictures of the tree are asked for"));
        match others {
            // (Asked for by hand and not to be had is worth a warning; by the set it is as it should be.)
            Some(why) if larp_core::switch::is_set("LARP_RT_BOOKS_HOLD") => tracing::warn!("ray-tracing scene's records: LARP_RT_BOOKS_HOLD=1 does nothing: {why}"),
            Some(why) => tracing::info!("ray-tracing scene's records: not held while no probe asks (LARP_RT_BOOKS_HOLD): {why}"),
            None => tracing::info!("ray-tracing scene's records: held while no probe asks our tree (LARP_RT_BOOKS_HOLD=1)"),
        }
        others.is_none()
    })
}

/// What this run of the phase does, from its first question to its last call; 0: not asked yet.
static RUN: AtomicU8 = AtomicU8::new(0);
static RESTS: AtomicBool = AtomicBool::new(false);
static RULE: Mutex<Rest> = Mutex::new(Rest::new());

/// At a question of phase 78 whether a set is there: what its run does, chosen at the first. `camera`: its place, whole; `empty`: the
/// half that would be held has no records.
pub fn at_question(camera: [f32; 3], empty: bool) -> Frame {
    if let Some(frame) = now() {
        return frame;
    }
    let mut frame = Frame::Whole;
    if on() {
        // (Asked for in every frame: what was given back before a walk is no matter behind it.)
        let out = crate::swrt::streamed_out();
        COUNTS[3].fetch_add(u64::from(out), Relaxed);
        let n = Now { at: clock(), asked: word(clock_ms(), ASKED_AT.load(Relaxed), QUIET_AT.load(Relaxed)), settled: SETTLED.load(Relaxed), camera, empty, streamed: out > 0 };
        let why;
        (frame, why) = RULE.lock().unwrap_or_else(|e| e.into_inner()).next(&n);
        RESTS.store(matches!(frame, Frame::Look | Frame::Held), Relaxed);
        COUNTS[frame as usize - 1].fetch_add(1, Relaxed);
        if let Some(why) = why {
            LOOKS[why as usize].fetch_add(1, Relaxed);
        }
    }
    RUN.store(frame as u8, Relaxed);
    frame
}
/// What this run of the phase does; None outside of one, or before its first question.
pub fn now() -> Option<Frame> {
    [Frame::Whole, Frame::Look, Frame::Held].into_iter().find(|f| *f as u8 == RUN.load(Relaxed))
}
/// The phase is at its last call, the freeing: what its run did.
pub fn over() -> Option<Frame> {
    let frame = now();
    RUN.store(0, Relaxed);
    frame
}
/// Whether the records are held between looks, during which the update lists no light meshes for the phase.
pub fn rests() -> bool {
    RESTS.load(Relaxed)
}

fn clock() -> f64 {
    static BEGAN: OnceLock<Instant> = OnceLock::new();
    BEGAN.get_or_init(Instant::now).elapsed().as_secs_f64()
}
fn clock_ms() -> u64 {
    (clock() * 1e3) as u64 + 1
}
/// When the card last said that a probe's rays were traced, and that none were (milliseconds; 0: never).
static ASKED_AT: AtomicU64 = AtomicU64::new(0);
static QUIET_AT: AtomicU64 = AtomicU64::new(0);
/// So old a word is none.
const WORD_MS: u64 = 1000;
fn word(now: u64, asked: u64, quiet: u64) -> Option<bool> {
    let last = asked.max(quiet);
    // (Of the same millisecond: asked.)
    (last != 0 && now.saturating_sub(last) < WORD_MS).then_some(asked == last)
}
/// The count of all probes traced for the title's light, back from the card.
pub(crate) fn traced(count: u32) {
    static LAST: AtomicU64 = AtomicU64::new(u64::MAX);
    let last = LAST.swap(u64::from(count), Relaxed);
    (if last == u64::from(count) { &QUIET_AT } else { &ASKED_AT }).store(clock_ms(), Relaxed);
}
/// Whether that count is to be had of every frame: nobody asks, and the first who does is to wake the walk.
pub(crate) fn wants_each() -> bool {
    asked() && QUIET_AT.load(Relaxed) > ASKED_AT.load(Relaxed)
}
/// Whether our tree is whole and nothing waits for it.
static SETTLED: AtomicBool = AtomicBool::new(false);
pub(crate) fn settled(is: bool) {
    SETTLED.store(is, Relaxed);
}

/// The material records of a copy of theirs that a walk wrote and no held frame has said "none" over yet.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Written {
    pub table: usize,
    from: usize,
    to: usize,
}
/// None yet.
pub const NONE: Written = Written { table: 0, from: 0, to: 0 };
/// The title has two or three copies and takes them in turn.
pub type Copies = [Written; 4];
/// So many records are written over in one held frame.
const AT_ONCE: usize = 2048;
/// A walk has written `used` records of the copy at `table`.
pub fn wrote(copies: &mut Copies, table: usize, used: usize) {
    if let Some(c) = copies.iter_mut().find(|c| c.table == table || c.table == 0) {
        *c = Written { table, from: 0, to: used.max(c.to) };
    }
}
/// The records of the copy at `table` to be written over in this held frame, which has written `used` itself.
pub fn stale(copies: &mut Copies, table: usize, used: usize) -> std::ops::Range<usize> {
    let Some(c) = copies.iter_mut().find(|c| c.table == table && table != 0) else { return 0..0 };
    let from = c.from.max(used);
    let to = c.to.min(from + AT_ONCE).max(from);
    c.from = to;
    if to >= c.to {
        c.to = 0;
    }
    from..to
}

/// Since the last window line: runs of each kind; things streamed out that a record may name; material records written over. And the
/// looks by why they came.
static COUNTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
static LOOKS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
pub fn written_over(n: usize) {
    COUNTS[4].fetch_add(n as u64, Relaxed);
}
pub(crate) fn window() {
    if ON.get() != Some(&true) {
        return;
    }
    let [whole, look, held, out, over] = std::array::from_fn(|k| COUNTS[k].swap(0, Relaxed));
    let [begins, streamed, empty, time, way] = std::array::from_fn(|k| LOOKS[k].swap(0, Relaxed));
    tracing::info!(
        "ray-tracing scene's records (LARP_RT_BOOKS_HOLD=1): of {} frames {held} held, {whole} written as before, {look} looks within a rest: {begins} as it began, {time} after {EVERY} s, \
         {way} after {WAY} m, {streamed} for what was streamed out ({out} things in all), {empty} with no records to hold; {over} material records written over",
        whole + look + held
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quiet(at: f64) -> Now {
        Now { at, asked: Some(false), settled: true, camera: [100.0, 0.0, 0.0], empty: false, streamed: false }
    }
    impl Rest {
        fn nth(&mut self, n: &Now) -> Frame {
            self.next(n).0
        }
    }
    /// One that rests since second 5, whose look was then.
    fn resting() -> Rest {
        let mut r = Rest::new();
        let mut frames: Vec<Frame> = (0..=50).map(|k| r.nth(&quiet(f64::from(k) * 0.1))).collect();
        // (The first is a cut from nowhere, so the quiet begins with the second.)
        frames.push(r.nth(&quiet(5.15)));
        assert_eq!(frames.iter().position(|f| *f == Frame::Look), Some(51));
        assert!(frames[..51].iter().all(|f| *f == Frame::Whole));
        r
    }

    #[test]
    fn it_rests_after_five_quiet_seconds_and_looks_every_five() {
        let mut r = resting();
        let frames: Vec<Frame> = (1..=1010).map(|k| r.nth(&quiet(5.15 + f64::from(k) * 0.02))).collect();
        assert_eq!(frames.iter().filter(|f| **f == Frame::Look).count(), 4);
        assert_eq!(frames.iter().filter(|f| **f == Frame::Held).count(), 1006);
        // On the way.
        let mut r = resting();
        let mut looks = 0;
        for k in 1..=100 {
            looks += u32::from(r.nth(&Now { camera: [100.0 + k as f32, 0.0, 0.0], ..quiet(5.15 + f64::from(k) * 0.02) }) == Frame::Look);
        }
        assert_eq!(looks, 2);
    }

    #[test]
    fn whoever_asks_wakes_it_at_once() {
        for woken in [Now { asked: Some(true), ..quiet(5.2) }, Now { asked: None, ..quiet(5.2) }, Now { camera: [200.0, 0.0, 0.0], ..quiet(5.2) }, Now { camera: [f32::NAN; 3], ..quiet(5.2) }] {
            let mut r = resting();
            assert_eq!(r.nth(&quiet(5.17)), Frame::Held);
            assert_eq!(r.nth(&woken), Frame::Whole);
            assert_eq!(r.nth(&Now { camera: woken.camera, ..quiet(5.3) }), Frame::Whole, "and for five seconds");
        }
        // It does not begin while something waits for the tree; it does not end for that.
        let mut r = Rest::new();
        assert!((0..1000).all(|k| r.nth(&Now { settled: false, ..quiet(f64::from(k) * 0.02) }) == Frame::Whole));
        assert_eq!(r.nth(&quiet(20.1)), Frame::Look);
        assert_eq!(r.nth(&Now { settled: false, ..quiet(20.2) }), Frame::Held);
    }

    #[test]
    fn what_streams_out_has_a_look_at_once_and_no_more() {
        let mut r = resting();
        assert_eq!(r.next(&Now { streamed: true, ..quiet(5.2) }), (Frame::Look, Some(Why::Streamed)));
        assert!((1..200).all(|k| r.nth(&quiet(5.2 + f64::from(k) * 0.02)) == Frame::Held));
        assert_eq!(r.next(&Now { empty: true, ..quiet(9.2) }), (Frame::Look, Some(Why::Empty)));
        assert_eq!(r.next(&quiet(14.21)), (Frame::Look, Some(Why::Time)));
        assert_eq!((1..=3).map(|k| r.next(&Now { camera: [100.0 + 15.0 * k as f32, 0.0, 0.0], ..quiet(14.3) }).1).collect::<Vec<_>>(), [None, None, Some(Why::Way)]);
        // In a whole frame it is no matter.
        assert_eq!(Rest::new().nth(&Now { streamed: true, ..quiet(0.0) }), Frame::Whole);
    }

    /// On with the light's set and by itself, off by `0` in either case and without the set.
    #[test]
    fn it_comes_with_the_light_and_goes_by_itself() {
        let of = |own: Option<&str>, set| asked_from(crate::lightset::value("LARP_RT_BOOKS_HOLD", own.map(str::to_owned), set).as_deref());
        assert!(of(None, true) && of(Some("1"), true) && of(Some(" 1 "), false) && of(Some(""), true));
        assert!(!of(Some("0"), true) && !of(None, false) && !of(Some("0"), false) && !of(Some("2"), true));
    }

    #[test]
    fn an_old_word_is_none() {
        assert_eq!(word(5000, 0, 0), None);
        assert_eq!((word(5000, 0, 4990), word(5000, 4990, 4970), word(5000, 4990, 4990)), (Some(false), Some(true), Some(true)));
        assert_eq!(word(5000, 3000, 4000), None);
    }

    /// What a look wrote is written over once in each copy, in parts, and never what the frame itself has.
    #[test]
    fn records_of_a_look_say_none_once() {
        let mut c = Copies::default();
        assert_eq!(stale(&mut c, 8, 3), 0..0);
        wrote(&mut c, 8, 5000);
        wrote(&mut c, 16, 100);
        assert_eq!([stale(&mut c, 8, 3), stale(&mut c, 16, 3), stale(&mut c, 8, 2)], [3..2051, 3..100, 2051..4099]);
        assert_eq!([stale(&mut c, 8, 3), stale(&mut c, 8, 3), stale(&mut c, 16, 3)].map(|r| r.len()), [901, 0, 0]);
        wrote(&mut c, 8, 10);
        assert_eq!(stale(&mut c, 8, 3), 3..10);
        // A walk before all was written over: all of both.
        wrote(&mut c, 8, 5000);
        stale(&mut c, 8, 3);
        wrote(&mut c, 8, 10);
        assert_eq!((0..9).map(|_| stale(&mut c, 8, 3).len()).sum::<usize>(), 4997);
    }
}
