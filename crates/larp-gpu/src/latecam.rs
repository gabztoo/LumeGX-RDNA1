//! MVFG's pictures from where the mouse has the camera by now ("Camera reprojection" in the `F10` menu, off by default).
//!
//! The title turns its camera in a game tick, and that tick's picture goes out two or more frames later
//! ([`crate::inputage`]); frame generation holds it for longer still. What the mouse did meanwhile is known: the layer
//! itself hands its motion to the title's camera, as radians (`mousehook` in larp-hle). So MVFG, which puts every texel
//! where a camera has it, by its depth, and fills what comes into view from two frames, is given the camera turned on
//! by that much. Nothing is estimated from pictures, and there is no pass over the finished one.
//!
//! - [`moved`], [`looked`]: the mouse moved, and the title took its motion for the camera in the tick under way;
//! - [`Follow::present`]: at a present, how far the mouse is ahead of the camera at every moment between the frame before
//!   and this one ([`Lead`]). The camera then goes exactly as the mouse went, on an even clock ([`Clock`]), whatever the
//!   title's frames took;
//! - [`turn`]: the matrix from the camera to the one turned on, about what the camera goes round ([`Around`]).
//!
//! The lead counts only while the title's camera does what the mouse says, a frame or two late or not: not in a menu, a
//! cutscene, or where it can look no farther up. It comes and goes over some frames. A pad's stick is not looked at.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

type M4 = [[f64; 4]; 4];

/// Ticks remembered. A frame is presented a few after its own.
const TICKS: usize = 16;
/// Frames over which the camera is held against the mouse, and how many it may be behind it.
const LOOKS_BACK: usize = 10;
const LATEST: usize = 2;
/// The mouse's motion remembered, microseconds.
const REMEMBERED: u64 = 600_000;

/// What the player asked for (`camera_reprojection` in the settings): 0 off, 1 to 3 how far.
static ASKED: AtomicU32 = AtomicU32::new(0);
/// How far a picture is turned on, for each of these, before the mouse's newest motion is held back a little; degrees. Half
/// as far again it ends. What a turn uncovers at the picture's edges, and is spread over there, goes by this.
const FAR: [f64; 4] = [0.0, 2.0, 3.5, 6.0];

/// Turns it on, how far, or off, also while the title runs.
pub fn ask(level: u32) {
    let level = level.min(3);
    if ASKED.swap(level, Relaxed) != level {
        tracing::info!("MVFG: its pictures are turned on with the mouse's newest motion: {}", ["off", "on, low", "on, medium", "on, high"][level as usize]);
    }
}

/// Whether the player asked for it.
pub fn wanted() -> bool {
    ASKED.load(Relaxed) != 0
}

/// How far, as said at [`FAR`], in radians (`LARP_CAMERA_REPROJECTION_MOST`, in degrees, wins over the setting).
fn most() -> f64 {
    static MOST: OnceLock<Option<f64>> = OnceLock::new();
    let asked = MOST.get_or_init(|| {
        let asked = std::env::var("LARP_CAMERA_REPROJECTION_MOST").ok().and_then(|v| v.trim().parse::<f64>().ok());
        asked.filter(|v| v.is_finite()).map(|v| v.clamp(0.5, 15.0))
    });
    asked.unwrap_or(FAR[(ASKED.load(Relaxed) as usize).clamp(1, 3)]).to_radians()
}

/// The camera's turn by the mouse up to a tick: about the world's upright (to the left) and up, radians.
#[derive(Clone, Copy)]
struct Tick {
    start: u64,
    /// When the title took the mouse's motion in it.
    taken: u64,
    block: usize,
    given: [f64; 2],
}

#[derive(Default)]
struct Given {
    ticks: VecDeque<Tick>,
    all: [f64; 2],
    /// Radians for each count of the mouse, as last used.
    each: [f64; 2],
}

impl Given {
    /// In the tick begun at `start` the camera of `block` was turned by `by`. The title has two cameras that may ask in
    /// one tick, for the same motion: the first one counts.
    fn looked(&mut self, [start, taken]: [u64; 2], block: usize, by: [f64; 2], each: Option<[f64; 2]>) {
        if let Some(each) = each {
            self.each = each;
        }
        match self.ticks.back_mut() {
            Some(last) if last.start == start && last.block != block => {}
            Some(last) if last.start == start => {
                self.all = [0, 1].map(|i| self.all[i] + by[i]);
                (last.given, last.taken) = (self.all, taken);
            }
            _ => {
                self.all = [0, 1].map(|i| self.all[i] + by[i]);
                self.ticks.push_back(Tick { start, taken, block, given: self.all });
                while self.ticks.len() > TICKS {
                    self.ticks.pop_front();
                }
            }
        }
    }

    /// What the camera had been given by the end of the tick begun at `start`, and when, if it was asked for in it.
    fn by(&self, start: u64) -> Option<([f64; 2], u64)> {
        self.ticks.iter().rev().find(|t| t.start == start).map(|t| (t.given, t.taken))
    }
}

static GIVEN: Mutex<Option<Given>> = Mutex::new(None);
/// Reads the mouse's counts not yet given to the title; none while the mouse does not turn the title's camera.
static WAITING: OnceLock<fn() -> Option<(i32, i32)>> = OnceLock::new();

/// The mouse's motion lately: when, and its counts.
static MOVED: Mutex<VecDeque<(u64, i32, i32)>> = Mutex::new(VecDeque::new());

/// All the mouse's counts so far.
static COUNTS: [AtomicI64; 2] = [const { AtomicI64::new(0) }; 2];

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// For the performance panel: how old the mouse's motion is at a frame's present in the title's own camera and in the one
/// turned on, and how far apart they look.
#[derive(Clone, Copy)]
pub(crate) struct Ages {
    pub(crate) own: f64,
    pub(crate) on: f64,
    pub(crate) degrees: f64,
}

static AGES: Mutex<Option<(u64, Ages)>> = Mutex::new(None);

/// [`Ages`] in milliseconds, in the mean; none while no frame is turned on.
pub(crate) fn ages() -> Option<Ages> {
    let (at, ages) = (*held(&AGES))?;
    (wanted() && crate::inputage::now().saturating_sub(at) < 1_000_000).then_some(ages)
}

/// The mouse moved by so many counts, as the title's camera will be given them.
pub fn moved(dx: i32, dy: i32) {
    if !wanted() {
        return;
    }
    COUNTS[0].fetch_add(dx.into(), Relaxed);
    COUNTS[1].fetch_add(dy.into(), Relaxed);
    let now = crate::inputage::now();
    let mut all = held(&MOVED);
    while all.front().is_some_and(|m| m.0 + REMEMBERED < now) || all.len() >= 8192 {
        all.pop_front();
    }
    all.push_back((now, dx, dy));
}

/// Sets what reads the mouse's counts that no camera has been given yet: `None` where the title's camera is not the mouse's
/// to turn (a cutscene's or a script's, a menu, the weapon wheel).
pub fn set_waiting(read: fn() -> Option<(i32, i32)>) {
    let _ = WAITING.set(read);
}

/// The title's look `block` was turned by `by` for the mouse (nothing, if it did not move); `each`: radians a count.
pub fn looked(block: usize, by: [f32; 2], each: Option<[f32; 2]>) {
    if !wanted() {
        return;
    }
    let start = crate::inputage::tick();
    if start != 0 {
        held(&GIVEN).get_or_insert_default().looked([start, crate::inputage::now()], block, by.map(f64::from), each.map(|e| e.map(f64::from)));
    }
}

/// The mouse at a present, as angles of the title's camera.
struct Mouse {
    /// The time now, microseconds; and when the frame's tick took its motion (0: not known). That is some 20 ms into the
    /// tick, by which time the title has done other things in it.
    now: u64,
    taken: u64,
    /// Whether the title's camera is the mouse's to turn.
    free: bool,
    /// What the camera had been given in that tick, if it asked.
    given: Option<[f64; 2]>,
    /// All there is by now, and what came lately: when, and by how much.
    all: [f64; 2],
    lately: Vec<(u64, [f64; 2])>,
}

impl Mouse {
    fn read() -> Mouse {
        let waiting = WAITING.get().map_or(Some((0, 0)), |read| read());
        let (dx, dy) = waiting.unwrap_or((0, 0));
        if waiting.is_none() {
            // (What it does now no camera is ever given.)
            held(&MOVED).clear();
        }
        let given = held(&GIVEN);
        let tick = crate::inputage::presenting();
        let (by, all, each) = given.as_ref().map_or((None, [0.0; 2], [0.0; 2]), |g| (if tick == 0 { None } else { g.by(tick) }, g.all, g.each));
        drop(given);
        Mouse {
            now: crate::inputage::now(),
            taken: by.map_or(0, |b| b.1),
            free: waiting.is_some(),
            given: by.map(|b| b.0),
            all: [all[0] + f64::from(dx) * each[0], all[1] + f64::from(dy) * each[1]],
            lately: held(&MOVED).iter().map(|&(at, dx, dy)| (at, [f64::from(dx) * each[0], f64::from(dy) * each[1]])).collect(),
        }
    }

    /// Where it was at a time not long ago. The mouse tells its motion some hundred times a second, now four times to a
    /// picture and now five: a motion told counts as one gone evenly since the one before.
    fn told(&self, time: f64) -> [f64; 2] {
        const LONGEST: f64 = 12_000.0;
        let mut all = self.all;
        for (i, &(at, by)) in self.lately.iter().enumerate().rev() {
            let at = at as f64;
            if at <= time {
                break;
            }
            let from = i.checked_sub(1).map_or(0.0, |i| self.lately[i].0 as f64).max(at - LONGEST);
            let left = if at > from { ((at - time) / (at - from)).min(1.0) } else { 1.0 };
            all = [all[0] - by[0] * left, all[1] - by[1] * left];
        }
        all
    }

    /// The same, the mean over some milliseconds about it: a hand is not as rough as a mouse's counts.
    fn at(&self, time: f64) -> [f64; 2] {
        const ABOUT: f64 = 8_000.0;
        let about = ABOUT.min((self.now as f64 - time).max(0.0));
        let sum = (-2..=2).map(|k| self.told(time + f64::from(k) * 0.5 * about)).fold([0.0; 2], |a, b| [a[0] + b[0], a[1] + b[1]]);
        sum.map(|v| v / 5.0)
    }
}

/// The time up to which the mouse's motion is shown: it goes on by just the time a frame's pictures are shown for, so that a
/// turn looks as the hand made it.
///
/// It is not the newest motion, as far as the limit lets it. At 15 frames a second the title's camera is a seventh of a
/// second behind the mouse: a turn of 20 degrees a second was at the limit, where the pictures' camera went ahead, stood,
/// and went on with the title's own; people felt sick of it. So it is ahead of the title's camera by a time that hardly
/// changes, one that keeps the fastest turns of the last while within the limit.
#[derive(Default)]
struct Clock {
    /// Up to when it was shown; 0: not yet.
    at: f64,
    /// When the ticks of the title's frames take the mouse's motion, at even steps.
    tick: f64,
    /// From then to the frame's present, in the mean.
    behind: f64,
    /// Ahead of the title's camera by so much.
    ahead: f64,
    /// The fastest turn of the last while, radians a second.
    fastest: f64,
}

/// What a frame is, for [`Clock::next`]; microseconds and radians.
struct Step {
    now: f64,
    /// When its tick took the mouse's motion, if that is known.
    tick: Option<f64>,
    /// How long its pictures are shown for.
    long: f64,
    /// How many frames the title's camera is behind what it was given.
    late: f64,
    /// How far the camera went in it, and whether the mouse stands.
    went: f64,
    stands: bool,
    most: f64,
}

impl Clock {
    /// From and to when the mouse's motion is shown up to this frame.
    fn next(&mut self, s: Step) -> [f64; 2] {
        const SLOWEST: f64 = 1.05;
        const FASTEST: f64 = 12.0;
        // A sharp turn holds it back for some seconds, not for half a minute.
        const LASTS: f64 = 3e6;
        let tick = s.tick.unwrap_or(s.now - self.behind);
        let anew = self.at == 0.0 || (tick - self.tick - s.long).abs() > 250_000.0;
        if anew {
            self.tick = tick;
            self.behind = s.now - tick;
            self.fastest = self.fastest.max(2.6);
        } else {
            let next = self.tick + s.long;
            // (While the mouse stands nobody sees it put right.)
            let off = tick - next;
            self.tick = next + if s.stands { 0.4 * off } else { (0.1 * off).clamp(-0.06 * s.long, 0.06 * s.long) };
            self.behind += (s.now - tick - self.behind) / 16.0;
        }
        self.fastest = (self.fastest * (-s.long / LASTS).exp()).max(s.went / (s.long / 1e6)).clamp(SLOWEST, FASTEST);
        // (The least limit is for a calm picture, a little ahead. The larger ones are for a quick camera.)
        let longest = 30_000.0 + 15_000.0 * (s.most.to_degrees() - 2.0).max(0.0);
        let share = 0.7 + 0.3 * ((s.most.to_degrees() - 2.0) / 4.0).clamp(0.0, 1.0);
        let ahead = (share * s.most / self.fastest * 1e6).min(longest).min((self.behind - 10_000.0).max(0.0));
        let by = if anew || s.stands { ahead - self.ahead } else { (ahead - self.ahead).clamp(-0.08 * s.long, 0.05 * s.long) };
        self.ahead += by;
        let to = (self.tick - s.late * s.long + self.ahead).min(s.now);
        let from = if anew || s.stands { to - s.long } else { self.at.min(to) };
        self.at = to;
        [from, to]
    }
}

/// Where on the way between two frames a picture's camera stands that would stand at `t`, the camera having turned by `turn`
/// between them and the picture being `wide` (radians), round something `far` metres before it. What lay behind that, the
/// player, in one frame is past the other's side after a wide turn: neither shows it, and stripes and blocks came instead,
/// a strip as wide as the player looks. From two metres and more that is little, and the turn stays even up to six tenths of
/// the picture a frame; over a shoulder it is a quarter of the picture, from a third on. Past that the pictures stand
/// nearer to the later frame, the nearer the wider the turn. (All of them close to it from a third on, as it was, the
/// camera stood for a frame and leapt, stood and leapt: at fifteen frames a second worse than the strip.)
pub(crate) fn nearer(t: f64, turn: f64, wide: f64, far: f64) -> f64 {
    let turn = turn / wide.max(1e-6);
    let between = |a: f64, b: f64, from: f64, to: f64| a + (b - a) * ((turn - from) / (to - from)).clamp(0.0, 1.0);
    // How far from the later frame the first of them may stand, in widths of the picture.
    let even = 0.35 + 0.25 * ((far - 1.4) / 0.6).clamp(0.0, 1.0);
    let most = if turn <= even { turn } else if turn <= even + 0.3 { between(even, 0.2, even, even + 0.3) } else { between(0.2, 0.0, even + 0.3, even + 0.45) };
    if most >= turn { t } else { 1.0 - (1.0 - t) * most / turn }
}

/// How far the mouse is ahead of the camera on the way from one frame to the next.
pub(crate) struct Lead {
    mouse: Mouse,
    when: [f64; 2],
    given: [[f64; 2]; 2],
    trust: [[f64; 2]; 2],
    /// The title's camera at both: to the left (the way round it went on) and up.
    angles: [[f64; 2]; 2],
    /// The camera's angle up at the later frame.
    up: f64,
    /// The most it is turned on by, at both.
    most: [f64; 2],
    /// The mouse's counts by then, and radians for each.
    counts: [i64; 2],
    each: [f64; 2],
}

/// What a picture lacks of the mouse's motion, for [`crate::smallturns`].
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Lacks {
    /// What it lacked of the motion there was as it was made, and how far each angle follows the mouse.
    by: [f64; 2],
    trust: [f64; 2],
    counts: [i64; 2],
    each: [f64; 2],
    /// Where it looks, up.
    up: f64,
}

impl Lacks {
    /// By how much it is to be turned on to look where the mouse has the camera now, radians; nothing where the camera is not
    /// the mouse's to turn.
    pub(crate) fn now(&self) -> [f64; 2] {
        if WAITING.get().is_some_and(|read| read().is_none()) {
            return [0.0; 2];
        }
        self.by_counts([0, 1].map(|i| COUNTS[i].load(Relaxed)))
    }

    fn by_counts(&self, counts: [i64; 2]) -> [f64; 2] {
        let by = [0, 1].map(|i| (self.by[i] + (counts[i] - self.counts[i]) as f64 * self.each[i]) * self.trust[i]);
        [by[0], by[1].clamp((-1.4 - self.up).min(0.0), (1.4 - self.up).max(0.0))]
    }
}

impl Lead {
    /// Whether the camera is the mouse's to turn.
    pub(crate) fn free(&self) -> bool {
        self.mouse.free
    }

    /// Where the camera looks at `t` of the way, turned on by `lead`.
    pub(crate) fn look(&self, t: f64, lead: [f64; 2]) -> [f64; 2] {
        [0, 1].map(|i| self.angles[0][i] + (self.angles[1][i] - self.angles[0][i]) * t + lead[i])
    }

    /// What the picture at `t` of the way, turned on by `lead`, lacks of the mouse's motion.
    pub(crate) fn lacks(&self, t: f64, lead: [f64; 2]) -> Lacks {
        let mix = |a: f64, b: f64| a + (b - a) * t;
        let trust = [0, 1].map(|i| mix(self.trust[0][i], self.trust[1][i]));
        // (What is shown of a camera that does not follow is its own: there is nothing to put right by the part not trusted.)
        let by = [0, 1].map(|i| self.mouse.all[i] - mix(self.given[0][i], self.given[1][i]) - lead[i] / trust[i].max(0.2));
        Lacks { by, trust, counts: self.counts, each: self.each, up: self.look(t, lead)[1] }
    }

    /// At `t` of the way, to the left and up, radians.
    pub(crate) fn at(&self, t: f64) -> [f64; 2] {
        let mix = |a: f64, b: f64| a + (b - a) * t;
        let mouse = self.mouse.at(mix(self.when[0], self.when[1]));
        let lead = [0, 1].map(|i| (mouse[i] - mix(self.given[0][i], self.given[1][i])) * mix(self.trust[0][i], self.trust[1][i]));
        // (Softly: at a hard end the camera would stand and start again.)
        let (far, free) = (lead[0].hypot(lead[1]), mix(self.most[0], self.most[1]));
        let by = if far > free { (free + 0.5 * free * ((far - free) / (0.5 * free)).tanh()) / far } else { 1.0 };
        // (Not over the top or under the bottom.)
        [lead[0] * by, (lead[1] * by).clamp((-1.4 - self.up).min(0.0), (1.4 - self.up).max(0.0))]
    }
}

/// Holds the title's camera against the mouse, frame by frame.
#[derive(Default)]
pub(crate) struct Follow {
    /// The camera's angles (the way round it went on, not the nearest) and what it had been given, of the last frames.
    frames: VecDeque<([f64; 2], [f64; 2])>,
    /// Frames since the title last asked for its camera's turn.
    unasked: u32,
    /// How many frames the camera is behind what it was given: the likeliest, and as gone to by now.
    late: [f64; 2],
    /// How far each angle is taken to follow the mouse, 0 to 1.
    trust: [f64; 2],
    /// For how many frames each has stood, or gone another way, while the mouse turned it.
    stands: [u32; 2],
    /// Of the last frame: what the camera had been given that shows in it.
    shows: Option<[f64; 2]>,
    clock: Clock,
    /// The most it was turned on by at the last frame.
    most: Option<f64>,
    /// Frames for which its pictures go on being made as turned on, after the last that was: what they are spread by at
    /// their edges ends slowly.
    pub(crate) after: u32,
    pub(crate) around: Around,
    said: Said,
}

/// The shortest way from one angle to another.
fn between(from: f64, to: f64) -> f64 {
    let d = (to - from).rem_euclid(std::f64::consts::TAU);
    if d > std::f64::consts::PI { d - std::f64::consts::TAU } else { d }
}

impl Follow {
    /// The next frame follows on none (a cut, a frame that is shown as it is).
    pub(crate) fn broken(&mut self) {
        self.frames.clear();
        self.shows = None;
        self.trust = [0.0; 2];
        self.stands = [0; 2];
        self.around.last = None;
    }

    /// The frame at the present now: its camera's rows to the world (right, up, back, place). `long`: how long its pictures
    /// are shown for.
    pub(crate) fn present(&mut self, to_world: &M4, long: Duration) -> Lead {
        let mouse = Mouse::read();
        let counts = [0, 1].map(|i| COUNTS[i].load(Relaxed));
        let each = held(&GIVEN).as_ref().map_or([0.0; 2], |g| g.each);
        let lead = Lead { counts, each, ..self.frame(to_world, mouse, long.as_secs_f64() * 1e6, most()) };
        self.said.keep(lead.at(1.0), self.trust, self.late[1], self.around.by);
        self.tell(&lead, long.as_secs_f64() * 1e3);
        lead
    }

    /// How old the mouse's motion is at the present now, milliseconds: in the title's camera, and in the one turned on.
    fn aged(&self, long: f64) -> [f64; 2] {
        // (While it is not the mouse's to turn, or stands against it, the pictures show the title's own.)
        let trust = self.trust[0].max(self.trust[1]);
        let late = self.late[1] * long;
        let own = self.clock.behind / 1e3 + late;
        [own, own - trust * ((self.clock.at - self.clock.tick) / 1e3 + late).max(0.0)]
    }

    fn tell(&self, lead: &Lead, long: f64) {
        let ([own, on], by) = (self.aged(long), lead.at(1.0));
        let now = Ages { own, on, degrees: by[0].hypot(by[1]).to_degrees() };
        let mut ages = held(&AGES);
        let mean = ages.filter(|a| lead.mouse.now.saturating_sub(a.0) < 1_000_000).map_or(now, |(_, a)| Ages {
            own: a.own + (now.own - a.own) * 0.15,
            on: a.on + (now.on - a.on) * 0.15,
            degrees: a.degrees + (now.degrees - a.degrees) * 0.3,
        });
        *ages = Some((lead.mouse.now, mean));
    }

    /// What had been given `late` frames before the frame `n` of those kept.
    fn given(&self, n: usize, late: f64) -> [f64; 2] {
        let at = (n as f64 - late).max(0.0);
        let (i, part) = (at as usize, at.fract());
        let (a, b) = (self.frames[i].1, self.frames[(i + 1).min(self.frames.len() - 1)].1);
        [0, 1].map(|k| a[k] + (b[k] - a[k]) * part)
    }

    /// How far the camera went from what it was given `late` frames before, at most, over the frames kept; how far the
    /// mouse went; and in how many of them it did.
    fn off(&self, axis: usize, late: f64) -> (f64, f64, u32) {
        let first = LATEST.min(self.frames.len() - 1);
        let (mut off, mut went, mut n) = ([0.0f64; 2], 0.0, 0);
        for k in first + 1..self.frames.len() {
            let gone = self.frames[k].0[axis] - self.frames[first].0[axis];
            let told = self.given(k, late)[axis] - self.given(first, late)[axis];
            off = [off[0].min(gone - told), off[1].max(gone - told)];
            let by = (self.given(k, late)[axis] - self.given(k - 1, late)[axis]).abs();
            went += by;
            n += u32::from(by > 0.001);
        }
        (off[1] - off[0], went, n)
    }

    fn frame(&mut self, to_world: &M4, mouse: Mouse, long: f64, most: f64) -> Lead {
        let ahead = [0, 1, 2].map(|i| -to_world[2][i]);
        let angles = [ahead[1].atan2(ahead[0]), ahead[2].clamp(-1.0, 1.0).asin()];
        self.around.frame(to_world);
        let last = self.frames.back().copied();
        let angles = last.map_or(angles, |(was, _)| [0, 1].map(|i| was[i] + between(was[i], angles[i])));
        // (What it was given in the frames that were not known lies between; of a camera that is late its turns did not say.)
        let missed = self.unasked as usize;
        if let (Some(now), true) = (mouse.given, missed > 0 && self.late[0] > 0.0 && self.frames.len() > missed) {
            let from = self.frames.len() - 1 - missed;
            let was = self.frames[from].1;
            for k in 1..=missed {
                self.frames[from + k].1 = [0, 1].map(|i| was[i] + (now[i] - was[i]) * k as f64 / (missed + 1) as f64);
            }
        }
        self.unasked = if mouse.given.is_some() { 0 } else { self.unasked + 1 };
        // (Not known for a frame: the camera's own turn says it as well.)
        let given = mouse.given.unwrap_or_else(|| last.map_or(mouse.all, |(was, given)| [0, 1].map(|i| given[i] + angles[i] - was[i])));
        self.frames.push_back((angles, given));
        while self.frames.len() > LOOKS_BACK + LATEST + 1 {
            self.frames.pop_front();
        }
        // How many frames the camera is behind: where another number says its way far better.
        let sum = |late: f64| (0..2).map(|i| self.off(i, late)).fold((0.0, 0.0, 0), |a, b| (a.0 + b.0, a.1 + b.1, a.2.max(b.2)));
        let (off, went, n) = sum(self.late[0]);
        if went > 0.02 && n >= 3 {
            let of = (0..=2 * LATEST).map(|k| k as f64 / 2.0).map(|late| (sum(late).0, late));
            let best = of.min_by(|a, b| a.0.total_cmp(&b.0)).unwrap_or((off, self.late[0]));
            if best.0 < 0.7 * off - 0.002 {
                self.late[0] = best.1;
            }
        }
        self.late[1] += (self.late[0] - self.late[1]).clamp(-0.2, 0.2);
        let trusted = self.trust;
        for i in 0..2 {
            let (off, went, n) = self.off(i, self.late[0]);
            // A camera the title holds still is let go of at once, not when it was held for most of the frames kept.
            let newest = self.frames.len() - 1;
            if newest > LATEST && self.unasked == 0 && missed == 0 {
                let told = self.given(newest, self.late[0])[i] - self.given(newest - 1, self.late[0])[i];
                let gone = self.frames[newest].0[i] - self.frames[newest - 1].0[i];
                if told.abs() > 0.004 {
                    self.stands[i] = if gone * told.signum() < 0.25 * told.abs() { self.stands[i] + 1 } else { 0 };
                }
            }
            if !mouse.free || self.stands[i] > 0 {
                let by = if mouse.free && self.stands[i] == 1 { 0.25 } else { 0.5 };
                self.trust[i] = (self.trust[i] - by).max(0.0);
                continue;
            }
            let wanted = if self.unasked > 3 {
                0.0
            } else if went > 0.01 && n >= 3 {
                1.0 - (((off - 0.003).max(0.0) / went - 0.35) / 0.35).clamp(0.0, 1.0)
            } else {
                self.trust[i]
            };
            self.trust[i] += (wanted - self.trust[i]).clamp(-0.2, 0.2);
        }
        let shows = self.given(self.frames.len() - 1, self.late[1]);
        let shown = self.shows.replace(shows).unwrap_or(shows);
        let went = (shows[0] - shown[0]).hypot(shows[1] - shown[1]);
        let when = self.clock.next(Step {
            now: mouse.now as f64,
            tick: (mouse.taken != 0).then_some(mouse.taken as f64),
            long,
            late: self.late[1],
            went,
            stands: went < 2e-4 && (mouse.all[0] - shows[0]).hypot(mouse.all[1] - shows[1]) < 2e-4,
            most,
        });
        // (More of a fast turn: as much as it goes in some 20 ms. The title's frames are not even to that, and a camera held to
        // less would start and stand with them.)
        // But little more: with no end to it a sharp turn was turned on by 70 degrees, and its picture was all made up.
        let most = most + (0.02 * went / (long / 1e6)).min(1.5f64.to_radians());
        // And hardly at all where a frame turns far: a few milliseconds sooner are not seen there, and what comes into view past
        // the last frame beside the player neither frame has. It was the road mirrored, a V as wide as this.
        let most = most * (1.0 - 0.7 * ((went.to_degrees() - 12.0) / 18.0).clamp(0.0, 1.0));
        let most = [self.most.replace(most).unwrap_or(most), most];
        Lead { mouse, when, given: [shown, shows], trust: [trusted, self.trust], angles: [last.map_or(angles, |l| l.0), angles], up: angles[1], most, counts: [0; 2], each: [0.0; 2] }
    }
}

/// Where before the camera (to its right, up, and back) lies what it goes round, a player or their car: turned on, it goes
/// round that too. From how its place went with its turn, over many frames; what it went besides (a walk, a drive) counts as
/// one way for all of them.
#[derive(Default)]
pub(crate) struct Around {
    last: Option<M4>,
    /// Weighted sums over the frames: of ones, of the axes' turns, of its ways, of the products of turns and of both.
    n: f64,
    turns: [[f64; 3]; 3],
    ways: [f64; 3],
    both: [[f64; 3]; 3],
    with: [f64; 3],
    by: [f64; 3],
}

impl Around {
    fn frame(&mut self, now: &M4) {
        let Some(was) = self.last.replace(*now) else { return };
        // Its place is what it goes round, less that seen from it: a place that goes on its own, less `by` along its axes.
        let turn = [0, 1, 2].map(|k| [0, 1, 2].map(|i| was[k][i] - now[k][i]));
        let way = [0, 1, 2].map(|i| now[3][i] - was[3][i]);
        let much = turn.as_flattened().iter().map(|v| v * v).sum::<f64>();
        if much > 0.5 || way.iter().map(|v| v * v).sum::<f64>() > 25.0 {
            return;
        }
        const KEPT: f64 = 0.94;
        self.n = self.n * KEPT + 1.0;
        for i in 0..3 {
            self.ways[i] = self.ways[i] * KEPT + way[i];
            for k in 0..3 {
                self.turns[k][i] = self.turns[k][i] * KEPT + turn[k][i];
            }
        }
        for k in 0..3 {
            self.with[k] = self.with[k] * KEPT + (0..3).map(|i| turn[k][i] * way[i]).sum::<f64>();
            for l in 0..3 {
                self.both[k][l] = self.both[k][l] * KEPT + (0..3).map(|i| turn[k][i] * turn[l][i]).sum::<f64>();
            }
        }
        if much < 2.5e-5 || self.n < 4.0 {
            return;
        }
        // Least squares about the means, held to what was found before as far as the turns say little.
        let mean = |a: &[f64; 3], b: &[f64; 3]| (0..3).map(|i| a[i] * b[i]).sum::<f64>() / self.n;
        const HOLD: f64 = 0.002;
        let mut m = [0, 1, 2].map(|k| {
            let row = [0, 1, 2].map(|l| self.both[k][l] - mean(&self.turns[k], &self.turns[l]) + if k == l { HOLD } else { 0.0 });
            [row[0], row[1], row[2], self.with[k] - mean(&self.turns[k], &self.ways) + HOLD * self.by[k]]
        });
        for c in 0..3 {
            for r in 0..3 {
                if r != c {
                    let f = m[r][c] / m[c][c];
                    m[r] = [0, 1, 2, 3].map(|k| m[r][k] - f * m[c][k]);
                }
            }
        }
        let found = [0, 1, 2].map(|k| m[k][3] / m[k][k]);
        if found.iter().all(|v| v.is_finite()) {
            let wanted = [found[0].clamp(-2.0, 2.0), found[1].clamp(-2.0, 2.0), found[2].clamp(-15.0, 0.0)];
            self.by = [0, 1, 2].map(|k| self.by[k] + (wanted[k] - self.by[k]) * 0.2);
        }
    }

    /// Metres to its right, up and back.
    pub(crate) fn place(&self) -> [f64; 3] {
        self.by
    }
}

fn mul(a: &M4, b: &M4) -> M4 {
    [0, 1, 2, 3].map(|r| [0, 1, 2, 3].map(|c| (0..4).map(|k| a[r][k] * b[k][c]).sum()))
}

/// `v` turned by `angle` about the unit vector `about`.
fn turned(v: [f64; 3], about: [f64; 3], angle: f64) -> [f64; 3] {
    let (s, c) = angle.sin_cos();
    let along = (0..3).map(|i| v[i] * about[i]).sum::<f64>() * (1.0 - c);
    let cross = [about[1] * v[2] - about[2] * v[1], about[2] * v[0] - about[0] * v[2], about[0] * v[1] - about[1] * v[0]];
    [0, 1, 2].map(|i| v[i] * c + cross[i] * s + about[i] * along)
}

/// From the clip space of a camera to that of the same turned on by `lead` (to the left about the world's upright, and
/// up) round what is at `around` in its space; for row vectors. `upright`: the world's, in that camera's space (which looks
/// along its negative third axis). `to_clip`, `from_clip`: its projection, and back.
pub(crate) fn turn(lead: [f64; 2], upright: [f64; 3], around: [f64; 3], to_clip: &M4, from_clip: &M4) -> M4 {
    let long = upright.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-9);
    let upright = upright.map(|v| v / long);
    let axis = |v: [f64; 3]| turned(turned(v, [1.0, 0.0, 0.0], lead[1]), upright, lead[0]);
    let axes = [axis([1.0, 0.0, 0.0]), axis([0.0, 1.0, 0.0]), axis([0.0, 0.0, 1.0])];
    let at = [0, 1, 2].map(|i| around[i] - (0..3).map(|k| around[k] * axes[k][i]).sum::<f64>());
    let mut m = [[0.0; 4]; 4];
    for (c, axis) in axes.iter().enumerate() {
        for r in 0..3 {
            m[r][c] = axis[r];
        }
        m[3][c] = -(0..3).map(|k| at[k] * axis[k]).sum::<f64>();
    }
    m[3][3] = 1.0;
    mul(&mul(from_clip, &m), to_clip)
}

/// A line in the log now and then.
#[derive(Default)]
struct Said {
    at: Option<std::time::Instant>,
    frames: u32,
    led: u32,
    sum: f64,
    most: f64,
}

impl Said {
    fn keep(&mut self, lead: [f64; 2], trust: [f64; 2], late: f64, around: [f64; 3]) {
        let far = lead[0].hypot(lead[1]).to_degrees();
        self.frames += 1;
        if far > 0.01 {
            self.led += 1;
            self.sum += far;
            self.most = self.most.max(far);
        }
        if self.at.get_or_insert_with(std::time::Instant::now).elapsed().as_secs() < 15 {
            return;
        }
        crate::smallturns::say();
        if self.led != 0 {
            tracing::info!(
                "MVFG: turned on with the mouse in {} of {} frames, by {:.2} degrees in the mean and {:.2} at most; the camera follows the mouse {:.0}% across and {:.0}% up, {late:.1} frames late, round something {:.1} m before it, {:.1} to its right and {:.1} up",
                self.led,
                self.frames,
                self.sum / f64::from(self.led),
                self.most,
                trust[0] * 100.0,
                trust[1] * 100.0,
                -around[2],
                around[0],
                around[1],
            );
        }
        *self = Said { at: Some(std::time::Instant::now()), ..Said::default() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A camera's rows to the world: `left` about the upright from x, `up`, `distance` behind `player`.
    fn camera(left: f64, up: f64, player: [f64; 3], distance: f64) -> M4 {
        let ahead = [left.cos() * up.cos(), left.sin() * up.cos(), up.sin()];
        let right = [left.sin(), -left.cos(), 0.0];
        let over = [right[1] * ahead[2] - right[2] * ahead[1], right[2] * ahead[0] - right[0] * ahead[2], right[0] * ahead[1] - right[1] * ahead[0]];
        let row = |v: [f64; 3], w: f64| [v[0], v[1], v[2], w];
        [row(right, 0.0), row(over, 0.0), row(ahead.map(|v| -v), 0.0), row([0, 1, 2].map(|i| player[i] - distance * ahead[i]), 1.0)]
    }
    fn back(m: &M4) -> M4 {
        let dot = |i: usize| (0..3).map(|k| m[3][k] * m[i][k]).sum::<f64>();
        [0, 1, 2, 3].map(|r| if r < 3 { [m[0][r], m[1][r], m[2][r], 0.0] } else { [-dot(0), -dot(1), -dot(2), 1.0] })
    }
    const TO_CLIP: M4 = [[0.9, 0.0, 0.0, 0.0], [0.0, 1.6, 0.0, 0.0], [0.0, 0.0, 0.0001, -1.0], [0.0, 0.0, 0.1, 0.0]];
    const FROM_CLIP: M4 = [[1.0 / 0.9, 0.0, 0.0, 0.0], [0.0, 1.0 / 1.6, 0.0, 0.0], [0.0, 0.0, 0.0, 10.0], [0.0, 0.0, -1.0, 0.001]];

    /// The matrix is that to the camera which the title itself would have made for the same motion.
    #[test]
    fn the_turn_is_the_titles_own() {
        for (left, up, distance) in [(0.05, 0.0, 0.0), (0.0, 0.04, 3.0), (-0.05, 0.03, 3.5), (0.08, -0.05, 6.0)] {
            for pitch in [0.0, -0.5, 0.6] {
                let (now, then) = (camera(0.7, pitch, [10.0, -4.0, 2.0], distance), camera(0.7 + left, pitch + up, [10.0, -4.0, 2.0], distance));
                let want = mul(&mul(&mul(&FROM_CLIP, &now), &back(&then)), &TO_CLIP);
                let got = turn([left, up], [now[0][2], now[1][2], now[2][2]], [0.0, 0.0, -distance], &TO_CLIP, &FROM_CLIP);
                for (a, b) in want.as_flattened().iter().zip(got.as_flattened()) {
                    assert!((a - b).abs() < 1e-9, "{left} {up} {pitch}: {want:?} {got:?}");
                }
            }
        }
    }

    /// Plays a title whose camera takes the mouse 30 ms into a tick and shows `late` frames after that, its ticks uneven,
    /// each frame presented some 100 ms after its tick. `way`: the mouse by the time in ms. The views shown, ten to a
    /// frame, as angles across; and the title's own at each frame.
    fn played(way: impl Fn(f64) -> [f64; 2], late: usize, most: f64, unknown: impl Fn(usize) -> bool) -> (Follow, Vec<[f64; 2]>, Vec<[f64; 2]>) {
        let mut follow = Follow::default();
        let (mut at, mut ticks) = (1000.0, Vec::new());
        let (mut views, mut own) = (Vec::new(), Vec::new());
        for n in 0..160usize {
            ticks.push((at, way(at + 30.0)));
            at += [46.0, 57.0, 44.0, 52.0, 63.0, 41.0, 50.0][n * 5 % 7];
            let now = ticks[n].0 + [96.0, 104.0, 93.0, 99.0][n * 3 % 4];
            let shown = ticks[n.saturating_sub(late)].1;
            let lately = (0..600).map(|k| (((now as u64 - 600 + k) * 1000), [0, 1].map(|i| way((now as u64 - 600 + k) as f64)[i] - way((now as u64 - 601 + k) as f64)[i])));
            let mouse = Mouse {
                now: (now * 1000.0) as u64,
                taken: if unknown(n) { 0 } else { ((ticks[n].0 + 30.0) * 1000.0) as u64 },
                free: true,
                given: (!unknown(n)).then_some(ticks[n].1),
                all: way(now.floor() - 1.0),
                lately: lately.collect(),
            };
            let was = own.last().copied().unwrap_or(shown);
            let lead = follow.frame(&camera(shown[0], shown[1], [at * 0.002, 0.0, 0.0], 3.2), mouse, 50_430.0, most);
            for k in 1..=10 {
                let t = f64::from(k) / 10.0;
                let l = lead.at(t);
                views.push([0, 1].map(|i| was[i] + (shown[i] - was[i]) * t + l[i]));
            }
            own.push(shown);
        }
        (follow, views, own)
    }

    /// The panel's difference is by how much time the pictures' camera is ahead of the title's in a turn.
    #[test]
    fn the_ages_differ_by_what_the_camera_is_ahead() {
        for (late, most) in [(0, 2.0f64), (1, 2.0), (0, 6.0)] {
            // 30 degrees a second.
            let speed = 30f64.to_radians() / 1e3;
            let (follow, views, own) = played(|t| [speed * t, 0.0], late, most.to_radians(), |_| false);
            let ahead = (views.last().unwrap()[0] - own.last().unwrap()[0]) / speed;
            let [was, on] = follow.aged(50.43);
            println!("late {late}, {most} degrees: {was:.0} ms and {on:.0} ms, ahead by {ahead:.0} ms");
            // (The ticks of the test's title are uneven by some 10 ms.)
            assert!((was - on - ahead).abs() < 15.0, "{late} {most}: {was} {on} {ahead}");
        }
    }

    /// However fast the mouse goes, the pictures are not turned on by more than the title's frames can fill.
    #[test]
    fn a_very_sharp_turn_is_not_turned_on_far() {
        for (most, end) in [(2.0f64, 5.3), (3.5, 7.6), (6.0, 11.3)] {
            // 180 degrees in an eighth of a second, there and back.
            let way = |ms: f64| { let x = (ms - 3000.0) / 125.0; [std::f64::consts::PI * if (x / 8.0) as i64 % 2 == 0 { (x % 8.0).clamp(0.0, 1.0) } else { 1.0 - (x % 8.0).clamp(0.0, 1.0) }, 0.0] };
            let mut follow = Follow::default();
            let mut far = 0.0f64;
            for n in 0..200 {
                let tick = 1000.0 + f64::from(n) * 60.0 + [6.0, -19.0, 13.0, -4.0, 18.0][n as usize % 5];
                let now = tick + 80.0;
                let lately = (0..300).map(|k| now.floor() - 599.0 + 2.0 * f64::from(k)).map(|at| ((at * 1000.0) as u64, [way(at)[0] - way(at - 2.0)[0], 0.0])).collect();
                let mouse = Mouse { now: (now * 1000.0) as u64, taken: (tick * 1000.0) as u64, free: true, given: Some(way(tick)), all: way(now.floor() - 1.0), lately };
                let lead = follow.frame(&camera(way(tick)[0], 0.0, [0.0; 3], 3.0), mouse, 60_000.0, most.to_radians());
                far = (0..=4).map(|k| lead.at(f64::from(k) / 4.0)[0].abs()).fold(far, f64::max);
            }
            assert!(far.to_degrees() < end, "{most}: {}", far.to_degrees());
        }
    }

    #[test]
    fn pictures_of_a_wide_turn_stand_by_the_later_frame() {
        let wide = 80f64.to_radians();
        // Even up to 48 degrees, over a shoulder up to 28.
        for (turn, far) in [(47.0f64, 2.3), (27.0, 1.3), (27.0, 0.0)] {
            assert_eq!([0.0, 0.3, 0.5, 1.0].map(|t| nearer(t, turn.to_radians(), wide, far)), [0.0, 0.3, 0.5, 1.0]);
        }
        // Of wider ones within so many degrees of it; the last is that frame itself.
        for (turn, far, most) in [(72.1f64, 2.3, 16.1), (140.0, 2.3, 0.0), (52.1, 1.3, 16.1), (77.0, 1.3, 0.0)] {
            let off = |t: f64| (1.0 - nearer(t, turn.to_radians(), wide, far)) * turn;
            assert!(off(0.0) <= most + 1e-9 && off(0.5) <= off(0.0) && off(1.0) == 0.0, "{turn}: {}", off(0.0));
        }
        // And from an even turn into that there is no leap: a little wider a turn, a little nearer.
        for k in 0..200 {
            let at = |k: i32| nearer(0.25, f64::from(k).to_radians(), wide, 2.3);
            assert!(at(k + 1) >= at(k) - 1e-9 && at(k + 1) - at(k) < 0.13, "{k}");
        }
    }

    /// A picture turned on by what it lacks looks just where the mouse has the camera, whatever it was turned on by before;
    /// and one of a camera that does not follow is not turned.
    #[test]
    fn what_a_picture_lacks_brings_it_to_the_mouse() {
        const EACH: f64 = 0.0005;
        let way = |ms: f64| 0.2 * (ms / 90.0).sin();
        for follows in [true, false] {
            let (mut follow, mut was) = (Follow::default(), 0.0);
            for n in 0..60 {
                let tick = 1000.0 + f64::from(n) * 55.0 + [6.0, -9.0, 3.0, -4.0, 8.0][n as usize % 5];
                let now = tick + 70.0;
                let lately = (0..300).map(|k| now - 598.0 + 2.0 * f64::from(k)).map(|at| ((at * 1000.0) as u64, [way(at) - way(at - 2.0), 0.0])).collect();
                let mouse = Mouse { now: (now * 1000.0) as u64, taken: (tick * 1000.0) as u64, free: true, given: Some([way(tick), 0.0]), all: [way(now), 0.0], lately };
                let own = if follows { way(tick) } else { 0.3 };
                let lead = Lead { counts: [40, 7], each: [EACH; 2], ..follow.frame(&camera(own, 0.0, [0.0; 3], 3.0), mouse, 55_000.0, 2f64.to_radians()) };
                for t in [0.2, 0.6, 1.0] {
                    let by = lead.at(t);
                    // The mouse went on by 30 counts until the picture was shown.
                    let more = lead.lacks(t, by).by_counts([70, 7])[0];
                    let look = was + (own - was) * t + by[0] + more;
                    if n > 20 && follows {
                        assert!((look - way(now) - 30.0 * EACH).abs() < 1e-6, "{n} {t}: {look} {}", way(now));
                    } else if n > 20 {
                        assert!((look - 0.3).abs() < 1e-6, "{n} {t}: {look}");
                    }
                }
                was = own;
            }
        }
    }

    fn evenness(views: &[[f64; 2]]) -> f64 {
        let steps: Vec<f64> = views.windows(2).map(|v| v[1][0] - v[0][0]).collect();
        let mean = steps.iter().sum::<f64>() / steps.len() as f64;
        (steps.iter().map(|s| (s - mean).powi(2)).sum::<f64>() / steps.len() as f64).sqrt() / mean.abs()
    }

    /// In an even turn of the mouse the views go on evenly, though the title's frames do not, and whether its camera is
    /// late or not; also where the tick of some frames is not known.
    #[test]
    fn an_even_turn_is_shown_evenly() {
        for late in [0, 1, 2] {
            for lost in [false, true] {
                let (follow, views, own) = played(|ms| [ms * 0.0006, ms * 0.00005], late, 0.2, |n| lost && n % 9 == 4);
                assert_eq!(follow.late[0], late as f64);
                assert!(follow.trust == [1.0; 2], "{late}: {:?}", follow.trust);
                let (got, title) = (evenness(&views[600..]), evenness(&own.iter().skip(60).copied().collect::<Vec<_>>()));
                assert!(got < 0.1 && got < 0.7 * title, "{late} {lost}: {got} {title}");
            }
        }
    }

    /// The camera starts at once with the mouse and ends with it: it does not stand in between, or go back. (Its limit is
    /// far less than the mouse is ahead here.)
    #[test]
    fn a_fast_turn_does_not_stand_and_start() {
        let way = |ms: f64| [((ms - 4000.0) / 400.0).clamp(0.0, 1.0) * 1.0 + ((ms - 1500.0) / 300.0).clamp(0.0, 1.0) * 0.3 + ((ms - 2500.0) / 300.0).clamp(0.0, 1.0) * -0.3, 0.0];
        for late in [0, 1] {
            let (_, views, _) = played(way, late, 5.0f64.to_radians(), |_| false);
            let first = views.iter().rposition(|v| v[0] < 0.02).unwrap();
            let last = views.iter().position(|v| v[0] > 0.97).unwrap();
            let steps: Vec<f64> = views[first + 5..last].windows(6).map(|v| v[5][0] - v[0][0]).collect();
            let least = steps.iter().copied().fold(f64::MAX, f64::min);
            assert!(least > 0.015, "{late}: {least} {steps:.3?}");
            assert!(views.iter().all(|v| v[0] < 1.01), "it goes too far");
        }
    }

    /// At 15 frames a second, presented 25 and 100 ms after one another, the camera a seventh of a second behind the mouse: a
    /// turn far too fast for the limit goes on evenly, and hardly ahead of the title's.
    #[test]
    fn a_fast_turn_at_a_low_rate_goes_on_evenly() {
        const LONG: f64 = 62.0;
        let way = |ms: f64| ((ms - 3000.0) * 0.0021).max(0.0);
        let (mut follow, mut was, mut views, mut leads) = (Follow::default(), 0.0, Vec::new(), Vec::new());
        for n in 0..80 {
            let tick = 1000.0 + f64::from(n) * LONG + [6.0, -9.0, 3.0, -4.0, 8.0][n as usize % 5];
            let now = tick + 143.0 + if n % 2 == 0 { 18.0 } else { -18.0 };
            let lately = (0..300).map(|k| now.floor() - 599.0 + 2.0 * f64::from(k)).map(|at| ((at * 1000.0) as u64, [way(at) - way(at - 2.0), 0.0])).collect();
            let mouse = Mouse { now: (now * 1000.0) as u64, taken: (tick * 1000.0) as u64, free: true, given: Some([way(tick), 0.0]), all: [way(now.floor() - 1.0), 0.0], lately };
            let lead = follow.frame(&camera(way(tick), 0.0, [0.0; 3], 3.0), mouse, LONG * 1000.0, 2f64.to_radians());
            for t in [0.25, 0.5, 0.75, 1.0] {
                let by = lead.at(t)[0];
                views.push(was + (way(tick) - was) * t + by);
                leads.push(by.abs());
            }
            was = way(tick);
        }
        let steps: Vec<f64> = views[200..].windows(2).map(|v| (v[1] - v[0]) / (0.0021 * LONG / 4.0)).collect();
        assert!(steps.iter().all(|s| (0.75..1.25).contains(s)), "{steps:.2?}");
        assert!(leads[200..].iter().sum::<f64>() / 120.0 < 1.5f64.to_radians());
    }

    /// No lead where the camera does not do what the mouse says; and a frame that is not known does not undo it.
    #[test]
    fn a_camera_that_does_not_follow_has_no_lead() {
        let mut follow = Follow::default();
        let mouse = |n: f64, given: bool| Mouse { now: 5_000_000 + (n * 50_000.0) as u64, taken: 0, free: true, given: given.then_some([n * 0.03; 2]), all: [n * 0.03 + 0.02; 2], lately: vec![] };
        for n in 0..40 {
            follow.frame(&camera(f64::from(n) * 0.03, 1.2, [0.0; 3], 3.0), mouse(f64::from(n), true), 50_000.0, 0.1);
        }
        assert_eq!(follow.trust, [1.0, 0.0]);
        for n in 40..43 {
            assert!(follow.frame(&camera(f64::from(n) * 0.03, 1.2, [0.0; 3], 3.0), mouse(f64::from(n), false), 50_000.0, 0.1).at(1.0)[0] > 0.01);
        }
        for n in 43..53 {
            follow.frame(&camera(f64::from(n) * 0.03, 1.2, [0.0; 3], 3.0), mouse(f64::from(n), false), 50_000.0, 0.1);
        }
        assert_eq!(follow.trust, [0.0; 2]);
    }

    /// A camera the title takes over, or holds still while the mouse goes on, is let go of within a few frames; and it is
    /// taken up again when it follows.
    #[test]
    fn a_camera_held_still_is_let_go_of_soon() {
        for told in [false, true] {
            let mut follow = Follow::default();
            let (mut view, mut led) = (0.0, Vec::new());
            for n in 0..80 {
                let stands = (30..50).contains(&n);
                view += if stands { 0.0 } else { 0.03 };
                let n = f64::from(n);
                let mouse = Mouse { now: 5_000_000 + (n * 50_000.0) as u64, taken: 0, free: !(told && stands), given: Some([n * 0.03, 0.0]), all: [n * 0.03 + 0.04, 0.0], lately: vec![] };
                led.push(follow.frame(&camera(view, 0.0, [0.0; 3], 3.0), mouse, 50_000.0, 0.1).at(1.0)[0]);
            }
            assert!(led[29] > 0.03, "{led:.3?}");
            let last = if told { 31 } else { 32 };
            assert!(led[last..50].iter().all(|l| l.abs() < 1e-6), "{told}: {led:.3?}");
            assert!(led[79] > 0.03, "{led:.3?}");
        }
    }

    /// What the camera goes round is found, over a shoulder too, while the player walks or drives.
    #[test]
    fn it_finds_what_the_camera_goes_round() {
        for (speed, back_, side) in [(0.0, 3.0, 0.0), (0.08, 2.6, 0.5), (1.2, 6.5, 0.0)] {
            let mut around = Around::default();
            for n in 0..160 {
                let n = f64::from(n);
                let turn = 0.6 * (n * 0.17).sin();
                let mut c = camera(turn, 0.15 * (n * 0.11).sin(), [n * speed, 0.0, 0.0], back_);
                for i in 0..3 {
                    c[3][i] += c[0][i] * side;
                }
                around.frame(&c);
            }
            let [right, up, back] = around.place();
            assert!((back + back_).abs() < 0.15 && (right + side).abs() < 0.1 && up.abs() < 0.2, "{speed}: {:?}", around.place());
        }
    }

    /// The title's two cameras in a tick count once.
    #[test]
    fn a_motion_counts_once() {
        let mut given = Given::default();
        given.looked([5, 50], 1, [0.1, 0.0], Some([0.001, 0.001]));
        given.looked([5, 50], 2, [0.1, 0.0], None);
        given.looked([9, 90], 2, [0.0, 0.0], None);
        given.looked([9, 90], 2, [0.1, 0.2], None);
        assert_eq!(given.by(5), Some(([0.1, 0.0], 50)));
        assert_eq!(given.by(9), Some(([0.2, 0.2], 90)));
        assert_eq!(given.by(7), None);
    }
}
