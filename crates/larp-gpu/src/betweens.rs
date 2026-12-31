//! Pictures between MVFG's while the camera turns ("Turning rate" in the `F10` menu, off by default; to try).
//!
//! MVFG's pictures come some sixty times a second and cost the card milliseconds each; a screen shows two or three times as
//! many. Between two of them the last is shown again, turned on toward the next: where the camera looks in either is known
//! ([`crate::latecam`]), so nothing is guessed, and the way from one to the other comes out even. That is one draw into the
//! swap chain's buffer. Only the camera's turn is made smoother: what moves by itself, the player and a walk go at MVFG's
//! rate, and what the camera goes round stands where it is.
//!
//! While it turns, all pictures are shown on an even beat ([`Beat`]), MVFG's too, each turned to where the camera is at that
//! time. Where the card has not come to the last one yet, or the last call was held, a beat is left out: MVFG's own are never
//! late for one of these. Where the calls get long the beat gets slower, and where they stay so there is none ([`called`]).
//!
//! Only with a queue for the presents ([`crate::presentqueue`]): on the title's own such a picture would stand behind a whole
//! frame of it. And not with the interface drawn into the picture, which would turn too.

use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

type M4 = [[f64; 4]; 4];

/// What the player asked for (`turning_rate` in the settings): percent of the screen's refresh rate, 0 off.
static ASKED: AtomicU32 = AtomicU32::new(0);

/// Turns it on, at so many percent of the screen's rate, or off, also while the title runs.
pub fn ask(percent: u32) {
    let percent = percent.min(100);
    if ASKED.swap(percent, Relaxed) != percent {
        if percent == 0 {
            tracing::info!("turning: no pictures between MVFG's");
        } else {
            tracing::info!("turning: pictures between MVFG's while the camera turns, at {percent}% of the screen's rate");
        }
    }
}

/// Whether there may be some: asked for, with the pictures turned on with the mouse and a queue for them.
pub(crate) fn wanted() -> bool {
    ASKED.load(Relaxed) != 0 && crate::latecam::wanted() && crate::presentqueue::own().is_some()
}

/// Why it does nothing now, though asked for: whether the pictures' queue is missing.
pub fn needs_queue() -> bool {
    ASKED.load(Relaxed) != 0 && crate::presentqueue::own().is_none()
}

/// How long the Present calls take, and what beat that allows.
static CALLS: Mutex<Calls> = Mutex::new(Calls { mean: 3_000.0, level: FIRST, since: 0, rests: 0, climbs: 0, climbed: false, long: 0 });
static LEVEL: AtomicUsize = AtomicUsize::new(FIRST);
static MEAN_US: AtomicU32 = AtomicU32::new(0);

/// The beat's parts of what was asked for, the quickest first; after the last it rests.
const PARTS: [f64; 4] = [1.0, 1.5, 2.0, 2.5];
const FIRST: usize = 2;
const RESTS: usize = PARTS.len();

#[derive(Clone, Copy)]
struct Calls {
    /// Microseconds.
    mean: f64,
    level: usize,
    /// When it last came to that, how long it rests at least, and how long it stays before it tries a quicker one.
    since: u64,
    rests: u64,
    climbs: u64,
    /// It came there from a slower one.
    climbed: bool,
    /// When the calls were last not short.
    long: u64,
}

impl Calls {
    /// A call that ended `now` took `us`: whether the beat is another from now on. A slower one as the calls get long, and a
    /// quicker one only after a good while of short ones: to and fro with every second is worse than any of them.
    fn next(&mut self, now: u64, us: f64) -> bool {
        const LONG: f64 = 6_000.0;
        const SHORT: f64 = 2_000.0;
        const SETTLES: u64 = 1_500_000;
        const LEAST: u64 = 15_000_000;
        const MOST: u64 = 240_000_000;
        self.mean += (us.min(50_000.0) - self.mean) / 32.0;
        if self.mean >= SHORT {
            self.long = now;
        }
        let gone = now.saturating_sub(self.since);
        let short = now.saturating_sub(self.since.max(self.long));
        let slower = self.level < RESTS && self.mean > LONG && gone > SETTLES;
        let quicker = match self.level {
            0 => false,
            // (The slowest beat asks for less than the quicker ones.)
            RESTS => self.mean < 2.0 * SHORT && gone > self.rests.max(LEAST),
            _ => short > self.climbs.max(LEAST),
        };
        if slower {
            if self.climbed && gone < 60_000_000 {
                // It was too much to try: not again so soon.
                let wait = if self.level + 1 == RESTS { &mut self.rests } else { &mut self.climbs };
                *wait = ((*wait).max(LEAST) * 2).min(MOST);
            }
            self.level += 1;
            // (What the next one does to the calls is seen from here on.)
            self.mean = 0.5 * LONG;
        } else if quicker {
            self.level -= 1;
        } else {
            return false;
        }
        (self.climbed, self.since) = (quicker, now);
        true
    }
}

/// A Present call took so long. With the card or its memory full each waits ten milliseconds and more, and pictures 5 ms
/// apart come unevenly, MVFG's own too. So the beat is as quick as the calls allow, and there is none where they allow none.
pub(crate) fn called(took: Duration) {
    let mut calls = CALLS.lock().unwrap_or_else(PoisonError::into_inner);
    let other = calls.next(crate::inputage::now(), took.as_micros() as f64);
    let now = *calls;
    drop(calls);
    MEAN_US.store(now.mean as u32, Relaxed);
    LEVEL.store(now.level, Relaxed);
    if other && ASKED.load(Relaxed) != 0 {
        match PARTS.get(now.level) {
            Some(part) => tracing::info!("turning: the beat is {:.0}% of what was asked for, a Present call takes {:.1} ms", 100.0 / part, now.mean / 1e3),
            None => tracing::info!("turning: no pictures between MVFG's for now: the card is full, the Present calls take too long"),
        }
    }
}

/// Whether there are none for now, as the card is full.
pub(crate) fn rests() -> bool {
    LEVEL.load(Relaxed) >= RESTS
}

/// How long before MVFG's next picture none is shown between: it would be late for a call that takes longer.
pub(crate) fn room() -> Duration {
    Duration::from_micros(u64::from(MEAN_US.load(Relaxed)) * 3 / 2).max(Duration::from_millis(2))
}

/// A beat longer than this share of the time between MVFG's pictures adds none to them.
pub(crate) const WORTH_IT: f64 = 0.85;

/// The time between two beats, by the screen's rate and what the card allows.
pub(crate) fn step(hz: u32) -> Option<Duration> {
    let percent = ASKED.load(Relaxed);
    (hz != 0 && percent != 0).then(|| Duration::from_secs_f64(100.0 * PARTS[LEVEL.load(Relaxed).min(RESTS - 1)] / (f64::from(hz) * f64::from(percent))))
}

/// Where the camera of each of a frame's pictures looks, and what it takes to turn one on.
pub(crate) struct Views {
    /// To the left about the world's upright (the way round it went on), and up; radians.
    pub(crate) looks: Vec<[f64; 2]>,
    /// What each lacks of the mouse's motion.
    pub(crate) lacks: Vec<crate::latecam::Lacks>,
    /// What the camera goes round, in its space (right, up, back), metres.
    pub(crate) around: [f64; 3],
    pub(crate) to_clip: M4,
    pub(crate) from_clip: M4,
    pub(crate) planes: [f32; 2],
    pub(crate) depth_inverted: bool,
    /// From each picture's clip space to that of the title's frame after it, and from there to that frame and those kept.
    pub(crate) ends: Vec<Option<M4>>,
    pub(crate) seen: Vec<(Arc<crate::seen::Plate>, M4)>,
}

/// A picture turned on, and the frames kept with the way there from it.
pub(crate) struct Turned {
    turn: Turn,
    seen: Vec<(Arc<crate::seen::Plate>, [[f32; 4]; 4])>,
    /// How far in from its edges it has what the picture and the frames kept show ([`crate::mvfg::uncovered`]): left, right; top,
    /// bottom.
    ends: [[f32; 4]; 2],
}

/// What the shader is told.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct Turn {
    /// From the picture's clip space to that turned on: of x, y and w what each takes of a row vector.
    to: [[f32; 4]; 3],
    /// What stands still: about where, and how far about it.
    around: [f32; 4],
    /// A place on the picture to one a metre before the camera, and the planes' distances.
    lens: [f32; 4],
    size: [f32; 2],
    depth_inverted: u32,
    /// How many frames kept there are to look in, and [`FILLS`].
    seen: u32,
}
/// What is past the picture's edges is looked for in them too.
const FILLS: u32 = 256;
/// And what was behind the player.
const SHARP: u32 = 512;
const CONSTANTS: u32 = 24;
const _: () = assert!(size_of::<Turn>() == CONSTANTS as usize * 4);

fn rows(ends: &[[f64; 2]; 4]) -> [[f32; 4]; 2] {
    [0, 2].map(|i| [ends[i][0], ends[i][1], ends[i + 1][0], ends[i + 1][1]].map(|v| v as f32))
}

/// How far in from its edges a picture turned on by `m` has what it and the frames kept show, those by the `ways` to them.
fn end_at<'a>(m: M4, ways: impl Iterator<Item = &'a M4>, size: [u32; 2], depth_inverted: bool) -> [[f64; 2]; 4] {
    let from: Vec<M4> = std::iter::once(m).chain(ways.filter_map(crate::seen::within)).collect();
    crate::mvfg::uncovered(&from, size, depth_inverted)
}

impl Views {
    /// Picture `k` of `size` turned on by `by`.
    pub(crate) fn turn(&self, k: usize, by: [f64; 2], size: [u32; 2]) -> Option<Turned> {
        let look = self.looks.get(k)?;
        let up = look[1].clamp(-1.5, 1.5);
        let m = crate::latecam::turn(by, [0.0, up.cos(), -up.sin()], self.around, &self.to_clip, &self.from_clip);
        let column = |c: usize| [0, 1, 2, 3].map(|r| m[r][c] as f32);
        let far = self.around.iter().map(|v| v * v).sum::<f64>().sqrt();
        let [x, y, z] = self.around.map(|v| v as f32);
        let back = self.ends.get(k).copied().flatten().and_then(|end| Some(crate::mvfg::mul(&crate::mvfg::inverse(&m)?, &end)));
        let ways: Vec<_> = back.map_or_else(Vec::new, |back| {
            self.seen.iter().take(looked_in()).map(|(plate, way)| (plate.clone(), crate::mvfg::mul(&back, way))).collect()
        });
        let fills = crate::seen::fills() && !ways.is_empty();
        let ends = if fills {
            end_at(m, ways.iter().map(|(_, way)| way), size, self.depth_inverted)
        } else {
            [[0.0; 2]; 4]
        };
        let seen: Vec<_> = ways.into_iter().map(|(plate, m)| (plate, [0, 1, 2, 3].map(|c| [0, 1, 2, 3].map(|r| m[r][c] as f32)))).collect();
        let turn = Turn {
            to: [column(0), column(1), column(3)],
            around: [x, y, z, (0.35 * far).clamp(0.8, 2.5) as f32],
            lens: [(1.0 / self.to_clip[0][0]) as f32, (1.0 / self.to_clip[1][1]) as f32, self.planes[0], self.planes[1]],
            size: size.map(|s| s as f32),
            depth_inverted: self.depth_inverted.into(),
            seen: seen.len() as u32 | if fills { FILLS } else { 0 },
        };
        Some(Turned { turn, seen, ends: rows(&ends) })
    }

    /// What [`gains`] goes by: the frames kept and the ways there from the title's own frame.
    pub(crate) fn from_own(&self) -> Turned {
        let far = self.around.iter().map(|v| v * v).sum::<f64>().sqrt();
        let [x, y, z] = self.around.map(|v| v as f32);
        let seen: Vec<_> = self.seen.iter().take(crate::seen::SEEN).map(|(plate, m)| (plate.clone(), [0, 1, 2, 3].map(|c| [0, 1, 2, 3].map(|r| m[r][c] as f32)))).collect();
        let turn = Turn {
            to: [[0.0; 4]; 3],
            around: [x, y, z, (0.35 * far).clamp(0.8, 2.5) as f32],
            lens: [(1.0 / self.to_clip[0][0]) as f32, (1.0 / self.to_clip[1][1]) as f32, self.planes[0], self.planes[1]],
            size: GAINS_SIZE.map(|s| s as f32),
            depth_inverted: self.depth_inverted.into(),
            seen: seen.len() as u32,
        };
        Turned { turn, seen, ends: [[0.0; 4]; 2] }
    }

    /// Where in a picture of `size` what was behind the player comes into view as the camera turns by `turn` radians: from and
    /// to, pixels across.
    pub(crate) fn beside(&self, turn: f64, size: [u32; 2]) -> [i32; 2] {
        let (wide, [x, _, z]) = (f64::from(size[0]), self.around);
        let scale = 0.5 * wide * self.to_clip[0][0];
        let middle = 0.5 * wide + scale * x / (-z).max(0.5);
        let half = scale * (0.8 / (-z).max(0.8) + turn.min(1.0).tan());
        [middle - half, middle + half].map(|v| v.clamp(0.0, wide) as i32)
    }

    /// The ways from the frames kept to picture `k` as it is made, for what is far away.
    pub(crate) fn to_made(&self, k: usize) -> Vec<M4> {
        let Some(end) = self.ends.get(k).copied().flatten() else { return Vec::new() };
        self.seen.iter().take(looked_in()).filter_map(|(_, way)| crate::seen::within(&crate::mvfg::mul(&end, way))).collect()
    }
}

/// In how many of the frames kept what a picture lacks is looked for, and what that takes of late, in microseconds. In a heavy
/// scene, where the card is late with the pictures already, in the newest alone: the older ones seldom have what those lack.
static LOOKED_IN: AtomicU32 = AtomicU32::new(crate::seen::SEEN as u32);
static TAKES_US: AtomicU32 = AtomicU32::new(0);
pub(crate) fn looked_in() -> usize {
    LOOKED_IN.load(Relaxed) as usize
}
/// What keeping and filling took of the card in a frame of the title's, ms.
pub(crate) fn filling_took(ms: f64) {
    let us = (ms.clamp(0.0, 50.0) * 1000.0) as u32;
    let mean = (TAKES_US.load(Relaxed) * 3 + us) / 4;
    TAKES_US.store(mean, Relaxed);
    LOOKED_IN.store(looked_in_by(looked_in() as u32, mean), Relaxed);
}
fn looked_in_by(now: u32, mean_us: u32) -> u32 {
    const LEAST: u32 = 3;
    match mean_us {
        1300.. => (now - 1).max(LEAST),
        0..600 => (now + 1).min(crate::seen::SEEN as u32),
        _ => now,
    }
}

/// How far a camera has to go for it to be seen: about a third of a pixel, radians.
const SEEN: f64 = 2e-4;
/// Later than this a picture without a beat is turned on for it, and by so much at most (radians): past that a picture's side is
/// drawn out too far.
pub(crate) const LATE: Duration = Duration::from_millis(2);
const MOST_LATE: f64 = 0.07;
/// The same where what is past its side comes from the frames kept, and how far on the way to the next it may then go.
const MOST_LATE_FILLED: f64 = 0.14;
const ON_THE_WAY: [f64; 2] = [0.5, 0.85];
/// The beat goes on for so long after the camera stands.
const GOES_ON: Duration = Duration::from_millis(150);

/// What to do with the picture that stands now.
#[derive(Debug, PartialEq)]
pub(crate) enum Do {
    /// Show it, turned on by so much.
    Show([f64; 2]),
    /// Nothing before this time has passed.
    Wait(Duration),
    /// Nothing until another picture comes.
    Rest,
}

/// The picture that stands, for the beat.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Stands {
    pub(crate) look: [f64; 2],
    /// When it is due.
    pub(crate) at: Instant,
    /// How it was last shown, if it was: turned on by so much.
    pub(crate) shown: Option<[f64; 2]>,
}

impl Stands {
    /// By how much it is turned on where there is no beat and it comes to be shown only `now`: `None`, not to be seen. No
    /// farther than halfway to the one coming, which is not shown sooner for it; or most of the way, where the frames kept have
    /// what its side lacks.
    pub(crate) fn late(&self, now: Instant, coming: Option<(Instant, [f64; 2])>) -> Option<[f64; 2]> {
        let (at, look) = coming?;
        let long = at.saturating_duration_since(self.at).as_secs_f64();
        if long < 1e-3 {
            return None;
        }
        let fills = crate::seen::fills();
        let share = (now.saturating_duration_since(self.at).as_secs_f64() / long).min(ON_THE_WAY[usize::from(fills)]);
        let by = [0, 1].map(|i| (look[i] - self.look[i]) * share);
        (by[0].hypot(by[1]) > SEEN && by[0].hypot(by[1]) < if fills { MOST_LATE_FILLED } else { MOST_LATE }).then_some(by)
    }

    /// By how much it is turned on `now`, on the way to the one coming.
    fn toward(&self, now: Instant, coming: Option<(Instant, [f64; 2])>) -> [f64; 2] {
        let Some((at, look)) = coming else { return self.shown.unwrap_or([0.0; 2]) };
        let long = at.saturating_duration_since(self.at).as_secs_f64();
        let share = if long < 1e-4 { 0.0 } else { (now.saturating_duration_since(self.at).as_secs_f64() / long).clamp(0.0, 1.0) };
        [0, 1].map(|i| (look[i] - self.look[i]) * share)
    }
}

/// Over a gap in a turn, where no picture is there in time and there is no beat: the last one is shown again, turned on as the
/// camera went, once at half a step of the pictures' and once more at most of one. So the camera does not stand and then leap.
/// Never as far as the picture that comes, which would go back then, nor farther than the hand has gone.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Gap {
    /// When the last picture was due, and by how much it was turned on as it was shown.
    pub(crate) at: Instant,
    pub(crate) by: [f64; 2],
    /// How the camera turned from the picture before to it, over the time between two of them.
    pub(crate) went: [f64; 2],
    pub(crate) step: Duration,
    /// How often it was shown again.
    pub(crate) again: usize,
}

impl Gap {
    /// When, in steps, and how far of one.
    const TIMES: [(f64, f64); 2] = [(1.45, 0.5), (2.2, 0.85)];
    /// Slower than this a step (radians) nobody sees it stand; faster it is a flick, and nothing is known of its end.
    const LEAST: f64 = 0.002;
    const MOST: f64 = 0.14;

    /// `hand`: by how much the picture lacks what the hand has done by now. `coming`: when the next one is thought to come.
    pub(crate) fn next(&self, now: Instant, hand: [f64; 2], coming: Option<Instant>) -> Do {
        let Some(&(when, share)) = Self::TIMES.get(self.again) else { return Do::Rest };
        let far = self.went[0].hypot(self.went[1]);
        if !(Self::LEAST..Self::MOST).contains(&far) {
            return Do::Rest;
        }
        let when = self.at + self.step.mul_f64(when);
        if when > now {
            return Do::Wait(when - now);
        }
        if coming.is_some_and(|at| at > now && at < now + room()) {
            return Do::Rest;
        }
        // (Each way as far as the hand went that way, and no farther back than it is.)
        let by = [0, 1].map(|i| {
            let to = self.went[i] * share;
            if to * hand[i] <= 0.0 { self.by[i] } else { let to = to.abs().min(hand[i].abs()) * to.signum(); if to.abs() > self.by[i].abs() || to * self.by[i] < 0.0 { to } else { self.by[i] } }
        });
        if (by[0] - self.by[0]).hypot(by[1] - self.by[1]) < 5.0 * SEEN { Do::Rest } else { Do::Show(by) }
    }
}

/// The even beat the pictures are shown on while the camera turns.
#[derive(Default)]
pub(crate) struct Beat {
    next: Option<Instant>,
    /// When the camera last turned.
    turned: Option<Instant>,
}

impl Beat {
    /// `coming`: when the picture after `stands` is due, and where it looks. `busy`: the card has not come to the last
    /// one shown yet. `room`: so long before the one coming there is none. `hand`: turned on toward this instead, by that
    /// share ([`crate::smallturns`]).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn next(&mut self, now: Instant, step: Duration, stands: Stands, coming: Option<(Instant, [f64; 2])>, busy: bool, room: Duration, hand: Option<(f64, [f64; 2])>) -> Do {
        let far = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
        if coming.is_some_and(|(_, look)| far(look, stands.look) > SEEN) || hand.is_some_and(|(_, by)| far(by, [0.0; 2]) > SEEN) {
            self.turned = Some(now);
        }
        if self.turned.is_none_or(|at| now.saturating_duration_since(at) > GOES_ON) {
            self.next = None;
            return if stands.shown.is_none() { Do::Show([0.0; 2]) } else { Do::Rest };
        }
        let next = *self.next.get_or_insert(now);
        if next > now {
            return Do::Wait(next - now);
        }
        // (By whole steps: one shown late does not put the next ones out of step.)
        let late = now.duration_since(next).as_secs_f64() / step.as_secs_f64();
        self.next = Some(next + step.mul_f64(late.floor() + 1.0));
        // (Nothing known of the next one: as it was last shown.)
        let by = stands.toward(now, coming);
        let by = hand.map_or(by, |(share, hand)| [0, 1].map(|i| by[i] + (hand[i] - by[i]) * share));
        match stands.shown {
            None => Do::Show(by),
            Some(_) if busy || coming.is_some_and(|(at, _)| at < now + room) => Do::Wait(step),
            Some(was) if far(was, by) < SEEN => if coming.is_some() || hand.is_some() { Do::Wait(step) } else { Do::Rest },
            Some(_) => Do::Show(by),
        }
    }
}

/// What the log says of them: shown between, turned ones of MVFG's, beats left out, and how long the calls took.
pub(crate) static BETWEEN: AtomicU64 = AtomicU64::new(0);
pub(crate) static TURNED: AtomicU64 = AtomicU64::new(0);
pub(crate) static BUSY: AtomicU64 = AtomicU64::new(0);
/// Those shown late that were turned on for it.
pub(crate) static IN_TIME: AtomicU64 = AtomicU64::new(0);
/// Those shown again over a gap.
pub(crate) static OVER_GAPS: AtomicU64 = AtomicU64::new(0);
pub(crate) static CALLED_US: AtomicU64 = AtomicU64::new(0);

/// A line in the log every 15 s with some.
pub(crate) fn say(step: Duration) {
    static AT: Mutex<Option<Instant>> = Mutex::new(None);
    let mut at = AT.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    if now.duration_since(*at.get_or_insert(now)) < Duration::from_secs(15) {
        return;
    }
    *at = Some(now);
    let [between, turned, busy, us, in_time, gaps] = [&BETWEEN, &TURNED, &BUSY, &CALLED_US, &IN_TIME, &OVER_GAPS].map(|v| v.swap(0, Relaxed));
    if between + turned + in_time + gaps == 0 {
        return;
    }
    tracing::info!(
        "turning: {between} pictures shown between MVFG's and {turned} of MVFG's turned to the beat in the last 15 s, a beat {:.1} ms; {busy} beats \
         left out as the card was behind; Present calls between {:.2} ms each; without a beat {in_time} shown late and turned on for it, {gaps} shown again over a gap",
        step.as_secs_f64() * 1e3,
        us as f64 / 1e3 / between.max(1) as f64
    );
}

/// The picture's size to that of its depth map, each side.
pub(crate) const DEPTHS_PART: u32 = 3;

const SOURCE: &str = r#"
cbuffer Constants : register(b0)
{
    float4 to[3];
    float4 around;
    float4 lens;
    float2 size;
    uint inverted;
    uint seen_; // how many, and 256: they also have what is past the picture's edges; 512: the turn is a sharp one
};
#define seen (seen_ & 255u)
// Of the frames kept, how a place of the picture turned on goes to each: what of x, y, z and w.
cbuffer Seen : register(b1)
{
    float4 to_seen[8][4];
    // How far in the picture and they end at the left and the right (each: at the top, and how much more a pixel farther down),
    // and at the top and the bottom.
    float4 ends[2];
};
Texture2D<float4> picture : register(t0);
// 1 at the near plane, 0 far away, the nearest about each place; less than nothing where no frame showed what is there.
Texture2D<float4> depths : register(t1);
Texture2D<float4> seen_color[8] : register(t2);
Texture2D<float4> seen_depth[8] : register(t10);
// Of each, how much brighter it would be now (`brighter`), the ground and, below, the sky; its alpha 0: not known.
Texture2D<float4> gains : register(t18);
SamplerState linearClamp : register(s0);

float4 corner(uint id : SV_VertexID) : SV_Position
{
    return float4(id == 1 ? 3.0 : -1.0, id == 2 ? -3.0 : 1.0, 0.0, 1.0);
}
float meters(float rz)
{
    const float n = min(lens.z, lens.w), f = max(lens.z, lens.w);
    if (rz <= 0.0)
        return 1e5;
    return (f > 1e6 || f <= n) ? n / max(rz, 1e-9) : n * f / (n + rz * (f - n));
}
float rz_at(float z)
{
    const float n = min(lens.z, lens.w), f = max(lens.z, lens.w);
    if (z >= 9999.0)
        return 0.0;
    return (f > 1e6 || f <= n) ? n / max(z, 1e-4) : max(n * (f / max(z, 1e-4) - 1.0) / (f - n), 0.0);
}
float depth_at(float2 u)
{
    uint w, h;
    depths.GetDimensions(w, h);
    return abs(depths.Load(int3(clamp(int2(u * float2(w, h)), int2(0, 0), int2(w, h) - 1), 0)).x);
}
// How far a place of the picture, `rz` deep, goes as the camera turns. What it goes round stands.
float2 way(float2 u, float rz)
{
    const float4 p = float4(u.x * 2.0 - 1.0, 1.0 - u.y * 2.0, inverted != 0u ? rz : 1.0 - rz, 1.0);
    const float3 c = float3(dot(p, to[0]), dot(p, to[1]), dot(p, to[2]));
    if (c.z < 1e-4)
        return float2(0.0, 0.0);
    const float2 now = float2(c.x / c.z * 0.5 + 0.5, 0.5 - c.y / c.z * 0.5);
    const float z = min(meters(rz), 1e4);
    const float3 off = (float3(p.xy * lens.xy * z, -z) - around.xyz) * float3(1.0, 0.6, 1.0);
    return (now - u) * smoothstep(around.w, 1.6 * around.w, length(off));
}
// What stands as the camera turns, the player, had something behind it that comes into view on one side now, and no picture has
// it. Most of it was seen a moment ago (`seen_there`). For the rest: shown there as it was, the traffic lights beside the player stood there twice, in a strip as wide as the turn that
// flickered with it. So what is beside the player is drawn out over that strip: the part of its way that a place goes, 0 where it
// stands itself. Over little more than the strip: drawn out over twice its width, by every line's own distance from the
// outline, the windows beside the player waved along their hair and shoulders. All beyond it goes the whole way, and is straight.
bool stands(float2 u, float far)
{
    const float rz = depth_at(u);
    return rz > 0.0 && length(way(u, rz) * size) < 0.25 * far;
}
float beside(float2 u)
{
    const float2 g = way(u, 0.0);
    const float far = length(g * size);
    if (far < 0.5)
        return 1.0;
    if (stands(u, far))
        return 0.0;
    // Back along the way, so many times as far as it goes, by steps no wider than a hand.
    const float reach = 1.3;
    const int steps = clamp(int(ceil(reach * far / 14.0)), 2, 28);
    float free = 0.0;
    [loop] for (int i = 1; i <= steps; ++i)
    {
        const float at = reach * i / steps;
        if (stands(u - g * at, far))
        {
            float on = at;
            [unroll] for (int k = 0; k < 4; ++k)
            {
                const float mid = 0.5 * (free + on);
                if (stands(u - g * mid, far))
                    on = mid;
                else
                    free = mid;
            }
            return max(0.5 * (free + on) / reach, 1e-3);
        }
        free = at;
    }
    return 1.0;
}
float4 sharp_of(Texture2D<float4> picture, float2 size, float2 u)
{
    // Catmull-Rom in five samples: a bilinear one would blur each picture shown between.
    const float2 at = u * size, c = floor(at - 0.5) + 0.5, f = at - c;
    const float2 w0 = f * (-0.5 + f * (1.0 - 0.5 * f)), w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    const float2 w2 = f * (0.5 + f * (2.0 - 1.5 * f)), w3 = f * f * (-0.5 + 0.5 * f);
    const float2 w12 = w1 + w2, a = (c - 1.0) / size, b = (c + w2 / w12) / size, d = (c + 2.0) / size;
    float4 sum = picture.SampleLevel(linearClamp, float2(b.x, a.y), 0.0) * (w12.x * w0.y);
    sum += picture.SampleLevel(linearClamp, float2(a.x, b.y), 0.0) * (w0.x * w12.y);
    sum += picture.SampleLevel(linearClamp, b, 0.0) * (w12.x * w12.y);
    sum += picture.SampleLevel(linearClamp, float2(d.x, b.y), 0.0) * (w3.x * w12.y);
    sum += picture.SampleLevel(linearClamp, float2(b.x, d.y), 0.0) * (w12.x * w3.y);
    return max(sum / (w12.x * (w0.y + w12.y + w3.y) + w12.y * (w0.x + w3.x)), 0.0);
}
float4 sharp(float2 u) { return sharp_of(picture, size, u); }
// The title sets its exposure anew as the camera turns, and a frame of a moment ago stood beside this one as a dark or a pale
// block. About as the title has light fit the screen, by one place in both lights (sky, grass and leaves, all three colours):
// this of one goes to that of the other by a factor, and a power for its contrast.
float3 as_light(float3 c) { c = clamp(c, 0.004, 1.0); return c / (1.02 - c); }
float3 brighter(float3 c, float2 by) { const float3 l = by.x * pow(as_light(c), by.y); return 1.02 * l / (1.0 + l); }
// Where a place of the picture turned on, `rz` deep, is in frame `i` of those kept: where, and how far away.
float3 in_frame(uint i, float2 u, float rz)
{
    const float4 p = float4(u.x * 2.0 - 1.0, 1.0 - u.y * 2.0, inverted != 0u ? rz : 1.0 - rz, 1.0);
    const float4 c = float4(dot(p, to_seen[i][0]), dot(p, to_seen[i][1]), dot(p, to_seen[i][2]), dot(p, to_seen[i][3]));
    if (c.w < 1e-4)
        return float3(-1.0, -1.0, 0.0);
    const float z = c.z / c.w;
    return float3(c.x / c.w * 0.5 + 0.5, 0.5 - c.y / c.w * 0.5, min(meters(inverted != 0u ? z : 1.0 - z), 1e4));
}
bool in_it(float2 q) { return all(q > 0.002) && all(q < 0.998); }
// Whether what a frame shows at `q`, so far away, is the player.
bool is_player(float2 q, float away)
{
    return length((float3((q * 2.0 - 1.0) * float2(1.0, -1.0) * lens.xy * away, -away) - around.xyz) * float3(1.0, 0.6, 1.0)) < 1.6 * around.w;
}
// What was seen at `u` of the picture turned on in one of the frames kept, no nearer than `nearest` metres: along the line of
// sight from there on, the first that a frame shows on it. (By a guess of how far away it is, put right by what is there, near
// plants and crates came out over and over beside each other, and trees before the sky in torn rows.)
bool seen_there(float2 u, float nearest, out float4 there)
{
    there = float4(0.0, 0.0, 0.0, 0.0);
    bool found = false;
    // (Nothing nearer than the player: a leaf the camera brushed was before the whole picture.)
    const float from = 1.0 / max(nearest, max(length(around.xyz), 1.2));
    // (One loop for all the frames: written out for each it took the compiler a minute.)
    [loop] for (uint i = 0; i < min(seen, 8u) && !found; ++i)
        [branch] if (gains.Load(int3(i, 0, 0)).a > 0.0)
        {
            uint w, h;
            seen_depth[NonUniformResourceIndex(i)].GetDimensions(w, h);
            const float2 most = float2(w, h);
            const float3 end = in_frame(i, u, 0.0);
            // (As many steps as it takes for each to be of a hand's breadth on the screen.)
            const float3 start = in_frame(i, u, rz_at(1.0 / from));
            const int steps = clamp(int(length((start.xy - end.xy) * float2(16.0, 9.0)) * 4.0) + 1, 2, 20);
            float before = 0.0;
            bool hit = false;
            float3 at = end;
            float is = 0.0;
            [loop] for (int k = 0; k <= steps && !hit; ++k)
            {
                const float part = float(k) / float(steps);
                float3 p = k == steps ? end : in_frame(i, u, rz_at(1.0 / (from * (1.0 - part))));
                float d = in_it(p.xy) ? min(meters(seen_depth[NonUniformResourceIndex(i)].Load(int3(p.xy * most, 0)).x), 1e4) : 1e9;
                if (d > p.z * 1.02 && k != steps)
                {
                    before = part;
                    continue;
                }
                // Past what is there: where between the last step and this one the line comes to it.
                float lo = before, hi = part;
                [loop] for (int l = 0; l < 4 && k != 0; ++l)
                {
                    const float mid = 0.5 * (lo + hi);
                    const float3 m = in_frame(i, u, rz_at(1.0 / max(from * (1.0 - mid), 1e-4)));
                    const float dm = in_it(m.xy) ? min(meters(seen_depth[NonUniformResourceIndex(i)].Load(int3(m.xy * most, 0)).x), 1e4) : 1e9;
                    if (dm > m.z * 1.02)
                        lo = mid;
                    else
                    {
                        hi = mid;
                        p = m;
                        d = dm;
                    }
                }
                // (Else it goes on behind that; and for what is far away its own distance matters little.)
                if (in_it(p.xy) && (d > 0.8 * p.z || k == steps && d > 12.0) && !is_player(p.xy, d))
                {
                    hit = true;
                    at = p;
                    is = d;
                }
                before = part;
            }
            [branch] if (hit)
            {
                float2 wide;
                seen_color[NonUniformResourceIndex(i)].GetDimensions(wide.x, wide.y);
                there = sharp_of(seen_color[NonUniformResourceIndex(i)], wide, at.xy);
                // (The frame just made is in its own light.)
                if (i != 0)
                    there.rgb = brighter(there.rgb, gains.Load(int3(i, is >= 9999.0 ? 1 : 0, 0)).xy);
                found = true;
            }
        }
    return found;
}
// Where neither the picture nor a frame kept has what is at an edge, what there is goes out to it, less and less: how far in
// what comes to a place of the picture is. 0 as long as they have it all, and it grows with what they have not. Within a fifth of
// the picture: from farther in it drew the player out too.
float2 drawn_in(float2 at)
{
    const float2 low = max(float2(ends[0].x + ends[0].y * at.y, ends[1].x + ends[1].y * at.x), 0.0);
    const float2 high = max(float2(ends[0].z + ends[0].w * at.y, ends[1].z + ends[1].w * at.x), 0.0);
    const float2 low_in = max(min(4.0 * low, max(0.2 * size, 1.5 * low)), 1e-3), high_in = max(min(4.0 * high, max(0.2 * size, 1.5 * high)), 1e-3);
    return low * saturate(1.0 - at / low_in) - high * saturate(1.0 - (size - at) / high_in);
}
float4 turned(float4 pos : SV_Position) : SV_Target
{
    const bool fills = (seen_ & 256u) != 0u;
    float2 u = pos.xy / size, g = way(u, 0.0);
    float far = length(g * size);
    // (The player stands, whatever is drawn out about them, and is not drawn out with it.)
    if (far >= 0.5 && stands(u, far))
        return picture.Load(int3(pos.xy, 0));
    const float2 in_ = fills ? drawn_in(pos.xy) / size : 0.0;
    [branch] if (any(in_ != 0.0))
    {
        const float2 v = u + in_, gv = way(v, 0.0);
        const float far_v = length(gv * size);
        if (far_v < 0.5 || !stands(v, far_v))
        {
            u = v;
            g = gv;
            far = far_v;
        }
    }
    // Which place of the picture comes here: sought from what is here now, and from what is far away.
    float2 a = u, b = u - g;
    float2 ga = way(a, depth_at(a)), gb = way(b, depth_at(b));
    [unroll] for (int i = 0; i < 2; ++i)
    {
        a = u - ga;
        b = u - gb;
        ga = way(a, depth_at(a));
        gb = way(b, depth_at(b));
    }
    const float2 ea = (a + ga - u) * size, eb = (b + gb - u) * size;
    const bool is_a = length(ea) < 1.0 + 0.15 * length(ga * size), is_b = length(eb) < 1.0 + 0.15 * length(gb * size);
    // The nearer of two.
    float2 from = u;
    if (is_a && (!is_b || depth_at(a) >= depth_at(b)))
        from = a;
    else if (is_b)
        from = b;
    else if (far >= 0.5)
    {
        // Neither: it was behind the player. From what was seen before; else drawn out from beside it.
        float4 there;
        if (seen_there(u, 0.6 * min(meters(depth_at(u)), 1e4), there))
            return there;
        from = u - beside(u) * g;
    }
    [branch] if (fills)
    {
        // Past the picture's edges: what was seen there.
        const float2 most = 1.0 - 0.5 / size;
        float4 there;
        if ((any(from < 0.5 / size) || any(from > most)) && seen_there(u, 0.0, there))
        {
            // (Over a few pixels: what is close to the camera does not go quite the same way in both.)
            const float2 past = max(-from, from - 1.0) * size;
            const float on = saturate(max(past.x, past.y) / 6.0);
            [branch] if (on < 1.0)
                there = lerp(sharp(saturate(from)), there, on);
            return there;
        }
        if (all(from >= 0.0) && all(from <= 1.0))
            return all(abs(from * size - pos.xy) < 0.02) ? picture.Load(int3(pos.xy, 0)) : sharp(from);
    }
    // At the edges what there is goes out to them, less and less.
    float2 by = u - from;
    by *= saturate((by > 0.0 ? u : 1.0 - u) / (4.0 * max(abs(by), 1e-6)));
    if (all(abs((u - by) * size - pos.xy) < 0.02))
        return picture.Load(int3(pos.xy, 0));
    return sharp(u - by);
}
// One of MVFG's pictures as it is made: over what no frame of the two it is made of showed, at its edges and beside the player,
// what one kept did.
float4 filled(float4 pos : SV_Position) : SV_Target
{
    const float2 u = pos.xy / size;
    uint w, h;
    depths.GetDimensions(w, h);
    const float2 at = u * float2(w, h) - 0.5, f = frac(at);
    const int2 from = int2(floor(at)), most = int2(w, h) - 1;
    float none = 0.0, deep = 1.0;
    [unroll] for (int i = 0; i < 4; ++i)
    {
        const int2 o = int2(i & 1, i >> 1);
        const float z = depths.Load(int3(clamp(from + o, int2(0, 0), most), 0)).x;
        if (z < 0.0)
        {
            none += (o.x != 0 ? f.x : 1.0 - f.x) * (o.y != 0 ? f.y : 1.0 - f.y);
            deep = min(deep, -z);
        }
    }
    float4 there;
    // (Beside the player only in a sharp turn: in others the strip is a few pixels wide, and MVFG's own is as good. And not over
    // the outline of what stands before it.)
    const float4 in_ = float4(pos.xy, size - pos.xy) - float4(ends[0].x + ends[0].y * pos.y, ends[1].x + ends[1].y * pos.x, ends[0].z + ends[0].w * pos.y, ends[1].z + ends[1].w * pos.x);
    const bool edge = any(in_ < 6.0);
    const float on = edge ? saturate(2.0 * none) : saturate(2.5 * none - 0.75);
    if (on <= 0.0 || !edge && (seen_ & 512u) == 0u)
        discard;
    // What no frame ever showed (in a flick, what goes behind the player as it comes into the picture): from what is on both
    // sides of the gap, the one into the other. (As MVFG had it, mirrored piece by piece, it stood there as combs and slabs.)
    float2 at_ = u;
    float share = 1.0;
    float4 sum_ = 0.0;
    [loop] for (int side = 0; side < (edge ? 1 : 3); ++side)
    {
        [branch] if (side != 0)
        {
            const float way_ = side == 1 ? -1.0 : 1.0;
            bool is = false;
            float step_ = 0.0;
            [loop] for (int n = 1; n <= 24 && !is; ++n)
            {
                step_ = way_ * 0.012 * float(n);
                const float x = u.x + step_;
                if (x <= 0.0 || x >= 1.0)
                    break;
                is = depths.Load(int3(int2(float2(x, u.y) * float2(w, h)), 0)).x >= 0.0;
            }
            if (!is)
                continue;
            // (To the pixel: else it steps along the gap, and is a comb again.)
            float none_ = step_ - way_ * 0.012;
            [loop] for (int l = 0; l < 4; ++l)
            {
                const float mid = 0.5 * (none_ + step_);
                if (depths.Load(int3(int2(float2(u.x + mid, u.y) * float2(w, h)), 0)).x >= 0.0)
                    step_ = mid;
                else
                    none_ = mid;
            }
            at_ = float2(u.x + step_ + way_ * 0.006, u.y);
            share = 1.0 / abs(step_);
        }
        // (Not the player themselves, where the gap is beside them.)
        if (seen_there(at_, edge && side == 0 ? 0.0 : 0.6 * min(meters(deep), 1e4), there))
        {
            sum_ += float4(there.rgb, 1.0) * share;
            if (side == 0)
                break;
        }
    }
    if (sum_.a <= 0.0)
        discard;
    there = sum_ / sum_.a;
    return float4(there.rgb, on);
}
// How much brighter a frame kept would be in the light of now, by what both show, on a grid. This first sums over a few places of
// it each (one pixel for all of them took the card milliseconds: it did them one after the other): across, the frames, the
// ground of each and then the sky.
float4 sum(float4 pos : SV_Position) : SV_Target
{
    const uint i = uint(pos.x) & 7u;
    const bool sky = pos.x >= 8.0;
    float4 sums = 0.0;
    if (i == 0u || i >= seen)
        return sums;
    uint w, h;
    seen_depth[0].GetDimensions(w, h);
    float2 half_;
    seen_color[1].GetDimensions(half_.x, half_.y);
    [loop] for (int j = 0; j < 14; ++j)
    {
        const int n = int(pos.y) * 14 + j;
        // (Where a sample is of just what one of the smaller colours kept is of.)
        const float2 u = (floor((float2(n % 32, n / 32) + 0.5) / float2(32.0, 28.0) * half_) + 0.5) / half_;
        const float rz = seen_depth[0].Load(int3(u * float2(w, h), 0)).x, away = min(meters(rz), 1e4);
        const float3 p = in_frame(i, u, rz);
        if ((away >= 9999.0) != sky || !in_it(p.xy) || is_player(u, away))
            continue;
        const float is = min(meters(seen_depth[NonUniformResourceIndex(i)].Load(int3(p.xy * float2(w, h), 0)).x), 1e4);
        if (abs(is - p.z) > 0.15 * p.z + 0.2)
            continue;
        const float3 a = picture.SampleLevel(linearClamp, u, 0.0).rgb, b = seen_color[NonUniformResourceIndex(i)].SampleLevel(linearClamp, p.xy, 0.0).rgb;
        // (What is white in either says nothing.)
        if (max(max(a.r, max(a.g, a.b)), max(b.r, max(b.g, b.b))) > 0.96)
            continue;
        const float now = log(dot(as_light(a), 1.0 / 3.0)), then_ = log(dot(as_light(b), 1.0 / 3.0));
        // (How many: in the first too, by the thousand, which none of the sums come near.)
        sums += float4(now + 1000.0, then_, now * now, then_ * then_);
    }
    return sums;
}
// And this puts those together (`gains`: the sums).
float4 of_sums(int across)
{
    float4 sums = 0.0;
    float n = 0.0;
    [loop] for (int y = 0; y < 64; ++y)
    {
        float4 one = gains.Load(int3(across, y, 0));
        const float some = round(one.x / 1000.0);
        one.x -= 1000.0 * some;
        sums += one;
        n += some;
    }
    if (n < 24.0)
        return 0.0;
    sums /= n;
    // (By how far each spreads: a line laid through them would come out too flat, as no two are of quite the same place.)
    const float2 spread = sqrt(max(sums.zw - sums.xy * sums.xy, 0.0) + 0.02);
    const float power = clamp(spread.x / spread.y, 0.7, 1.4);
    return float4(exp(clamp(sums.x - power * sums.y, -2.0, 2.0)), power, 0.0, 1.0);
}
float4 gain(float4 pos : SV_Position) : SV_Target
{
    const int i = int(pos.x);
    if (i == 0)
        return 1.0;
    const float4 own = of_sums(i + (pos.y >= 1.0 ? 8 : 0)), other = of_sums(i + (pos.y >= 1.0 ? 0 : 8));
    return own.a > 0.0 ? own : other;
}
// To keep a frame (`crate::seen`): its colours, half as large, and its depth, the nearest about each place.
float4 keep_color(float4 pos : SV_Position) : SV_Target
{
    return picture.SampleLevel(linearClamp, pos.xy / size, 0.0);
}
float keep_depth(float4 pos : SV_Position) : SV_Target
{
    uint w, h;
    depths.GetDimensions(w, h);
    const float2 each = float2(w, h) / size;
    const int2 from = int2(floor((pos.xy - 0.5) * each)) - 1, to = int2(ceil((pos.xy + 0.5) * each));
    float near_ = 0.0;
    [loop] for (int y = from.y; y <= to.y; ++y)
        [loop] for (int x = from.x; x <= to.x; ++x)
        {
            const float z = depths.Load(int3(clamp(int2(x, y), int2(0, 0), int2(w, h) - 1), 0)).x;
            near_ = max(near_, inverted != 0u ? z : 1.0 - z);
        }
    return near_;
}
"#;

const VIEWS: u32 = 64;
/// The descriptors of each: the picture, its depth, the colours and depths of the frames kept, and their gains.
const EACH: u32 = 3 + 2 * crate::seen::SEEN as u32;
/// The bytes of the ways to those and of the ends, a constant buffer's.
const WAYS: usize = (64 * crate::seen::SEEN + 32).next_multiple_of(256);
const _: () = assert!(WAYS % 256 == 0);

/// What a draw is of.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Draws {
    Turned,
    /// What none of its frames showed of a picture MVFG made.
    Filled,
    /// How much brighter the frames kept would be now: sums over parts of them, and what those say.
    Sums,
    Gains,
    /// A frame's colours, and its depth, to be kept.
    Color,
    Depth,
}

struct Pass {
    /// The ways to the frames kept, for so many draws: mapped for good.
    _ways: ID3D12Resource,
    ways_gpu: u64,
    ways_cpu: usize,
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    next: AtomicU32,
    root: ID3D12RootSignature,
    made: Mutex<Vec<((Draws, i32), Option<ID3D12PipelineState>)>>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| Pass::new(device).inspect_err(|e| tracing::warn!("turning: no pictures between MVFG's: {e}")).ok()).as_ref()
}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Pass> {
        let range = D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: EACH,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: 0,
        };
        let params = [
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: 1, pDescriptorRanges: &range },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: 0, Num32BitValues: CONSTANTS },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_CBV,
                Anonymous: D3D12_ROOT_PARAMETER_0 { Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: 1, RegisterSpace: 0 } },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
        ];
        let sampler = D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
            MaxLOD: f32::MAX,
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            ..Default::default()
        };
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            NumStaticSamplers: 1,
            pStaticSamplers: &sampler,
            Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
        };
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        // SAFETY: the description points at the live parameters, range and sampler; the blob's bytes are used before it is
        // dropped; plain heap creation and queries.
        unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
            let views: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: EACH * VIEWS,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            let mut ways: Option<ID3D12Resource> = None;
            device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: WAYS as u64 * u64::from(VIEWS),
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_GENERIC_READ,
                None,
                &mut ways,
            )?;
            let ways = ways.ok_or_else(windows::core::Error::empty)?;
            let mut mapped = std::ptr::null_mut();
            ways.Map(0, None, Some(&mut mapped))?;
            Ok(Pass {
                ways_gpu: ways.GetGPUVirtualAddress(),
                ways_cpu: mapped as usize,
                _ways: ways,
                cpu: views.GetCPUDescriptorHandleForHeapStart().ptr,
                gpu: views.GetGPUDescriptorHandleForHeapStart().ptr,
                step: device.GetDescriptorHandleIncrementSize(kind),
                views,
                next: AtomicU32::new(0),
                root,
                made: Mutex::default(),
            })
        }
    }

    fn pipeline(&self, device: &ID3D12Device, draws: Draws, format: DXGI_FORMAT) -> Option<ID3D12PipelineState> {
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, pipeline)) = made.iter().find(|m| m.0 == (draws, format.0)) {
            return pipeline.clone();
        }
        let pipeline = self.make(device, draws, format).inspect_err(|e| tracing::warn!("turning: no pictures between MVFG's: {e}")).ok();
        made.push(((draws, format.0), pipeline.clone()));
        pipeline
    }

    fn make(&self, device: &ID3D12Device, draws: Draws, format: DXGI_FORMAT) -> windows::core::Result<ID3D12PipelineState> {
        use windows::core::s;
        let vs = crate::host::compile(SOURCE, s!("corner"), s!("vs_5_1"))?;
        let ps = match draws {
            Draws::Turned => s!("turned"),
            Draws::Filled => s!("filled"),
            Draws::Sums => s!("sum"),
            Draws::Gains => s!("gain"),
            Draws::Color => s!("keep_color"),
            Draws::Depth => s!("keep_depth"),
        };
        let ps = crate::host::compile(SOURCE, ps, s!("ps_5_1"))?;
        let code = |bytes: &[u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() };
        let mut blending = D3D12_BLEND_DESC::default();
        blending.RenderTarget[0].RenderTargetWriteMask = D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8;
        if draws == Draws::Filled {
            // (Not into its alpha.)
            let colors = D3D12_COLOR_WRITE_ENABLE_RED.0 | D3D12_COLOR_WRITE_ENABLE_GREEN.0 | D3D12_COLOR_WRITE_ENABLE_BLUE.0;
            blending.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D12_BLEND_SRC_ALPHA,
                DestBlend: D3D12_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D12_BLEND_OP_ADD,
                SrcBlendAlpha: D3D12_BLEND_ONE,
                DestBlendAlpha: D3D12_BLEND_ZERO,
                BlendOpAlpha: D3D12_BLEND_OP_ADD,
                RenderTargetWriteMask: colors as u8,
                ..Default::default()
            };
        }
        let mut targets = [DXGI_FORMAT_UNKNOWN; 8];
        targets[0] = format;
        // SAFETY: the description points at live data through the call.
        unsafe {
            device.CreateGraphicsPipelineState(&D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&self.root),
                VS: code(&vs[..]),
                PS: code(&ps[..]),
                BlendState: blending,
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                RTVFormats: targets,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            })
        }
    }
}

/// The programs compiled ahead, into the cache: at their first use, in a turn, the picture would stand.
pub(crate) fn warm() -> bool {
    use windows::core::s;
    let all = [s!("turned"), s!("filled"), s!("sum"), s!("gain"), s!("keep_color"), s!("keep_depth")];
    crate::host::compile(SOURCE, s!("corner"), s!("vs_5_1")).is_ok() && all.iter().all(|&ps| crate::host::compile(SOURCE, ps, s!("ps_5_1")).is_ok())
}

/// Whether what draws them is there for a buffer of `format`; the first call makes it.
pub(crate) fn ready(device: &ID3D12Device, format: DXGI_FORMAT) -> bool {
    pass(device).is_some_and(|pass| pass.pipeline(device, Draws::Turned, format).is_some())
}

/// Records into `list`, one of ours, the draw of `picture` turned on into all of `back`, a render target of `format`; both
/// textures readable by pixel shaders, as are those of the frames kept. False: nothing was drawn.
pub(crate) fn record(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    back: (&ID3D12Resource, DXGI_FORMAT),
    picture: (&ID3D12Resource, DXGI_FORMAT),
    depths: &ID3D12Resource,
    turned: &Turned,
) -> bool {
    draw(host, list, Draws::Turned, back, (Some(picture.0), picture.1), (depths, DXGI_FORMAT_R16_FLOAT), turned, &[])
}

/// The format and size of [`crate::seen::Plate::gains`], and of the sums before it.
pub(crate) const GAINS: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;
pub(crate) const GAINS_SIZE: [u32; 2] = [crate::seen::SEEN as u32, 2];
pub(crate) const SUMS: DXGI_FORMAT = DXGI_FORMAT_R32G32B32A32_FLOAT;
pub(crate) const SUMS_SIZE: [u32; 2] = [2 * crate::seen::SEEN as u32, 64];

/// Records into `list` how much brighter each frame kept would be in the light of the title's own `picture` of now, into that
/// one's `plate` ([`Views::from_own`]), whose textures are readable by pixel shaders before and after.
pub(crate) fn gains(host: &crate::host::Host, list: &ID3D12GraphicsCommandList, plate: &crate::seen::Plate, picture: (&ID3D12Resource, DXGI_FORMAT), mut from_own: Turned) {
    let (pixel, target) = (D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_RENDER_TARGET);
    for (draws, of, format, size) in [(Draws::Sums, &plate.sums, SUMS, SUMS_SIZE), (Draws::Gains, &plate.gains, GAINS, GAINS_SIZE)] {
        from_own.turn.size = size.map(|s| s as f32);
        // SAFETY: an open list; our textures, in those states.
        unsafe { list.ResourceBarrier(&[crate::host::transition(of, pixel, target)]) };
        draw(host, list, draws, (of, format), (Some(picture.0), picture.1), (&plate.depth, DXGI_FORMAT_R16_FLOAT), &from_own, &[]);
        // SAFETY: as above.
        unsafe { list.ResourceBarrier(&[crate::host::transition(of, target, pixel)]) };
    }
}

/// Where a picture of `size` whose two frames end so far in from its edges is to be filled, and `beside` the player, if there.
pub(crate) fn where_to_fill(ends: &[[f64; 2]; 4], beside: Option<[i32; 2]>, size: [u32; 2]) -> Vec<RECT> {
    let [w, h] = size.map(|s| s as i32);
    let far = |i: usize, long: i32| {
        let far = ends[i][0].max(ends[i][0] + ends[i][1] * f64::from(long));
        if far < 1.0 { 0 } else { (far as i32 + 8).min(size[usize::from(i >= 2)] as i32) }
    };
    let [left, right, top, bottom] = [far(0, h), far(1, h), far(2, w), far(3, w)];
    // (None twice: it is laid over by its share.)
    let (from, to) = (left, (w - right).max(left));
    let mut all = vec![
        RECT { left: 0, top: 0, right: left, bottom: h },
        RECT { left: to, top: 0, right: w, bottom: h },
        RECT { left: from, top: 0, right: to, bottom: top },
        RECT { left: from, top: (h - bottom).max(top), right: to, bottom: h },
    ];
    if let Some([a, b]) = beside {
        all.push(RECT { left: a.max(from), top, right: b.min(to), bottom: (h - bottom).max(top) });
    }
    all.retain(|r| r.left < r.right && r.top < r.bottom);
    all
}

/// Whether [`fill`] can draw into a picture of `format`, and [`keep`] keep one; the first call makes what does.
pub(crate) fn fills(device: &ID3D12Device, format: DXGI_FORMAT) -> bool {
    crate::mvfg::write_format(format) == format && pass(device).is_some_and(|pass| pass.pipeline(device, Draws::Filled, format).is_some())
}
pub(crate) fn keeps(device: &ID3D12Device, format: DXGI_FORMAT) -> bool {
    pass(device).is_some_and(|pass| {
        pass.pipeline(device, Draws::Color, format).is_some() && pass.pipeline(device, Draws::Sums, SUMS).is_some() && pass.pipeline(device, Draws::Gains, GAINS).is_some() && pass.pipeline(device, Draws::Depth, DXGI_FORMAT_R16_FLOAT).is_some()
    })
}

/// Records into `list` the draw of what the frames kept have over what is missing in a picture MVFG `made`, a render target of
/// `format` now; `depths`, its own, readable by pixel shaders. `ends`: how far in from its edges its two frames have it
/// ([`crate::mvfg::uncovered`]).
pub(crate) fn fill(host: &crate::host::Host, list: &ID3D12GraphicsCommandList, made: (&ID3D12Resource, DXGI_FORMAT), depths: &ID3D12Resource, mut turned: Turned, ends: &[[f64; 2]; 4], sharp: bool, places: &[RECT]) -> bool {
    turned.turn.seen |= if sharp { SHARP } else { 0 };
    turned.ends = rows(ends);
    draw(host, list, Draws::Filled, made, (None, made.1), (depths, DXGI_FORMAT_R16_FLOAT), &turned, places)
}

/// The size of what is kept of a frame of `size`: its colours, and its depth.
pub(crate) fn kept_sizes(size: [u32; 2]) -> [[u32; 2]; 2] {
    [size.map(|s| (s / 2).max(1)), size.map(|s| (s / 4).max(1))]
}

/// Records the draws of a frame into `plate`, whose textures are for its `size` ([`kept_sizes`]) and render targets now; the
/// frame's own readable by pixel shaders. Without `colors` only its depth.
pub(crate) fn keep(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    plate: &crate::seen::Plate,
    picture: (&ID3D12Resource, DXGI_FORMAT),
    depth: (&ID3D12Resource, DXGI_FORMAT),
    size: [u32; 2],
    depth_inverted: bool,
    colors: bool,
) -> bool {
    let picture = (Some(picture.0), picture.1);
    let of = |size: [u32; 2]| Turned {
        turn: Turn { to: [[0.0; 4]; 3], around: [0.0; 4], lens: [0.0; 4], size: size.map(|s| s as f32), depth_inverted: depth_inverted.into(), seen: 0 },
        seen: Vec::new(),
        ends: [[0.0; 4]; 2],
    };
    let [color, deep] = kept_sizes(size);
    (!colors || draw(host, list, Draws::Color, (&plate.color, picture.1), picture, depth, &of(color), &[]))
        && draw(host, list, Draws::Depth, (&plate.depth, DXGI_FORMAT_R16_FLOAT), picture, depth, &of(deep), &[])
}

fn draw(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    draws: Draws,
    (back, format): (&ID3D12Resource, DXGI_FORMAT),
    picture: (Option<&ID3D12Resource>, DXGI_FORMAT),
    depths: (&ID3D12Resource, DXGI_FORMAT),
    Turned { turn, seen, ends }: &Turned,
    // Only in these places; none: everywhere.
    places: &[RECT],
) -> bool {
    let Some(pass) = pass(&host.device) else { return false };
    let Some(pipeline) = pass.pipeline(&host.device, draws, format) else { return false };
    let target = host.rtv(0, Some(back), None);
    let at = pass.next.fetch_add(1, Relaxed) % VIEWS;
    let slot = at * EACH;
    let [width, height] = turn.size;
    let kept = |i: usize, color: bool| seen.get(i).map(|(plate, _)| if color { &plate.color } else { &plate.depth });
    let mut read = vec![picture, (Some(depths.0), depths.1)];
    read.extend((0..crate::seen::SEEN).map(|i| (kept(i, true), picture.1)));
    read.extend((0..crate::seen::SEEN).map(|i| (kept(i, false), DXGI_FORMAT_R16_FLOAT)));
    // (Not as they are drawn.)
    read.push(match draws {
        Draws::Sums => (None, GAINS),
        Draws::Gains => (seen.first().map(|(plate, _)| &plate.sums), SUMS),
        _ => (seen.first().map(|(plate, _)| &plate.gains), GAINS),
    });
    // SAFETY: an open list; the slots of our heap and buffer for this draw; live resources and objects (the pass's own live as
    // long as the process). No more ways than there is room for are written.
    unsafe {
        for (i, (of, format)) in read.into_iter().enumerate() {
            let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, ..Default::default() },
                },
            };
            let cpu = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + ((slot + i as u32) * pass.step) as usize };
            host.device.CreateShaderResourceView(of, Some(&view), cpu);
        }
        let ways = (pass.ways_cpu + at as usize * WAYS) as *mut [[f32; 4]; 4];
        for (i, (_, way)) in seen.iter().take(crate::seen::SEEN).enumerate() {
            ways.add(i).write_unaligned(*way);
        }
        ways.add(crate::seen::SEEN).cast::<[[f32; 4]; 2]>().write_unaligned(*ends);
        list.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        list.SetGraphicsRootSignature(&pass.root);
        list.SetPipelineState(&pipeline);
        list.SetGraphicsRootDescriptorTable(0, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu + u64::from(slot * pass.step) });
        list.SetGraphicsRoot32BitConstants(1, CONSTANTS, std::ptr::from_ref(turn).cast(), 0);
        list.SetGraphicsRootConstantBufferView(2, pass.ways_gpu + u64::from(at) * WAYS as u64);
        list.OMSetRenderTargets(1, Some(&target), false, None);
        list.RSSetViewports(&[D3D12_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: width, Height: height, MinDepth: 0.0, MaxDepth: 1.0 }]);
        list.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY(4));
        let whole = [RECT { left: 0, top: 0, right: width as i32, bottom: height as i32 }];
        for place in if places.is_empty() { &whole } else { places } {
            list.RSSetScissorRects(std::slice::from_ref(place));
            list.DrawInstanced(3, 1, 0, 0);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shows an even turn, MVFG's pictures every 16.7 ms, on beats `step` apart: when each was shown and where it looked.
    fn shown(step: Duration, speed: f64, busy: impl Fn(usize) -> bool) -> Vec<(f64, f64, bool)> {
        let start = Instant::now();
        let (every, mut beat, mut out) = (1.0 / 60.0, Beat::default(), Vec::new());
        let look = |k: usize| [k as f64 * every * speed, 0.0];
        let when = |k: usize| start + Duration::from_secs_f64(k as f64 * every);
        let (mut k, mut stands) = (0, Stands { look: look(0), at: start, shown: None });
        for tick in 0..20_000 {
            let now = start + Duration::from_micros(50 * tick);
            if now >= when(k + 1) {
                k += 1;
                stands = Stands { look: look(k), at: when(k), shown: None };
            }
            if let Do::Show(by) = beat.next(now, step, stands, Some((when(k + 1), look(k + 1))), busy(out.len()), Duration::ZERO, None) {
                out.push(((now - start).as_secs_f64(), stands.look[0] + by[0], stands.shown.is_none()));
                stands.shown = Some(by);
            }
        }
        out
    }

    /// A camera that turns evenly is seen to at every rate: the steps are even, and at each the camera is where it is by then.
    #[test]
    fn a_turn_is_shown_on_an_even_beat() {
        for hz in [90.0, 100.0, 120.0, 144.0, 200.0] {
            let out = shown(Duration::from_secs_f64(1.0 / hz), 2.0, |_| false);
            assert!((out.len() as f64 - hz).abs() <= 2.0, "{hz}: {}", out.len());
            for w in out[2..].windows(2) {
                assert!((w[1].0 - w[0].0 - 1.0 / hz).abs() < 1.2e-4, "{hz}: {w:?}");
            }
            assert!(out.iter().all(|(at, look, _)| (look - 2.0 * at).abs() < 3e-4), "{hz}");
            // None of MVFG's own is left out.
            assert!(out.iter().filter(|o| o.2).count() >= 59, "{hz}");
        }
    }

    /// With the card behind MVFG's own are still shown, and nothing between them.
    #[test]
    fn with_the_card_behind_only_mvfgs_own_are_shown() {
        let out = shown(Duration::from_millis(5), 2.0, |_| true);
        assert!(out.iter().all(|o| o.2) && (59..=61).contains(&out.len()), "{}", out.len());
    }

    /// Long calls make it slower and end it, one does not; short ones bring it back step by step, not at once.
    #[test]
    fn the_beat_goes_by_the_calls() {
        let (mut calls, mut now) = (Calls { mean: 3_000.0, level: FIRST, since: 0, rests: 0, climbs: 0, climbed: false, long: 0 }, 100_000_000);
        let mut call = |ms: &dyn Fn(usize) -> f64, seconds: f64| {
            let mut turned = 0;
            for _ in 0..(seconds * 60.0) as u32 {
                now += 16_667;
                turned += u32::from(calls.next(now, ms(calls.level) * 1e3));
            }
            (calls.level, turned)
        };
        assert_eq!(call(&|_| 3.0, 30.0), (FIRST, 0));
        assert_eq!(call(&|_| 50.0, 0.02).0, FIRST);
        assert_eq!(call(&|_| 0.5, 1.0).0, FIRST);
        assert_eq!(call(&|_| 0.5, 60.0).0, 0);
        assert_eq!(call(&|_| 12.0, 12.0).0, RESTS);
        assert_eq!(call(&|_| 4.0, 60.0).0, RESTS);
        // A card that bears the third of them alone: it finds it, and stays there nearly all the time.
        let bears = |level: usize| if level < 2 { 9.0 } else { 1.0 };
        call(&bears, 60.0);
        let (level, turned) = call(&bears, 600.0);
        assert!(level == 2 && turned <= 10, "{level} {turned}");
        // Now long, now short, second by second: hardly ever another way.
        let mut to_and_fro = |seconds: usize| (0..seconds).map(|n| call(&|_| if n % 2 == 0 { 12.0 } else { 1.0 }, 1.0).1).sum::<u32>();
        let turned = [to_and_fro(120), to_and_fro(600), to_and_fro(600)];
        println!("other beats in 2, 10 and 10 minutes: {turned:?}");
        assert!(turned[0] <= 10 && turned[1] <= 10 && turned[2] <= 6, "{turned:?}");
    }

    /// While the hand turns it, a picture goes by that; and right before MVFG's next none is shown between.
    #[test]
    fn it_goes_with_the_hand_and_leaves_room() {
        let (now, ms) = (Instant::now(), Duration::from_millis);
        let stands = |shown| Stands { look: [1.0, 0.0], at: now, shown };
        let coming = |after| Some((now + ms(after), [1.1, 0.0]));
        assert_eq!(Beat::default().next(now, ms(5), stands(None), coming(16), false, ms(3), Some((1.0, [0.03, 0.01]))), Do::Show([0.03, 0.01]));
        let half = Beat::default().next(now + ms(8), ms(5), stands(Some([0.0; 2])), coming(16), false, ms(3), Some((0.5, [0.03, 0.0])));
        assert!(matches!(half, Do::Show([by, _]) if (by - 0.04).abs() < 1e-9), "{half:?}");
        assert_eq!(Beat::default().next(now + ms(14), ms(5), stands(Some([0.0; 2])), coming(16), false, ms(3), None), Do::Wait(ms(5)));
    }

    /// A camera that stands: each picture once, at its time.
    #[test]
    fn a_camera_that_stands_has_no_beat() {
        let out = shown(Duration::from_millis(5), 0.0, |_| false);
        assert!(out.iter().all(|o| o.2 && o.1 == 0.0) && (59..=61).contains(&out.len()));
        assert!(out.iter().enumerate().all(|(k, o)| (o.0 - k as f64 / 60.0).abs() < 1.2e-4));
    }

    /// A picture shown late looks where the camera is by then, but never where the next one does.
    #[test]
    fn a_late_picture_is_turned_on_for_it() {
        let at = Instant::now();
        let ms = Duration::from_millis;
        let stands = Stands { look: [0.1, 0.0], at, shown: None };
        let coming = Some((at + ms(16), [0.14, 0.0]));
        let by = |late| stands.late(at + ms(late), coming).map_or(0.0, |by| by[0]);
        assert!((by(4) - 0.01).abs() < 1e-9 && (by(12) - 0.03).abs() < 1e-9 && (by(20) - 0.034).abs() < 1e-9, "{} {}", by(4), by(12));
        assert_eq!(stands.late(at + ms(4), None), None);
        assert_eq!(stands.late(at + ms(4), Some((at + ms(16), [0.1, 0.0]))), None);
        assert_eq!(stands.late(at + ms(4), Some((at + ms(16), [2.0, 0.0]))), None);
    }

    /// Over a gap the camera goes on, slower, and neither past the picture that comes nor past the hand; without a gap, a turn or
    /// the hand nothing is shown again.
    #[test]
    fn over_a_gap_the_camera_goes_on() {
        let (at, ms) = (Instant::now(), |v: f64| Duration::from_secs_f64(v / 1e3));
        let mut gap = Gap { at, by: [0.0; 2], went: [0.04, -0.01], step: ms(16.0), again: 0 };
        let hand = [0.2, -0.1];
        assert!(matches!(gap.next(at + ms(16.0), hand, None), Do::Wait(_)));
        let mut last = 0.0;
        for t in [24.0, 36.0] {
            let Do::Show(by) = gap.next(at + ms(t), hand, None) else { panic!("{t}") };
            assert!(by[0] > last && by[0] < 0.04 && by[1] <= 0.0 && by[1] > -0.01, "{by:?}");
            last = by[0];
            (gap.by, gap.again) = (by, gap.again + 1);
        }
        assert_eq!(gap.next(at + ms(90.0), hand, None), Do::Rest);
        // The hand has stopped, or turned back; or the next one is about to come; or it hardly turned.
        let gap = Gap { at, by: [0.0; 2], went: [0.04, 0.0], step: ms(16.0), again: 0 };
        assert_eq!(gap.next(at + ms(24.0), [0.0; 2], None), Do::Rest);
        assert_eq!(gap.next(at + ms(24.0), [-0.1, 0.0], None), Do::Rest);
        assert_eq!(gap.next(at + ms(24.0), [0.005, 0.0], None), Do::Show([0.005, 0.0]));
        assert_eq!(gap.next(at + ms(24.0), hand, Some(at + ms(24.5))), Do::Rest);
        assert_eq!(Gap { went: [0.001, 0.0], ..gap }.next(at + ms(24.0), hand, None), Do::Rest);
        // (Turned on already as it was shown: never back.)
        assert_eq!(Gap { by: [0.03, 0.0], ..gap }.next(at + ms(24.0), hand, None), Do::Rest);
    }

    /// Nothing known of the next picture: the one that stands is shown once more at the most, and never turned back.
    #[test]
    fn without_a_next_picture_it_rests() {
        let (now, mut beat) = (Instant::now(), Beat::default());
        let ms = Duration::from_millis;
        let stands = |shown| Stands { look: [0.0; 2], at: now, shown };
        assert_eq!(beat.next(now, ms(5), stands(None), Some((now + ms(16), [0.1, 0.0])), false, Duration::ZERO, None), Do::Show([0.0; 2]));
        let by = [0.03, 0.0];
        assert_eq!(beat.next(now + ms(5), ms(5), stands(Some(by)), None, false, Duration::ZERO, None), Do::Rest);
    }

    /// Turned back over what a frame kept has, a picture has all to its edges; on past all of them it ends as far in as it is
    /// turned past the one that reaches farthest.
    #[test]
    fn at_the_edges_it_ends_where_the_frames_kept_end() {
        let near = 0.1;
        let to_clip: M4 = [[1.19, 0.0, 0.0, 0.0], [0.0, 2.12, 0.0, 0.0], [0.0, 0.0, 0.0, -1.0], [0.0, 0.0, near, 0.0]];
        let from_clip = crate::mvfg::inverse(&to_clip).unwrap();
        // Turned to the left by `angle`.
        let eye = |angle: f64| {
            let (s, c) = angle.sin_cos();
            let to_world = [[c, 0.0, -s, 0.0], [0.0, 1.0, 0.0, 0.0], [s, 0.0, c, 0.0], [0.0, 0.0, 0.0, 1.0]];
            crate::seen::Eye { to_world, from_world: crate::mvfg::inverse(&to_world).unwrap(), to_clip, from_clip }
        };
        let past = |by: f64, kept: &[f64]| {
            let ways: Vec<_> = kept.iter().map(|&angle| eye(by).to(&eye(angle))).collect();
            let ends = end_at(eye(0.0).to(&eye(by)), ways.iter(), [2560, 1440], true).map(|line| line[0] + line[1] * 720.0);
            (ends[0].max(ends[1]), ends[2].max(ends[3]))
        };
        let bare = past(0.1, &[0.0]).0;
        assert!((150.0..300.0).contains(&bare), "{bare}");
        // Kept on both sides: all is there, to either.
        assert!(past(0.1, &[0.0, 0.2, -0.2]).0 < 1.0 && past(-0.1, &[0.0, 0.2, -0.2]).0 < 1.0);
        // One that reaches half as far: about half is missing. One that looks quite elsewhere is no help.
        let half = past(0.1, &[0.0, 0.05]).0;
        assert!((0.35 * bare..0.75 * bare).contains(&half), "{half} {bare}");
        assert!((past(0.1, &[0.0, 1.5]).0 - bare).abs() < 1.0);
    }

    /// What is far away goes across the picture as the camera turns, and what the camera goes round does not.
    #[test]
    fn a_dear_search_is_in_fewer_frames() {
        let after = |mut n: u32, us: u32| { for _ in 0..20 { n = looked_in_by(n, us) } n };
        assert_eq!(after(8, 2500), 3);
        assert_eq!(after(3, 200), 8);
        assert_eq!(after(5, 900), 5);
    }

    #[test]
    fn a_picture_turns_about_what_the_camera_goes_round() {
        let (sx, sy, near) = (1.19f64, 2.12f64, 0.1f64);
        let to_clip: M4 = [[sx, 0.0, 0.0, 0.0], [0.0, sy, 0.0, 0.0], [0.0, 0.0, 0.0, -1.0], [0.0, 0.0, near, 0.0]];
        let from_clip: M4 = [[1.0 / sx, 0.0, 0.0, 0.0], [0.0, 1.0 / sy, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0 / near], [0.0, 0.0, -1.0, 0.0]];
        let around = [-0.4, 0.2, -3.0];
        let views = Views { looks: vec![[1.0, 0.3]], lacks: vec![], around, to_clip, from_clip, planes: [0.1, 1e7], depth_inverted: true, ends: vec![], seen: vec![] };
        let turn = views.turn(0, [0.01, 0.0], [2560, 1440]).unwrap().turn;
        let goes = |v: [f64; 3]| {
            let clip = [sx * v[0], sy * v[1], near, -v[2]].map(|c| (c / -v[2]) as f32);
            let c = turn.to.map(|m| (0..4).map(|i| m[i] * clip[i]).sum::<f32>());
            [(c[0] / c[2] - clip[0]) * 1280.0, (c[1] / c[2] - clip[1]) * 720.0]
        };
        let stands = goes(around);
        assert!(stands[0].abs() < 0.05 && stands[1].abs() < 0.05, "{stands:?}");
        // (To the left: the world goes to the right, by 0.01 of a radian less what the look up takes.)
        let far = goes([0.0, 0.0, -1000.0]);
        assert!((12.0..16.0).contains(&far[0]), "{far:?}");
    }
}
