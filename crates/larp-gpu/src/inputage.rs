//! How old the input of a frame is when its picture goes out: a line in the log now and then.
//!
//! Players speak of input lag, and no log could say where it comes from. The title reads the pad
//! and turns the view in its game tick (`frame_game_state_ingame_tick_q`); the frame made of that
//! is recorded in the tick after and presented behind it, so a picture's input is two frames old
//! or more. The time of a tick's start goes with its frame to the present and on to the card's
//! end, by the places [`crate::reflex`] carries its frame numbers through:
//!
//! - the update thread starts a tick ([`tick_begins`], behind the driver's low latency sleep) and
//!   flips the frame heaps once its frame is built ([`frame_built`]);
//! - the render thread posts the frame's token item ([`frame_posted`]);
//! - the submit thread takes it at the origin event ([`submit_begins`]), waits for its flip event,
//!   which is where a frame-rate cap sleeps ([`slept`]), and presents ([`presented`]);
//! - the present's own list lands ([`landed`]): the card has the picture.
//!
//! Beside it stands how far into the tick the title first read a pad and first asked for the view
//! ([`read`]), and how long a new pad reading had lain there ([`handed`]). And how old the mouse's
//! motion was when the view took it ([`mouse_taken`]): from Windows' own stamp of each report to the
//! view, its wait in the window's queue included, as the mean of the reports of one turn.
//!
//! It only looks: nothing waits, sleeps or goes to the card for it. A frame costs a few reads of
//! the clock and a short lock on each of the title's three threads. Not in it: the way of a key
//! or a mouse to Windows, and from the card's end to
//! the screen. With frame generation the title's own picture is shown later than its present, and
//! the card's end is not known here.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// Between two lines; with `LARP_STUTTER` each time the frame-rate line comes.
const EVERY: Duration = Duration::from_secs(30);
/// Frames posted and not yet taken by the submit thread, at most, as in [`crate::reflex`].
const POSTED: usize = 4;
/// Presents the card has not finished, at most.
const AIR: usize = 16;
/// An age over this is of a hitch or a load, not of play: counted, and left out.
const MOST_US: u64 = 1_000_000;
/// Times kept for one line (30 s at over 130 frames a second).
const KEPT: usize = 4096;

/// What the title does in a tick, noted when it does it first ([`read`]).
#[derive(Clone, Copy)]
#[repr(usize)]
pub enum Read {
    Pad,
    View,
}

/// What a line is made of, in microseconds.
#[derive(Default)]
struct Window {
    /// From one tick's start to the next one's.
    frame: Vec<u32>,
    to_present: Vec<u32>,
    asleep: Vec<u32>,
    to_card: Vec<u32>,
    reads: [Vec<u32>; 2],
    waited: Vec<u32>,
    /// The mouse's motion as the view took it, and how many of these turns came after one without.
    mouse: Vec<u32>,
    uneven: u32,
    left_out: u32,
}

/// The view's turns without motion of the mouse since the last one with some; 2 for more.
struct Without(AtomicU8);

impl Without {
    const fn new() -> Self {
        Without(AtomicU8::new(2))
    }

    /// The view takes a turn, with motion or without: whether it has some and one turn, no more,
    /// went without before it.
    fn turn(&self, motion: bool) -> bool {
        let next = |n: u8| Some(if motion { 0 } else { (n + 1).min(2) });
        let before = self.0.fetch_update(Relaxed, Relaxed, next).unwrap_or_else(|n| n);
        motion && before == 1
    }
}

/// Where each frame's tick start is on its way. 0: none (a frame no tick built).
#[derive(Default)]
struct Age {
    last_tick: u64,
    tick: u64,
    built: u64,
    posted: VecDeque<u64>,
    /// The frame the submit thread is in, and what it slept for its flip event.
    current: u64,
    slept: u64,
    /// Presents by the submission they went in, oldest first.
    air: VecDeque<(u64, u64)>,
    window: Window,
}

fn keep(times: &mut Vec<u32>, us: u64) {
    if times.len() < KEPT {
        times.push(us as u32);
    }
}

impl Age {
    fn tick_begins(&mut self, now: u64) {
        let frame = now.saturating_sub(self.last_tick);
        if self.last_tick != 0 && frame <= MOST_US {
            keep(&mut self.window.frame, frame);
        }
        (self.last_tick, self.tick) = (now, now);
    }

    /// A tick's first flip; a frame still there was never begun by the render thread.
    fn frame_built(&mut self) {
        let tick = std::mem::take(&mut self.tick);
        if tick != 0 {
            self.built = tick;
        }
    }

    /// `token`: 0 for a new frame. One that has a token is shown again, with no origin event.
    fn frame_posted(&mut self, token: u64) {
        let built = std::mem::take(&mut self.built);
        if token == 0 {
            self.posted.push_back(built);
            while self.posted.len() > POSTED {
                self.posted.pop_front();
            }
        }
    }

    fn submit_begins(&mut self) {
        self.current = self.posted.pop_front().unwrap_or(0);
        self.slept = 0;
    }

    /// The frame's tick start, for its way to the card's end; 0 if it has none.
    fn presented(&mut self, now: u64) -> u64 {
        let (tick, slept) = (std::mem::take(&mut self.current), std::mem::take(&mut self.slept));
        if tick == 0 {
            return 0;
        }
        let age = now.saturating_sub(tick);
        if age > MOST_US {
            self.window.left_out += 1;
            return 0;
        }
        keep(&mut self.window.to_present, age);
        keep(&mut self.window.asleep, slept);
        tick
    }

    fn flies(&mut self, tick: u64, flown: u64) {
        self.air.push_back((flown, tick));
        while self.air.len() > AIR {
            self.air.pop_front();
        }
    }

    fn landed(&mut self, last: u64, now: u64) {
        while let Some(&(flown, tick)) = self.air.front()
            && flown <= last
        {
            self.air.pop_front();
            let age = now.saturating_sub(tick);
            if age <= MOST_US {
                keep(&mut self.window.to_card, age);
            }
        }
    }
}

static AGE: Mutex<Option<Age>> = Mutex::new(None);
/// The start of the tick the update thread is in, 0 outside one; and per [`Read`] the tick it was
/// noted in last.
static TICK: AtomicU64 = AtomicU64::new(0);
static NOTED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// The present under way: its frame's tick start.
static PRESENTING: AtomicU64 = AtomicU64::new(0);
/// Per pad the last reading handed out.
static HANDED: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

static WITHOUT: Without = Without::new();
/// The mouse is read as it comes, on a thread of its own, not once a frame.
static AS_IT_COMES: AtomicBool = AtomicBool::new(false);
/// The ticks begun so far.
static TICKS: AtomicU32 = AtomicU32::new(0);

fn age() -> MutexGuard<'static, Option<Age>> {
    AGE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Microseconds since the first look, never 0.
pub(crate) fn now() -> u64 {
    static FIRST: OnceLock<Instant> = OnceLock::new();
    FIRST.get_or_init(Instant::now).elapsed().as_micros() as u64 + 1
}

/// The update thread starts a game tick; what the driver slept before it is behind it.
pub fn tick_begins() {
    let now = now();
    TICK.store(now, Relaxed);
    TICKS.fetch_add(1, Relaxed);
    age().get_or_insert_with(Age::default).tick_begins(now);
}

/// The start of the tick the update thread is in, 0 outside one; and of the frame's at the present under way, 0: none is
/// known. For [`crate::latecam`].
pub(crate) fn tick() -> u64 {
    TICK.load(Relaxed)
}
pub(crate) fn presenting() -> u64 {
    PRESENTING.load(Relaxed)
}

/// That tick has returned.
pub fn tick_ends() {
    TICK.store(0, Relaxed);
}

/// How long ago the tick began that the update thread is in (µs); none outside one.
pub fn into_tick() -> Option<u64> {
    let tick = TICK.load(Relaxed);
    (tick != 0).then(|| now().saturating_sub(tick))
}

/// The update thread flips the frame heaps.
pub fn frame_built() {
    if let Some(age) = age().as_mut() {
        age.frame_built();
    }
}

/// The render thread posts a frame's token item.
pub fn frame_posted(token: u64) {
    if let Some(age) = age().as_mut() {
        age.frame_posted(token);
    }
}

/// The submit thread is at a frame's origin event.
pub fn submit_begins() {
    if let Some(age) = age().as_mut() {
        age.submit_begins();
    }
}

/// The submit thread slept `us` for another frame event than the origin.
pub(crate) fn slept(us: u64) {
    if us != 0
        && let Some(age) = age().as_mut()
    {
        age.slept += us;
    }
}

/// The title presents, and the layer is about to.
pub(crate) fn presented() {
    let tick = age().as_mut().map_or(0, |age| age.presented(now()));
    PRESENTING.store(tick, Relaxed);
}

/// As [`presented`], on Vulkan: how long ago the frame's tick began (µs), 0 where it is not known.
pub fn age_presented() -> u64 {
    let now = now();
    let tick = age().as_mut().map_or(0, |age| age.presented(now));
    if tick == 0 { 0 } else { now.saturating_sub(tick) }
}

/// The present's own list went to the card as submission `flown`.
pub(crate) fn flies(flown: u64) {
    let tick = PRESENTING.swap(0, Relaxed);
    if tick != 0
        && flown != 0
        && let Some(age) = age().as_mut()
    {
        age.flies(tick, flown);
        // (It may have landed by now, and then nobody comes for it before the next one lands.)
        age.landed(crate::host::finished(), now());
    }
}

/// The card is done with the submissions up to `last`.
pub(crate) fn landed(last: u64) {
    if let Some(age) = age().as_mut() {
        age.landed(last, now());
    }
}

/// The title reads a pad, or asks for the view: from any thread, as often as it likes.
pub fn read(what: Read) {
    let tick = TICK.load(Relaxed);
    let noted = &NOTED[what as usize];
    if tick == 0 || noted.load(Relaxed) == tick || noted.swap(tick, Relaxed) == tick {
        return;
    }
    let into = now().saturating_sub(tick);
    if let Some(age) = age().as_mut() {
        keep(&mut age.window.reads[what as usize], into);
    }
}

/// In a tick the title was given reading `sequence` of pad `slot`, made `old_us` ago. Counted the
/// first time: after that the pad has only not changed.
pub fn handed(slot: usize, sequence: u64, old_us: u64) {
    let Some(last) = HANDED.get(slot) else { return };
    if TICK.load(Relaxed) == 0 || last.load(Relaxed) == sequence || last.swap(sequence, Relaxed) == sequence {
        return;
    }
    if old_us <= MOST_US
        && let Some(age) = age().as_mut()
    {
        keep(&mut age.window.waited, old_us);
    }
}

/// The title's game ticks begun so far, 0 where none is seen.
pub fn ticks() -> u32 {
    TICKS.load(Relaxed)
}

/// The mouse's reports are taken as they come (or, as without this, once a frame).
pub fn mouse_as_it_comes(on: bool) {
    AS_IT_COMES.store(on, Relaxed);
}

/// When motion of the mouse for the view came to Windows, which had lain in the window's queue for
/// `waited_us`; none where that is of a hitch. Who keeps the motion keeps this with it.
pub fn mouse_came(waited_us: u64) -> Option<u64> {
    (waited_us <= MOST_US).then(|| now().saturating_sub(waited_us))
}

/// The view took the mouse's motion for one turn; `mean`: how old its reports were on average at the
/// time given, none without motion.
pub fn mouse_taken(mean: impl FnOnce(u64) -> Option<u64>) {
    let old = mean(now());
    let uneven = WITHOUT.turn(old.is_some());
    if let Some(old) = old.filter(|old| *old <= MOST_US)
        && let Some(age) = age().as_mut()
    {
        keep(&mut age.window.mouse, old);
        age.window.uneven += u32::from(uneven);
    }
}

/// The motion there is goes to nobody's view.
pub fn mouse_dropped() {
    WITHOUT.0.store(2, Relaxed);
}

/// The value at `share` of `times`, in ms.
fn at(times: &mut [u32], share: f64) -> Option<f64> {
    times.sort_unstable();
    let last = times.len().checked_sub(1)?;
    Some(f64::from(times[(last as f64 * share).round() as usize]) / 1e3)
}

/// The line's text; none with under 30 frames.
fn text(window: &mut Window, cap: u32, generation: &str) -> Option<String> {
    let frames = window.to_present.len();
    if frames < 30 {
        return None;
    }
    let said = |times: &mut [u32]| match (at(times, 0.5), at(times, 0.95)) {
        (Some(half), Some(most)) => format!("{half:.1} ms (95th percentile {most:.1})"),
        _ => "not known".to_owned(),
    };
    let to_present = said(&mut window.to_present);
    let asleep = said(&mut window.asleep);
    let to_card = said(&mut window.to_card);
    let waited = said(&mut window.waited);
    let frame = said(&mut window.frame);
    let [pad, view] = window.reads.each_mut().map(|times| said(times));
    let turns = window.mouse.len();
    let mouse = if turns == 0 {
        String::new()
    } else {
        let taken = if AS_IT_COMES.load(Relaxed) { "as it comes" } else { "once a frame" };
        let mean = window.mouse.iter().map(|us| f64::from(*us)).sum::<f64>() / turns as f64 / 1e3;
        format!(
            "; the mouse, read {taken}: its motion was {} old when the view took it, {mean:.1} on average, over {turns} turns, \
             {} of them right after one that found none",
            said(&mut window.mouse),
            window.uneven
        )
    };
    let cap = if cap == 0 { "cap not known".to_owned() } else { format!("cap {cap}") };
    Some(format!(
        "input age over {frames} frames, {cap}, {generation}: from the start of the game's tick to its present {to_present}, \
         asleep before that present {asleep}; to the card's end of the picture {to_card}; a frame {frame}; into the \
         tick the game first reads a pad after {pad} and first asks for the view after {view}; a new pad reading had \
         waited {waited}; {} frames over a second left out{mouse}",
        window.left_out
    ))
}

/// With the frame-rate line, every 5 s: the line when it is time for one.
pub fn line() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
        let since = *last.get_or_insert_with(Instant::now);
        if since.elapsed() < EVERY && !crate::stutter::rows() {
            return;
        }
        *last = Some(Instant::now());
    }
    // (Sorted with the lock let go.)
    let Some(mut window) = age().as_mut().map(|age| std::mem::take(&mut age.window)) else { return };
    let generation = match (crate::xefg::status(), crate::dlssfg::generated_each()) {
        (Some((_, shown)), _) => format!("frame generation XeSS {shown}x"),
        (None, 0) => "frame generation off".to_owned(),
        (None, _) => format!("frame generation {}", crate::dlssfg::times()),
    };
    if let Some(text) = text(&mut window, crate::frame::cap(), &generation) {
        tracing::info!("{text}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frames as the title makes them: each tick's frame is posted in the tick after and presented
    /// at that one's end.
    fn played(frames: u64, ms: u64, sleep: u64) -> Age {
        let mut age = Age::default();
        for k in 1..=frames {
            let start = k * ms * 1000;
            age.tick_begins(start);
            if k > 1 {
                age.frame_posted(0);
                age.submit_begins();
                age.slept += sleep;
                let tick = age.presented(start + (ms - 1) * 1000);
                assert_eq!(tick, start - ms * 1000, "the frame of the tick before");
                age.flies(tick, k);
            }
            age.landed(k - 1, start + ms * 500);
            age.frame_built();
        }
        age
    }

    #[test]
    fn a_ticks_start_goes_with_its_own_frame_to_the_present_and_the_cards_end() {
        let age = played(50, 30, 7000);
        let w = &age.window;
        assert_eq!(w.to_present, vec![59_000; 49]);
        assert_eq!(w.asleep, vec![7000; 49]);
        assert_eq!(w.to_card, vec![75_000; 48], "landed half a tick after the present's own");
        assert_eq!(w.frame, vec![30_000; 49]);
    }

    #[test]
    fn a_tick_without_a_frame_and_a_frame_without_a_tick_have_no_age() {
        let mut age = Age::default();
        // (The loading screen's: posted with nothing built.)
        age.frame_posted(0);
        age.submit_begins();
        assert_eq!(age.presented(5), 0);
        // A tick that builds none, then one that does.
        age.tick_begins(1000);
        age.tick_begins(2000);
        age.frame_built();
        age.frame_built();
        age.frame_posted(0);
        // Shown again with its token: no origin event comes.
        age.frame_posted(9);
        age.submit_begins();
        assert_eq!(age.presented(9000), 2000);
        assert_eq!(age.presented(9500), 0, "a second present is nobody's");
        assert_eq!(age.window.to_present, [7000]);
    }

    #[test]
    fn a_hitch_is_left_out_and_counted_and_nothing_grows_without_end() {
        let mut age = Age::default();
        age.tick_begins(1000);
        age.frame_built();
        age.frame_posted(0);
        age.submit_begins();
        assert_eq!(age.presented(3_000_000), 0);
        assert_eq!((age.window.left_out, age.window.to_present.len()), (1, 0));
        for k in 0..100 {
            age.frame_posted(0);
            age.flies(1, k);
        }
        assert_eq!((age.posted.len(), age.air.len()), (POSTED, AIR));
        let mut times = Vec::new();
        (0..KEPT as u64 + 10).for_each(|us| keep(&mut times, us));
        assert_eq!(times.len(), KEPT);
    }

    #[test]
    fn the_line_says_what_it_has_and_what_it_has_not() {
        let mut few = played(20, 30, 0).window;
        assert_eq!(text(&mut few, 60, "frame generation off"), None);
        let mut window = played(60, 33, 20_000).window;
        window.to_card.clear();
        window.reads[Read::Pad as usize] = vec![1500; 59];
        let said = text(&mut window, 30, "frame generation 2x").unwrap();
        assert!(said.starts_with("input age over 59 frames, cap 30, frame generation 2x: "), "{said}");
        assert!(said.contains("to its present 65.0 ms (95th percentile 65.0), asleep before that present 20.0 ms"), "{said}");
        assert!(said.contains("the card's end of the picture not known"), "{said}");
        assert!(said.ends_with("0 frames over a second left out"), "no mouse, no word of it: {said}");
        window.mouse = vec![30_000, 10_000, 32_000];
        window.uneven = 1;
        let with = text(&mut window, 30, "frame generation 2x").unwrap();
        assert!(with.starts_with(&said), "{with}");
        assert!(with.ends_with("the mouse, read once a frame: its motion was 30.0 ms (95th percentile 32.0) old when the view took it, 24.0 on average, over 3 turns, 1 of them right after one that found none"), "{with}");
        assert!(said.contains("reads a pad after 1.5 ms") && said.contains("the view after not known"), "{said}");
    }

    /// A mouse of 1,000 reports a second and a view that asks every 33 ms: emptied once a frame, at
    /// a moment of its own, or as it comes. The first shifts by a few ms each frame and passes the view.
    #[test]
    fn motion_read_as_it_comes_is_younger_and_no_turn_goes_without() {
        let play = |emptied: &dyn Fn(u64) -> bool| {
            let (without, mut queue, mut ages, mut uneven) = (Without::new(), Vec::new(), Vec::new(), 0);
            let (mut reports, mut came) = (0, 0);
            for ms in 1..6000u64 {
                queue.push(ms * 1000);
                if emptied(ms) {
                    reports += queue.len() as u64;
                    came += queue.drain(..).sum::<u64>();
                }
                if ms % 33 == 14 {
                    uneven += u32::from(without.turn(reports != 0));
                    if reports != 0 {
                        ages.push(ms * 1000 - came / reports);
                    }
                    (reports, came) = (0, 0);
                }
            }
            (ages.iter().sum::<u64>() / ages.len() as u64, uneven)
        };
        // The render thread's frame ends somewhere about the view's ask, now before it, now after.
        let once = play(&|ms| ms % 33 == if (ms / 33) % 4 < 2 { 10 } else { 18 });
        let comes = play(&|_| true);
        assert!(comes.0 < 17_000 && comes.1 == 0, "{comes:?}");
        assert!(once.0 > comes.0 + 5_000 && once.1 > 20, "{once:?}");
    }

    #[test]
    fn a_turn_without_motion_counts_only_between_two_with_some() {
        let without = Without::new();
        let turns = |moved: &[bool]| moved.iter().map(|m| without.turn(*m)).collect::<Vec<_>>();
        assert_eq!(turns(&[true, true, false, true]), [false, false, false, true]);
        // At rest for longer: a hand that began to move.
        assert_eq!(turns(&[false, false, true]), [false; 3]);
    }
}
