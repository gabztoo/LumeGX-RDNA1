//! The title's own word for a cut, before its light is set up (`LARP_LIGHT_CUT_EARLY=0`: only what the upscaler is told).
//!
//! The upscaler is told of a cut at the END of the cut's frame, so the probes of that frame were lit by what was kept of the view (or
//! the hour) before it, and gave that light on to what is kept by place, where it stood for a second and more. The title asks the
//! same mode bits as its render thread begins the frame, for its own probes and its light cache: the answer is in two bytes of its data
//! ([`now`]) as long as the frame's passes are recorded.
//!
//! - The upscaler's word stays, for what the title tells it alone (its picture is of no use, its light still is). Of a cut the trace was
//!   told of already it is an echo, known by the title's count of its light's frames, and does nothing ([`Word`]).
//! - The clock set on without a cut (hours passed, the picture goes on) resets nothing in the title: a step of the sun's direction from one
//!   of its frames to the next that no frame's time explains ([`STEP`]) is a cut of the light here (`LARP_LIGHT_CUT_SUN=0`: it is not). The
//!   sun's own, not that of the light: at dusk that goes over to the moon.
//! - Every trace of the cut's frame, whichever view is drawn first, does without the picture before it; what is kept is dropped once, by
//!   the first of them ([`Told`]).
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering::{Acquire, Release}};

/// Where the title keeps them (0: not this build): the light's part of the frame ran (else the others are of an older frame), this frame
/// is a cut, and the count of such frames (32 bits, begins again after 32 or 65,536).
static RAN: AtomicUsize = AtomicUsize::new(0);
static CUT: AtomicUsize = AtomicUsize::new(0);
static TURN: AtomicUsize = AtomicUsize::new(0);
/// The sun's direction as the frame's light has it, three floats.
static SUN: AtomicUsize = AtomicUsize::new(0);

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = larp_core::switch::on_or("LARP_LIGHT_CUT_EARLY", true);
        if !on {
            tracing::info!("screen probes: a cut is known by the upscaler's reset alone, a frame late (LARP_LIGHT_CUT_EARLY=0)");
        }
        on
    })
}

/// The addresses of the four in the title's mapped image.
///
/// # Safety
/// Two bytes, an aligned `u32` and three aligned `f32` that can be read for the whole run.
pub(crate) unsafe fn at(ran: usize, cut: usize, turn: usize, sun: usize) {
    SUN.store(sun, Relaxed);
    CUT.store(cut, Relaxed);
    TURN.store(turn, Relaxed);
    // (Last, and with it the others: [`now`] asks for this one first.)
    RAN.store(ran, Release);
}

/// What the title says of the frame being recorded.
#[derive(Clone, Copy)]
pub(crate) struct Frame {
    /// Its count of its light's frames.
    pub(super) turn: u32,
    /// It is a cut by the title's word.
    pub(super) title: bool,
    /// Its clock was set on, by the sun's step (degrees).
    pub(super) sun: bool,
    pub(super) step: f32,
}
impl Frame {
    /// Nothing from before it may light it.
    pub(crate) fn cut(&self) -> bool {
        self.title || self.sun
    }
}

fn by_sun() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = larp_core::switch::on_or("LARP_LIGHT_CUT_SUN", true);
        if !on {
            tracing::info!("screen probes: a clock set on without a cut leaves the light what it keeps (LARP_LIGHT_CUT_SUN=0)");
        }
        on
    })
}

static LAST: Mutex<Sun> = Mutex::new(Sun::NONE);
/// How often the clock was set on, this frame's too: what was lit under another count is of another hour. (A cut alone does not count:
/// the light of a place is still its light.)
pub(crate) fn hours() -> u32 {
    let _ = now();
    LAST.lock().unwrap_or_else(|e| e.into_inner()).hours
}

/// The frame being recorded, the same for whoever asks in it; None where the title's word is not known.
pub(crate) fn now() -> Option<Frame> {
    let ran = RAN.load(Acquire);
    // (The two switches apart: either works without the other.)
    let (early, by_sun) = (on(), by_sun());
    if ran == 0 || !(early || by_sun) {
        return None;
    }
    let at = [ran, CUT.load(Relaxed), TURN.load(Relaxed), SUN.load(Relaxed)];
    let mut sun = LAST.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: `at`'s caller; the title writes them between two frames' recordings.
    unsafe { read(at, early, by_sun.then_some(&mut *sun), crate::frame::current()) }
}
/// As [`now`], of the title's words at `at` ([`at`]'s order); `sun`: the sun's step is asked for.
///
/// # Safety
/// As [`at`].
unsafe fn read(at: [usize; 4], early: bool, sun: Option<&mut Sun>, frame: u64) -> Option<Frame> {
    let [ran, cut, turn, to] = at;
    // SAFETY: the caller's.
    unsafe {
        if (ran as *const u8).read_volatile() == 0 {
            return None;
        }
        let turn = (turn as *const u32).read_volatile();
        let step = sun.map_or(0.0, |s| s.step(turn, frame, (to as *const [f32; 3]).read_volatile()));
        Some(Frame { turn, title: early && (cut as *const u8).read_volatile() != 0, sun: step > STEP, step })
    }
}

/// Presented frames within which the same count is the same frame.
const NEAR: u64 = 8;

/// The least step of the sun's direction, in degrees, that is a set clock. A day of the title's is 48 minutes, an eighth of a degree a
/// second: the longest frame that is not a cut by its length alone (`GAP_CUT`) moves it by 0.06, and this is four seconds of it.
const STEP: f32 = 0.5;

/// The sun's direction a frame ago, and the step to this one's.
struct Sun {
    last: Option<(u32, u64, [f32; 3])>,
    step: f32,
    hours: u32,
}
impl Sun {
    const NONE: Sun = Sun { last: None, step: 0.0, hours: 0 };
    /// The step (degrees) from the title's frame before to this one, the same for whoever asks in it.
    fn step(&mut self, turn: u32, frame: u64, to: [f32; 3]) -> f32 {
        let long = |v: [f32; 3]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
        // (Not written yet.)
        if !(0.5..2.0).contains(&long(to)) {
            return 0.0;
        }
        if self.last.is_some_and(|(t, f, _)| t == turn && frame.wrapping_sub(f) <= NEAR) {
            return self.step;
        }
        // (By the chord: a small angle's cosine is 1 to the last bit.)
        self.step = self.last.map_or(0.0, |(_, _, from)| {
            let (a, b) = (long(from), long(to));
            let chord = long(std::array::from_fn(|k| from[k] / a - to[k] / b));
            (2.0 * (chord * 0.5).min(1.0).asin()).to_degrees()
        });
        self.last = Some((turn, frame, to));
        self.hours += u32::from(self.step > STEP);
        self.step
    }
}

/// What a trace is told of a cut.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Told {
    /// What is kept is dropped here.
    pub(super) drops: bool,
    /// It is of the cut's own frame.
    pub(super) own: bool,
    /// The picture kept is of before the cut: another view's or another hour's. Until one is written after it, however long that takes.
    pub(super) blind: bool,
}

/// What the traces were told, and what the upscaler told that no trace took yet.
pub(super) struct Word {
    early: Option<(u32, u64)>,
    late: bool,
    blind: bool,
    /// Cuts' frames by the title's word or the sun's step, those of them the upscaler was told of too, and the upscaler's alone.
    pub(super) counts: [u32; 3],
}
impl Word {
    pub(super) const NONE: Word = Word { early: None, late: false, blind: false, counts: [0; 3] };
    /// A trace is recorded, with the title's word for its frame, at `at`.
    pub(super) fn trace(&mut self, word: Option<Frame>, at: u64) -> Told {
        // (Taken whatever else says it is one: left standing it would be a cut of the next frame.)
        let late = std::mem::take(&mut self.late);
        let Some(w) = word.filter(Frame::cut) else { return Told { drops: late, own: false, blind: self.blind } };
        let first = !self.same(w.turn, at);
        if first {
            self.counts[0] += 1;
            self.early = Some((w.turn, at));
            self.blind = true;
        }
        Told { drops: late || first, own: true, blind: true }
    }
    /// A picture was kept, of the frame being recorded.
    pub(super) fn sees(&mut self) {
        self.blind = false;
    }
    fn same(&self, turn: u32, frame: u64) -> bool {
        self.early.is_some_and(|(t, f)| t == turn && frame.wrapping_sub(f) <= NEAR)
    }
    /// The upscaler is told of a reset at `at`: whether it is news, for the next trace.
    pub(super) fn picture(&mut self, word: Option<Frame>, at: u64) -> bool {
        let echo = word.is_some_and(|w| self.same(w.turn, at));
        self.counts[if echo { 1 } else { 2 }] += 1;
        self.late |= !echo;
        // (This frame's own picture follows, where one is kept: [`Word::sees`]. Where none is, the one before stays out.)
        self.blind |= !echo;
        static SAID: AtomicU64 = AtomicU64::new(0);
        if SAID.fetch_add(1, Relaxed) < 200 {
            tracing::info!(frame = at, turn = ?word.map(|w| w.turn), title = ?word.map(|w| w.title), echo, "screen probes: the upscaler is told of a reset; an `echo` is of a cut this frame's trace knew of");
        }
        !echo
    }
}
pub(super) static WORD: Mutex<Word> = Mutex::new(Word::NONE);

/// For the title light's line.
pub(super) fn said() -> String {
    let [early, both, late] = WORD.lock().unwrap_or_else(|e| e.into_inner()).counts;
    format!("Frames of a cut by the title's own word or the sun's step: {early}, the upscaler told of {both} of them; told by the upscaler alone: {late}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const NO: Told = Told { drops: false, own: false, blind: false };
    const EARLY: Told = Told { drops: true, own: true, blind: true };
    const AGAIN: Told = Told { drops: false, own: true, blind: true };
    const LATE: Told = Told { drops: true, own: false, blind: false };
    fn of(turn: u32, title: bool) -> Option<Frame> {
        Some(Frame { turn, title, sun: false, step: 0.0 })
    }

    #[test]
    fn a_cut_told_early_is_not_told_again_by_its_echo() {
        let mut w = Word::NONE;
        assert_eq!(w.trace(of(6, false), 99), NO);
        assert_eq!(w.trace(of(7, true), 100), EARLY);
        // (Presented while the frame was recorded.)
        assert!(!w.picture(of(7, true), 101));
        w.sees();
        assert_eq!(w.trace(of(8, false), 101), NO);
        assert_eq!(w.counts, [1, 1, 0]);
    }
    #[test]
    fn two_cuts_one_after_the_other_are_both_told() {
        let mut w = Word::NONE;
        for (turn, frame) in [(7, 100), (8, 101)] {
            assert_eq!(w.trace(of(turn, true), frame), EARLY);
            assert!(!w.picture(of(turn, true), frame));
            w.sees();
        }
        // The upscaler's alone, in the frame after: its picture's, and no echo.
        assert_eq!(w.trace(of(9, false), 102), NO);
        assert!(w.picture(of(9, false), 102));
        w.sees();
        assert_eq!(w.trace(of(10, false), 103), LATE);
        assert_eq!(w.trace(of(11, false), 104), NO);
        assert_eq!(w.counts, [2, 2, 1]);
    }
    /// Another view's trace first: what is kept is dropped once, and neither has the picture before.
    #[test]
    fn every_trace_of_the_cuts_frame_is_told_and_one_drops() {
        let mut w = Word::NONE;
        assert_eq!([w.trace(of(7, true), 100), w.trace(of(7, true), 100), w.trace(of(7, true), 101)], [EARLY, AGAIN, AGAIN]);
        w.sees();
        assert_eq!((w.trace(of(8, false), 101), w.counts), (NO, [1, 0, 0]));
    }
    /// By its turn as well: the upscaler's word of the same frame does not make the next one a cut. (A sign that stays up is one at each of
    /// its frames, as it is to the title.)
    #[test]
    fn a_set_clock_is_told_as_a_cut_is() {
        let mut w = Word::NONE;
        let sun = Some(Frame { turn: 7, title: false, sun: true, step: 15.0 });
        assert_eq!([w.trace(sun, 100), w.trace(sun, 100)], [EARLY, AGAIN]);
        assert!(!w.picture(sun, 100));
        w.sees();
        assert_eq!(w.trace(of(8, false), 101), NO);
        assert_eq!([w.trace(of(9, true), 102), w.trace(of(10, true), 103)], [EARLY, EARLY]);
    }
    /// The upscaler's list recorded before the trace's, and a cut whose frame had no trace.
    #[test]
    fn a_word_that_stands_is_taken_once() {
        let mut w = Word::NONE;
        assert!(w.picture(of(7, true), 100));
        assert_eq!(w.trace(of(7, true), 100), EARLY);
        w.sees();
        assert_eq!(w.trace(of(8, false), 101), NO);
        assert!(w.picture(of(9, true), 102));
        w.sees();
        assert_eq!([w.trace(of(10, false), 103), w.trace(of(11, false), 104)], [LATE, NO]);
    }
    /// No picture was kept in the cut's frame (no colour, no copy of it): the one before it does not come back in the frames after.
    #[test]
    fn the_picture_before_a_cut_does_not_come_back() {
        let mut w = Word::NONE;
        assert_eq!(w.trace(of(7, true), 100), EARLY);
        assert_eq!([w.trace(of(8, false), 101), w.trace(of(9, false), 102)], [Told { blind: true, ..NO }; 2]);
        w.sees();
        assert_eq!(w.trace(of(10, false), 103), NO);
        // Nor after a reset the upscaler alone was told of.
        assert!(w.picture(of(10, false), 103));
        assert_eq!([w.trace(of(11, false), 104), w.trace(of(12, false), 105)], [Told { blind: true, ..LATE }, Told { blind: true, ..NO }]);
        w.sees();
        assert_eq!(w.trace(of(13, false), 106), NO);
    }
    /// The count begins again after 32 frames: the same number then is another frame.
    #[test]
    fn the_same_count_long_after_is_another_frame() {
        let mut w = Word::NONE;
        assert_eq!(w.trace(of(7, true), 100), EARLY);
        assert!(w.picture(of(7, true), 132));
        assert_eq!(w.trace(of(7, true), 132), EARLY);
    }
    /// The bytes as the title has them.
    #[test]
    fn it_reads_the_titles_bytes() {
        let words = std::cell::Cell::new([0u32, 1, 5, 0, 0, 1f32.to_bits()]);
        let mut sun = Sun::NONE;
        let mut seen = |w: [u32; 6], early: bool, by_sun: bool| {
            words.set(w);
            let p = words.as_ptr() as usize;
            // SAFETY: words of ours, alive here.
            unsafe { read([p, p + 4, p + 8, p + 12], early, by_sun.then_some(&mut sun), 100) }.map(|w| (w.turn, w.title, w.cut()))
        };
        let one = 1f32.to_bits();
        assert_eq!(seen([0, 1, 5, 0, 0, one], true, true), None, "an older frame's");
        assert_eq!(seen([1, 1, 5, 0, 0, one], true, true), Some((5, true, true)));
        assert_eq!(seen([1, 0, 6, 0, 0, one], true, true), Some((6, false, false)));
        assert_eq!([(); 2].map(|()| seen([1, 0, 7, one, 0, one], true, true)), [Some((7, false, true)); 2], "the sun 45 degrees on");
        // Either without the other.
        assert_eq!(seen([1, 1, 8, one, 0, 0], false, true), Some((8, false, true)));
        assert_eq!(seen([1, 0, 9, 0, 0, one], true, false), Some((9, false, false)));
        assert_eq!(seen([1, 1, 9, 0, 0, one], true, false), Some((9, true, true)));
    }
    /// The sun `degrees` along a day.
    fn at_degrees(degrees: f32) -> [f32; 3] {
        let (s, c) = degrees.to_radians().sin_cos();
        [c, 0.6 * s, 0.8 * s]
    }
    /// Whole days at 8 and at 60 frames a second and the longest single frames, through dusk and dawn: none is a set clock.
    #[test]
    fn the_suns_own_way_is_no_step() {
        for seconds in [1.0 / 60.0, 1.0 / 8.0, GAP_CUT] {
            let mut sun = Sun::NONE;
            let each = seconds * 360.0 / (48.0 * 60.0);
            for i in 0..(360.0 / each) as u32 {
                let step = sun.step(i & 31, u64::from(i), at_degrees(i as f32 * each));
                assert!(step < STEP / 4.0, "{step} at {i} of {seconds}");
            }
            assert_eq!(sun.hours, 0);
        }
    }
    /// Five minutes of the title's and twelve hours are one, for every trace of the frame and for that frame alone.
    #[test]
    fn a_set_clock_is_one_step() {
        for jump in [1.25f32, 15.0, 180.0] {
            let mut sun = Sun::NONE;
            assert_eq!(sun.step(1, 10, at_degrees(80.0)), 0.0, "the first of all");
            for _ in 0..2 {
                let step = sun.step(2, 11, at_degrees(80.0 + jump));
                assert!(step > STEP && (step - jump).abs() < 0.05, "{step} for {jump}");
            }
            assert!(sun.step(3, 12, at_degrees(80.0 + jump)) < 0.01);
            assert_eq!(sun.hours, 1);
        }
    }
    #[test]
    fn a_sun_not_written_yet_is_none() {
        let mut sun = Sun::NONE;
        assert_eq!([sun.step(1, 1, [0.0; 3]), sun.step(2, 2, [f32::NAN; 3]), sun.step(3, 3, at_degrees(9.0))], [0.0; 3]);
    }
    #[test]
    fn without_the_titles_word_it_is_as_before() {
        let mut w = Word::NONE;
        assert!(w.picture(None, 100));
        w.sees();
        assert_eq!([w.trace(None, 101), w.trace(None, 102)], [LATE, NO]);
        assert_eq!(w.counts, [0, 0, 1]);
    }
}
