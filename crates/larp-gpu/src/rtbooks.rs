//! The title's records of its ray-tracing scene, left out where nothing reads them
//! (`LARP_RT_BOOKS`, on; `0` writes them as before).
//!
//! Render phase 78 writes the frame's scene down object by object: which geometry, material, light
//! and mask each has. Its GPU work is left out already on a host without ray tracing
//! (`crate::scenepass`); the records stayed. With the switch the phase is told at its own question
//! that no scene is there, and nobody else is: the same question picks the light programs elsewhere.
//! `apps/larp` places the three calls; here are the choice and the counts.
//!
//! What the phase writes besides its records, and why it may go:
//! - Three bit fields of material sets in use. A set nobody marked is thrown out only when nothing
//!   but the table holds it, and each object holds its own; the marks cover what the records of the
//!   frame use, and there are none.
//! - Requests for pictures of far trees, only with a setting of the scene that no code of the title
//!   turns on. Seen on nevertheless, it is counted and said.
//!
//! The choice is made once, before the first world. From left out to written it can change, once, and never
//! back: the tables are filled anew each frame, but a list of light meshes and old material records would
//! outlive a change the other way. So it is with our own rays (`crate::swrt`), which do not run under the
//! simple light: with that light at the start the records are left out until the normal one is asked for
//! ([`Turn`]). Rays that end by themselves in a run change nothing: the records stay.
//!
//! `LARP_RT_BOOKS_NEAR=1` (off by default) is for where our own rays do read them: the phase then writes down only the
//! objects near the camera, of every set by the same test ([`Reach`], [`nearest`]). The rays look no farther than 24 m. Light meshes are left out as
//! with `LARP_RT_BOOKS=1`: the update copies those the phase has no record of anew each frame. Batched geometry stays
//! the title's, and so do the objects' numbers and rooms, which other work of the frame writes. Should the rays say that walls are missing, all objects are written down again for the rest
//! of the run ([`Holes`]); only the title's light counts its rays, so it takes `LARP_SWRT_LIGHT=title`.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed};

/// What holds where `LARP_RT_BOOKS` is not set.
const DEFAULT: bool = true;

/// Whether `LARP_RT_BOOKS` asks for it: `1`, or nothing set and [`DEFAULT`] (a second level is planned, not built).
fn asked_from(value: Option<&str>) -> bool {
    value.map_or(DEFAULT, |v| v.trim() == "1")
}

/// `LARP_RT_BOOKS`: the records are to be left out where nothing reads them.
pub fn asked() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED.get_or_init(|| {
        let value = std::env::var("LARP_RT_BOOKS").ok();
        let asked = asked_from(value.as_deref());
        if let Some(v) = value.filter(|v| !asked && !matches!(v.trim(), "" | "0")) {
            tracing::warn!("ray-tracing scene's records: LARP_RT_BOOKS={v:?} is not known (0 or 1): written as before");
        }
        asked
    })
}

/// `LARP_RT_BOOKS_NEAR=1`.
pub fn near_asked() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED.get_or_init(|| is_one("LARP_RT_BOOKS_NEAR"))
}

/// Whether the phase is to be handed the near objects only: asked for, and nothing but our own rays may read the records.
pub fn near_only() -> bool {
    static ONLY: OnceLock<bool> = OnceLock::new();
    // (The host is known a little before it is settled whose light the rooms have.)
    if !near_asked() || !crate::scenepass::is_host_known() || !crate::swrttitle::settled() || HOLE.load(Relaxed) {
        return false;
    }
    *ONLY.get_or_init(|| {
        let uncounted = (!crate::swrttitle::on()).then_some("nothing would see it if a wall were missing: the rays are counted with LARP_SWRT_LIGHT=title alone");
        let others = other_readers().or(uncounted);
        match others {
            Some(why) => tracing::warn!("ray-tracing scene's records: all objects, LARP_RT_BOOKS_NEAR=1 does nothing: {why}"),
            None => tracing::info!("ray-tracing scene's records: only of objects near the camera (LARP_RT_BOOKS_NEAR=1)"),
        }
        others.is_none()
    })
}

/// Who may read the records beside our own rays, once the host is known.
pub(crate) fn other_readers() -> Option<&'static str> {
    Readers { structures: crate::rt::structures_wanted(), ..Readers::default() }.first().or_else(asked_for)
}

/// A hole in the tree, by the rays of rooms' probes: more than half of them leave it, twice in a row over some seconds. In a furnished
/// house one in seventy does; with the house gone, by a wrong distance, seven in eight did.
#[derive(Default)]
struct Holes {
    times: u32,
}
impl Holes {
    /// `rays` and those that `left`, a frame.
    fn seen(&mut self, rays: u64, left: u64) -> bool {
        // (Too few say nothing.)
        if rays >= 1000 {
            self.times = if left * 2 > rays { self.times + 1 } else { 0 };
        }
        self.times >= 2
    }
}
static HOLE: AtomicBool = AtomicBool::new(false);
/// The counts of some seconds of rooms' rays, a frame.
pub(crate) fn rays_left(rays: u64, left: u64) {
    static HOLES: std::sync::Mutex<Holes> = std::sync::Mutex::new(Holes { times: 0 });
    if near_only() && HOLES.lock().unwrap_or_else(|e| e.into_inner()).seen(rays, left) && !HOLE.swap(true, Relaxed) {
        tracing::error!(rays, left, "ray-tracing scene's records: LARP_RT_BOOKS_NEAR=1 is off for the rest of this run and all objects are written down again: most of the rooms' rays left the tree, so walls may be missing");
    }
}

/// How near an object must come to be written down, and how far one that is may go before it is dropped (metres from the
/// camera to its ball). Our tree ends at 24 m: what lies between is the time a thing has to be told, read, wait for its panes
/// and be built, up to two seconds; so at speed both grow by two seconds' way. (In a house most of what the title has stands within
/// 24 m all the same: of 2,655 instances about the couch 752, 809 within 28 m, 969 within 40.)
pub struct Reach {
    ahead: f32,
    last: Option<[f32; 3]>,
    /// Behind a rest: how far it has opened again.
    open: f32,
}
const COMES: f32 = 28.0;
const GOES: f32 = 6.0;
const AHEAD: f32 = 2.0;
const AHEAD_MOST: f32 = 60.0;
/// Behind a rest the nearest come first, the others over the next frames.
const OPENS: f32 = 10.0;
const OPENS_BY: f32 = 6.0;
impl Reach {
    pub const fn new() -> Reach {
        Reach { ahead: 0.0, last: None, open: f32::INFINITY }
    }
    /// The records were left out until now ([`Rest`]).
    pub fn opens(&mut self) {
        self.open = OPENS;
    }
    /// The two distances for the camera at `at`, `seconds` after the frame before. They grow at once and fall slowly.
    pub fn next(&mut self, at: [f32; 3], seconds: f32) -> (f32, f32) {
        let way = self.last.replace(at).map_or(0.0, |l| (0..3).map(|k| (at[k] - l[k]).powi(2)).sum::<f32>().sqrt());
        let speed = way / seconds.max(0.001);
        let ahead = if speed.is_finite() { (AHEAD * speed).min(AHEAD_MOST) } else { AHEAD_MOST };
        self.ahead = ahead.max(self.ahead * (1.0 - seconds.clamp(0.0, 1.0) * 0.5));
        let comes = COMES + self.ahead;
        if self.open < comes {
            let open = self.open;
            self.open += OPENS_BY;
            return (open, open + GOES);
        }
        self.open = f32::INFINITY;
        (comes, comes + GOES)
    }
}

/// A thing whose ball is smaller than this is smaller than what our tree takes (`crate::swrt`, 0.3 m), so it is not written down.
pub const SMALL_BALL: f32 = 0.15;

/// Whether an object stands in an interior, by the word it has for that (`RtObject::location` in `larp-game`).
pub fn of_a_room(location: u32) -> bool {
    location as u16 as i16 >= 0
}

/// `LARP_RT_BOOKS_REST=1` beside `LARP_RT_BOOKS_NEAR=1`: where nothing that belongs to an interior is near, no room can be lit by our rays,
/// and the phase is handed one object of each list, no more. Nothing else of the title's hears of it: what is dropped is dropped as
/// behind somebody who walks away, and comes again as before somebody who comes near. The tree is then built anew, so a room wakes it
/// from farther off than the tree reaches.
pub struct Rest {
    alone: f32,
    rests: bool,
}
/// So long after the last thing of a room was near.
const ALONE: f32 = 5.0;
/// So much farther than a thing is dropped does one of a room wake it.
pub const WAKES: f32 = 10.0;
impl Rest {
    pub const fn new() -> Rest {
        Rest { alone: 0.0, rests: false }
    }
    /// Before a frame's walks, `seconds` after the one before, in which something of a `room` was near or not.
    pub fn next(&mut self, room: bool, seconds: f32) -> bool {
        self.alone = if room { 0.0 } else { self.alone + seconds.clamp(0.0, 0.5) };
        self.rests = self.alone > ALONE;
        self.rests
    }
}
impl Default for Rest {
    fn default() -> Self {
        Rest::new()
    }
}
/// Whether it is asked for and may be: not where the street has rays of its own.
pub fn rests() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| is_one("LARP_RT_BOOKS_REST")) && !crate::swrtstreet::on()
}
pub fn rested() {
    NEAR[7].fetch_add(1, Relaxed);
}

/// `LARP_RT_BOOKS_NEAR_LOG=1`: one frame in ten seconds says how far off and how large the objects of each set are. Not for timing.
pub fn bands_due() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    if !*ON.get_or_init(|| is_one("LARP_RT_BOOKS_NEAR_LOG")) {
        return false;
    }
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let due = last.is_none_or(|l| l.elapsed() >= std::time::Duration::from_secs(10));
    if due {
        *last = Some(std::time::Instant::now());
    }
    due
}
/// An object as measured: how far its ball begins, the ball's radius, whether it is of a room.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ball {
    pub away: f32,
    pub radius: f32,
    pub room: bool,
}
const BANDS: [f32; 6] = [24.0, 28.0, 32.0, 40.0, 48.0, 70.0];
const SIZES: [f32; 6] = [0.3, 1.0, 3.0, 10.0, 30.0, 100.0];
/// By band and size: how many. The last of each is all beyond.
fn table(balls: &[Ball]) -> [[u32; 7]; 7] {
    let mut t = [[0; 7]; 7];
    for b in balls {
        let of = |v: f32, limits: &[f32; 6]| limits.iter().position(|&l| v <= l).unwrap_or(6);
        t[of(b.away, &BANDS)][of(2.0 * b.radius, &SIZES)] += 1;
    }
    t
}
/// `over`: objects the title passes over; `large`: those of its second list.
pub fn bands(set: usize, balls: &[Ball], over: usize, handed: [u32; 2], (comes, goes): (f32, f32)) {
    let rows: Vec<String> = table(balls).iter().zip(BANDS.iter().map(|b| format!("to {b} m")).chain(["beyond".to_owned()])).map(|(row, band)| format!("{band} {row:?}")).collect();
    tracing::info!(
        "ray-tracing scene's records: set {set:#x}, objects by how far off their ball begins, each by its size (to 0.3, 1, 3, 10, 30, 100 m across, larger): {}; \
         {} of all are of rooms; {over} passed over by the title; handed over {} and {} of the interior's large ones, near to {comes:.0} m, kept to {goes:.0}",
        rows.join("; "), balls.iter().filter(|b| b.room).count(), handed[0], handed[1]
    );
}
impl Default for Reach {
    fn default() -> Self {
        Reach::new()
    }
}

/// An object of a set as its list has it: the object's address, then two words of the title's.
pub type Entry = [u64; 3];

/// Puts all of `all` into `out`, those near first, in their order, and gives how many those are: at least one, as the title
/// takes a list without any for a world without a scene. `distance`: of an object (None: the title passes it over); `was`: the
/// objects near the last time. Behind the near ones all others follow: whoever reads the list meanwhile with the old count
/// meets nothing but objects. None where an entry is empty, at which the title's walk ends: the list is then its own.
pub fn nearest(all: &[Entry], (comes, goes): (f32, f32), was: &Kept, mut distance: impl FnMut(u64) -> Option<f32>, out: &mut Vec<Entry>, others: &mut Vec<Entry>) -> Option<usize> {
    out.clear();
    others.clear();
    if all.iter().any(|e| e[0] == 0) {
        return None;
    }
    for &e in all {
        // (A distance that is no number is no reason to leave a thing out.)
        let near = distance(e[0]).is_some_and(|d| d.is_nan() || d <= comes || (d <= goes && was.contains(&e[0])));
        if near { &mut *out } else { &mut *others }.push(e);
    }
    let near = out.len().max(1).min(all.len());
    out.append(others);
    Some(near)
}

/// Objects by their address.
pub type Kept = std::collections::HashSet<u64, std::hash::BuildHasherDefault<ByAddress>>;
#[derive(Default)]
pub struct ByAddress(u64);
impl std::hash::Hasher for ByAddress {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u64(u64::from(b));
        }
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0 ^ n >> 4).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29);
    }
}

/// Of the near lists since the last window line: walks, objects, those handed over, and the nanoseconds of choosing them and
/// of the title's walk over them; walks over a whole list; sets in which something else stood when they were put back.
static NEAR: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
pub fn not_put_back() {
    NEAR[6].fetch_add(1, Relaxed);
}
pub fn near_counted(objects: usize, handed: usize, choosing: std::time::Duration, walk: std::time::Duration) {
    for (n, v) in NEAR.iter().zip([1, objects as u64, handed as u64, choosing.as_nanos() as u64, walk.as_nanos() as u64]) {
        n.fetch_add(v, Relaxed);
    }
}
pub fn whole_counted() {
    NEAR[5].fetch_add(1, Relaxed);
}

/// Who may need the scene's records.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Readers {
    /// The host builds ray-tracing structures (`crate::rt::structures_wanted`).
    structures: bool,
    /// Our own rays (`LARP_SWRT`) run here and walk the records.
    own_rays: bool,
    /// `LARP_RT_RESOLVES=1`: the shading of hits reads them.
    resolves: bool,
    /// `LARP_RT_PHASE=run`: the title's own pass over them.
    pass: bool,
}

impl Readers {
    fn first(self) -> Option<&'static str> {
        [
            (self.structures, "the host builds ray-tracing structures"),
            (self.own_rays, "LARP_SWRT traces through them"),
            (self.resolves, "LARP_RT_RESOLVES=1 shades hits with them"),
            (self.pass, "LARP_RT_PHASE=run works through them"),
        ]
        .into_iter()
        .find_map(|(needs, why)| needs.then_some(why))
    }
}

pub(crate) fn is_one(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| v.trim() == "1")
}

/// Why the scene's records are needed for the whole run, as far as the variables say it (before there is a
/// device; whether `LARP_SWRT` comes to anything is known only with one).
pub fn asked_for() -> Option<&'static str> {
    let readers = Readers {
        structures: false,
        own_rays: false,
        resolves: is_one("LARP_RT_RESOLVES"),
        pass: crate::scenepass::mode() == crate::scenepass::Mode::Run,
    };
    readers.first()
}

/// Why the scene's records are needed, `None` when nothing reads them. The one place for every
/// reason: whatever comes to read the records (rays of ours for the light cache, say) is added
/// here. Asked once the host device is made.
fn scene_needed(rays: Rays) -> Option<&'static str> {
    Readers { structures: crate::rt::structures_wanted(), own_rays: rays == Rays::Run, ..Readers::default() }.first().or_else(asked_for)
}

/// Whether our own rays read the records in this run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rays {
    /// Not asked for, not on this card, or ended already.
    Never,
    Run,
    /// Once the normal light is asked for.
    UnderTheOtherLight,
}

/// `on`: they run on this card; `simple`: the simple light is asked for and drawn.
fn rays_from(on: bool, ended: bool, simple: bool) -> Rays {
    match (on && !ended, simple) {
        (false, _) => Rays::Never,
        (true, false) => Rays::Run,
        (true, true) => Rays::UnderTheOtherLight,
    }
}

fn rays() -> Rays {
    // (The host is known while its device is still being made. That is waited for here: `on` keeps its first answer,
    // which hangs on the card's memory and waves.)
    if !crate::swrt::wanted() || crate::host::host().is_none() {
        return Rays::Never;
    }
    rays_from(crate::swrt::on(), crate::swrt::ended(), crate::lighting::simple_for_now())
}

/// Who may read the records though the host traces nothing, for the log's line of all such switches.
pub fn may_be_read_by() -> Option<&'static str> {
    asked_for().or_else(|| if crate::swrt::wanted() { reads(crate::host::host().is_some(), rays()) } else { None })
}
/// Where our rays are asked for, which with their set is so on cards too where they never run. `known`: the host is there.
fn reads(known: bool, rays: Rays) -> Option<&'static str> {
    match (known, rays) {
        (true, Rays::Never) => None,
        (false, _) => Some("LARP_SWRT may read them, see its line"),
        (true, _) => Some("our rays read them (LARP_SWRT)"),
    }
}

/// Whether the host builds ray-tracing structures; `None` until the graphics device is known.
pub fn host_traces() -> Option<bool> {
    crate::scenepass::is_host_known().then(crate::rt::structures_wanted)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    /// Not to be told yet: the title's way, and asked again.
    Later,
    /// The title's way for the whole run.
    Keep(&'static str),
    LeaveOut,
    /// Left out until the normal light is asked for.
    LeaveOutUnderSimple,
}

/// The choice where the host is known or not, the scene the title asks for holds objects
/// (`filled`) or not, `rays` says whether our own read the records and `needed` who does.
fn choose(host_known: bool, filled: bool, rays: impl FnOnce() -> Rays, needed: impl FnOnce(Rays) -> Option<&'static str>) -> Choice {
    match (host_known, filled) {
        (false, false) => Choice::Later,
        (false, true) => Choice::Keep("a world was there before the graphics device was known"),
        (true, _) => {
            let rays = rays();
            let out = if rays == Rays::UnderTheOtherLight { Choice::LeaveOutUnderSimple } else { Choice::LeaveOut };
            needed(rays).map_or(out, Choice::Keep)
        }
    }
}

/// From left out to written, in an order in which nobody meets half of it: one run of phase 78 is told one thing
/// for all its sets, and the update lists light meshes only behind a whole run. (It looks each up in the phase's
/// table, and copies the mesh anew each frame where it is not there.)
struct Turn {
    /// The records are written again, for the rest of the run.
    back: AtomicBool,
    /// What this run of the phase was told at its first call: 0 for nothing yet, [`WHOLE`] or [`OUT`].
    phase: AtomicU8,
    /// The phase has written them once since.
    written: AtomicBool,
}
const WHOLE: u8 = 1;
const OUT: u8 = 2;

impl Turn {
    const fn new() -> Turn {
        Turn { back: AtomicBool::new(false), phase: AtomicU8::new(0), written: AtomicBool::new(false) }
    }

    /// Whether `choice` leaves the records out now; `simple`: the simple light is still asked for and drawn.
    fn out(&self, choice: Choice, simple: impl FnOnce() -> bool) -> bool {
        match choice {
            Choice::LeaveOut => true,
            Choice::LeaveOutUnderSimple => {
                if !self.back.load(Relaxed) && !simple() && !self.back.swap(true, Relaxed) {
                    tracing::info!(
                        "ray-tracing scene's records: written again from here on, for the rest of the run: the normal \
                         light is asked for, under which our own rays read them"
                    );
                }
                !self.back.load(Relaxed)
            }
            Choice::Later | Choice::Keep(_) => false,
        }
    }

    /// What a call of phase 78 is told: `out` at the first of its run, the same at the others.
    fn told(&self, out: bool) -> bool {
        match self.phase.load(Relaxed) {
            0 => {
                self.phase.store(if out { OUT } else { WHOLE }, Relaxed);
                out
            }
            told => told == OUT,
        }
    }

    /// The run of the phase is behind its last call.
    fn over(&self) {
        if self.phase.swap(0, Relaxed) == WHOLE && self.back.load(Relaxed) {
            self.written.store(true, Relaxed);
        }
    }

    /// Whether the update's light meshes are left out, the records being left `out` or not.
    fn unlisted(&self, out: bool) -> bool {
        out || (self.back.load(Relaxed) && !self.written.load(Relaxed))
    }
}

static TURN: Turn = Turn::new();

/// Phase 78 is at the pass that would build from its records: behind all its calls here, once in each run of it.
pub fn phase_over() {
    TURN.over();
}

/// Whether the run of phase 78 that is at that pass was told that no scene is there.
pub(crate) fn told_nothing() -> bool {
    TURN.phase.load(Relaxed) == OUT
}

/// Whether the records are left out, at a call of phase 78 for a scene that holds objects or not (`filled`).
pub fn left_out(filled: bool) -> bool {
    asked() && TURN.told(TURN.out(choice(filled), crate::lighting::simple_for_now))
}

/// Whether a scene's light meshes are left out, at the update's call for it.
pub fn light_meshes_left_out(filled: bool) -> bool {
    asked() && TURN.unlisted(TURN.out(choice(filled), crate::lighting::simple_for_now))
}

/// Decided once.
fn choice(filled: bool) -> Choice {
    static DECIDED: OnceLock<Choice> = OnceLock::new();
    if let Some(&choice) = DECIDED.get() {
        return choice;
    }
    let choice = choose(crate::scenepass::is_host_known(), filled, rays, scene_needed);
    if choice == Choice::Later {
        return choice;
    }
    *DECIDED.get_or_init(|| {
        match choice {
            // (Asked for by hand and not to be had is worth a warning; by itself it is as it should be.)
            Choice::Keep(why) if larp_core::switch::is_set("LARP_RT_BOOKS") => {
                tracing::warn!("ray-tracing scene's records: written as before, LARP_RT_BOOKS=1 does nothing: {why}")
            }
            Choice::Keep(why) => tracing::info!("ray-tracing scene's records: written as before: {why}"),
            Choice::LeaveOutUnderSimple => tracing::info!(
                "ray-tracing scene's records: left out (LARP_RT_BOOKS=1) until the normal light is asked for: our own \
                 rays do not run under the simple one; phase 78 is told that no scene is there, and its light meshes \
                 are not copied"
            ),
            _ => tracing::info!(
                "ray-tracing scene's records: left out (LARP_RT_BOOKS=1): nothing on this host reads them; phase 78 is \
                 told that no scene is there, and its light meshes are not copied"
            ),
        }
        choice
    })
}

/// What was left out, since the last window line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Left {
    /// A scene with objects, told to be absent.
    Scene,
    /// The objects it held.
    Objects,
    /// A scene's list of batched geometry.
    Batched,
    /// A scene's list of light meshes.
    LightMeshes,
    /// A list of light meshes that was not empty: the title's function ran.
    LightMeshesRan,
    /// A scene that would have asked for pictures of far trees.
    TreePictures,
}

static LEFT: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// Counts `n` of `what`.
pub fn counted(what: Left, n: u64) {
    LEFT[what as usize].fetch_add(n, Relaxed);
}

/// The window's line.
pub(crate) fn window(frames: f64) {
    let [scenes, objects, batched, meshes, ran, trees] = std::array::from_fn(|i| LEFT[i].swap(0, Relaxed) as f64 / frames.max(1.0));
    if near_asked() {
        let other = NEAR[6].swap(0, Relaxed);
        let rested = NEAR[7].swap(0, Relaxed) as f64 / frames.max(1.0);
        let [walks, objects, handed, choosing, walk, whole] = std::array::from_fn(|i| NEAR[i].swap(0, Relaxed) as f64 / frames.max(1.0));
        tracing::info!(
            "ray-tracing scene's records (LARP_RT_BOOKS_NEAR=1): a frame: {walks:.2} sets walked over for near objects, {handed:.0} of {objects:.0} objects handed over, chosen in \
             {:.3} ms, walked in {:.3} ms; {whole:.2} walks over a whole set; {rested:.2} with no room near (LARP_RT_BOOKS_REST=1); \
             {meshes:.2} lists of light meshes a frame left out, {ran:.2} made after all; {other} times something else stood in the set when it was put back",
            choosing / 1e6, walk / 1e6
        );
    }
    if !asked() {
        return;
    }
    tracing::info!(
        "ray-tracing scene's records (LARP_RT_BOOKS=1), per frame: {scenes:.2} scenes of {objects:.0} objects told to be \
         absent, {batched:.2} lists of batched geometry and {meshes:.2} of light meshes left out, {ran:.2} of light \
         meshes made after all"
    );
    if trees > 0.0 {
        tracing::warn!(
            "ray-tracing scene's records (LARP_RT_BOOKS=1): {trees:.2} scenes a frame would have asked for pictures of \
             far trees: those may come late"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rays_that_never_run_are_no_reason() {
        assert_eq!(reads(true, Rays::Never), None, "asked for on a card that cannot, or has ray tracing");
        assert!(reads(true, Rays::Run).is_some() && reads(true, Rays::UnderTheOtherLight).is_some() && reads(false, Rays::Never).is_some());
    }

    #[test]
    fn one_asks_for_it_and_so_does_nothing_set() {
        assert!(asked_from(Some("1")) && asked_from(Some(" 1 ")));
        assert_eq!(asked_from(None), DEFAULT);
        for off in [Some(""), Some("0"), Some("2"), Some("on")] {
            assert!(!asked_from(off), "{off:?}");
        }
    }

    /// The near ones first and in their order, all others behind them; one that comes at 40 m stays until 48; never none.
    #[test]
    fn the_near_objects_come_first_and_none_is_lost() {
        let away = [100.0f32, 39.0, 44.0, 47.9, 48.1, 5.0, f32::NAN, 0.0];
        let all: Vec<Entry> = (0..away.len() as u64).map(|k| [(k + 1) * 16, k, 7 * k]).collect();
        // (The last is one the title passes over.)
        let distance = |o: u64| (o != 8 * 16).then(|| away[o as usize / 16 - 1]);
        let (mut out, mut others) = (Vec::new(), Vec::new());
        let mut of = |was: &[u64], all: &[Entry]| nearest(all, (40.0, 48.0), &was.iter().map(|k| (k + 1) * 16).collect(), distance, &mut out, &mut others).map(|n| (n, out.iter().map(|e| e[1]).collect::<Vec<_>>()));
        assert_eq!(of(&[], &all), Some((3, vec![1, 5, 6, 0, 2, 3, 4, 7])));
        assert_eq!(of(&[0, 2, 3, 4, 7], &all), Some((5, vec![1, 2, 3, 5, 6, 0, 4, 7])));
        assert_eq!(of(&[], &all[..1]), Some((1, vec![0])), "one is handed over although it is far");
        assert_eq!(of(&[], &[]), Some((0, vec![])));
        assert_eq!(of(&[], &[all[1], [0; 3], all[5]]), None, "the title's walk ends at an empty entry");
        assert_eq!(nearest(&all, (40.0, 48.0), &Kept::default(), distance, &mut out, &mut others), Some(3));
        assert!(out.iter().all(|e| e[2] == 7 * e[1] && e[0] == 16 * (e[1] + 1)), "the title's words stay with their object");
    }

    /// Standing, 28 and 34 m; at 20 m a second two seconds' way more, at once, and slowly back; a jump has an end.
    #[test]
    fn the_reach_grows_with_speed() {
        let mut r = Reach::new();
        assert_eq!(r.next([5.0, 0.0, 0.0], 0.05), (28.0, 34.0));
        let (comes, goes) = r.next([6.0, 0.0, 0.0], 0.05);
        assert!((comes - 68.0).abs() < 0.01 && (goes - comes - 6.0).abs() < 0.01);
        let slower = r.next([6.0, 0.0, 0.0], 0.05).0;
        assert!((65.0..68.0).contains(&slower), "{slower}");
        assert_eq!(r.next([9000.0, 0.0, 0.0], 0.05).0, 88.0);
        assert_eq!(r.next([f32::NAN; 3], 0.05).0, 88.0);
        for _ in 0..400 {
            r.next([1.0; 3], 0.05);
        }
        assert!(r.next([1.0; 3], 0.05).0 < 28.1);
        // Behind a rest from the nearest on.
        r.opens();
        let opened: Vec<f32> = (0..5).map(|_| r.next([1.0; 3], 0.05).0.round()).collect();
        assert_eq!(opened, [10.0, 16.0, 22.0, 28.0, 28.0]);
    }

    /// Five seconds without a room, and only then; a room near ends it with the next frame.
    #[test]
    fn it_rests_where_no_room_is_near() {
        let mut r = Rest::new();
        assert!((0..250).all(|_| !r.next(true, 0.02)));
        let after = (1..).find(|_| r.next(false, 0.02)).unwrap();
        assert!((249..253).contains(&after), "{after}");
        assert!((0..1000).all(|_| r.next(false, 0.02)));
        assert!(!r.next(true, 0.02) && !r.next(false, 0.02));
        // (A pause of the game is no way walked.)
        assert!(!r.next(false, 3600.0));
        // The low half is the interior's number; -1, and any below 0, is outdoors.
        assert!(of_a_room(0) && of_a_room(0x0003_0012) && !of_a_room(u32::MAX) && !of_a_room(0x0000_FFFF) && !of_a_room(0x0001_8000));
    }

    #[test]
    fn the_objects_stand_in_their_bands() {
        let ball = |away, radius| Ball { away, radius, room: false };
        let t = table(&[ball(-3.0, 4.0), ball(24.0, 0.1), ball(27.0, 0.4), ball(90.0, 90.0), ball(f32::NAN, 1.0)]);
        assert_eq!((t[0][3], t[0][0], t[1][1], t[6][6], t[6][2]), (1, 1, 1, 1, 1));
        assert_eq!(t.iter().flatten().sum::<u32>(), 5);
    }

    /// Each reader alone keeps the records.
    #[test]
    fn every_reader_keeps_the_records() {
        assert_eq!(Readers::default().first(), None);
        for readers in [
            Readers { structures: true, ..Default::default() },
            Readers { own_rays: true, ..Default::default() },
            Readers { resolves: true, ..Default::default() },
            Readers { pass: true, ..Default::default() },
        ] {
            assert!(readers.first().is_some(), "{readers:?}");
        }
    }

    /// The counts of the pair on the second PC: the furnished house, and the same with the house gone.
    #[test]
    fn a_house_that_is_gone_is_seen() {
        let mut holes = Holes::default();
        assert!((0..100).all(|_| !holes.seen(22_033, 304)));
        // A look out of a wide door, once; and hardly any rays.
        assert!(!holes.seen(20_000, 12_000) && !holes.seen(20_000, 9_000) && !holes.seen(20_000, 12_000));
        assert!(!holes.seen(20_000, 100));
        assert!((0..9).all(|_| !holes.seen(200, 200)));
        assert!(!holes.seen(21_148, 18_493) && holes.seen(21_148, 18_493));
    }

    /// Before the host is known an empty scene is no choice, and one with objects is a no for the
    /// run; afterwards the readers decide, whatever the scene holds.
    #[test]
    fn the_choice_falls_before_the_first_world() {
        let early = || -> Rays { panic!("asked before the device is there") };
        assert_eq!(choose(false, false, early, |_| None), Choice::Later);
        assert!(matches!(choose(false, true, early, |_| None), Choice::Keep(_)));
        for filled in [false, true] {
            assert_eq!(choose(true, filled, || Rays::Never, |_| None), Choice::LeaveOut);
            assert_eq!(choose(true, filled, || Rays::Never, |_| Some("hits")), Choice::Keep("hits"));
        }
    }

    /// `LARP_SWRT` keeps the records only where its rays run; under the simple light they wait for the normal one.
    #[test]
    fn our_rays_keep_the_records_only_where_they_run() {
        let of = |on, ended, simple| {
            choose(true, false, || rays_from(on, ended, simple), |rays| Readers { own_rays: rays == Rays::Run, ..Default::default() }.first())
        };
        for simple in [false, true] {
            assert_eq!(of(false, false, simple), Choice::LeaveOut, "not on this card");
            assert_eq!(of(true, true, simple), Choice::LeaveOut, "ended before the first world");
        }
        assert!(matches!(of(true, false, false), Choice::Keep(_)));
        assert_eq!(of(true, false, true), Choice::LeaveOutUnderSimple);
        assert_eq!(choose(true, false, || Rays::UnderTheOtherLight, |_| Some("hits")), Choice::Keep("hits"), "another reader");
    }

    /// The normal light is asked for in the middle of a run of phase 78: that run ends as it began, the next is whole,
    /// and only behind it light meshes are listed. The simple light again changes nothing.
    #[test]
    fn the_records_come_back_whole_and_stay() {
        let turn = Turn::new();
        let out = |simple: bool| turn.out(Choice::LeaveOutUnderSimple, || simple);
        for _ in 0..3 {
            assert!(turn.told(out(true)) && turn.told(out(true)) && turn.unlisted(out(true)));
            turn.over();
        }
        assert!(turn.told(out(true)));
        assert!(turn.told(out(false)), "one answer for a run of the phase");
        assert!(turn.unlisted(out(false)), "no list ahead of the records");
        turn.over();
        assert!(turn.unlisted(out(false)), "that run wrote none");
        assert!(!turn.told(out(false)) && !turn.told(out(false)) && turn.unlisted(out(false)));
        turn.over();
        assert!(!turn.unlisted(out(false)));
        assert!(!turn.told(out(true)) && !turn.unlisted(out(true)), "never back");
    }

    /// Where the light has no say it is not asked, and light meshes are listed from the start where records are kept.
    #[test]
    fn a_choice_for_the_run_does_not_ask_for_the_light() {
        let turn = Turn::new();
        let light = || -> bool { panic!("asked for the light") };
        assert!(turn.out(Choice::LeaveOut, light));
        for kept in [Choice::Later, Choice::Keep("rays")] {
            assert!(!turn.unlisted(turn.out(kept, light)), "{kept:?}");
        }
    }
}
