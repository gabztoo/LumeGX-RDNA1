//! Our own rays on a card without ray tracing (`LARP_SWRT=1`, off by default; on trial): a tree of the static geometry about
//! the camera, built on the processor and walked by a compute program of ours, for the light of rooms. What the camera does
//! not see gives the probes' rays there no light of their own; with the tree such a ray knows the surface it meets.
//!
//! - **The geometry** is the title's own list of it. Render phase 78 keeps the frame's ray-tracing scene also where the host
//!   has no ray tracing: the records of its structures with their build inputs, and the top levels' instance arrays, all
//!   written on the processor. The one function that would hand them to the builder is left out there (`crate::scenepass`);
//!   its hook tells them here ([`scene`]), and nothing of the title's is changed or run for it.
//! - **What is taken:** structures that are not built again and again (`shape`, [`Heard`]), where an instance's mask is one the title's own probe rays
//!   meet ([`MASK`]). A structure's
//!   vertices are read when it is first wanted, from the system copy of the title's streamed buffers.
//! - **A thread of ours** ([`Work`]) does the rest: which instances are near ([`REACH`]), the trees of their structures,
//!   made once and kept in one buffer on the card of [`pool_bytes`], the top level over them at most every [`EVERY`].
//! - **To the card:** the thread writes into upload memory ([`Chunk`]); the probes' pass records the copies, in the order
//!   they were made, ahead of its rays (`crate::screenprobes`, `rays`). Bytes a tree on the card can still name are not
//!   used again before a tree without them has been handed over ([`Work::limbo`]).
//! - **What is told anew** under another name, or was given back in between, is known by its triangles and has the tree they had
//!   ([`Laid`]): that of a structure that is gone is kept for [`SHELF`] rounds, named by nothing, while there is room.
//!
//! - **How far it is whole** ([`Stand`]): the tree is built from the camera outwards, and says up to which distance nothing is
//!   missing. The rays start when that is [`STARTS`], and until then all is as without them; each ends where that ball does.
//! - **Panes** let rays through: the title's own record of a geometry's material says which those are ([`Asked`]). Cloth stops them.
//! - **Finely made things** are drawn to a grid of 4 cm (`trim`), and two triangles with an edge in common are four corners.
//!
//! `LARP_SWRT_PLAIN` (names with commas: `trim`, `pairs`, `panes`, `shelf`) leaves these out, to compare. `LARP_SWRT_MB`: the buffer ([`pool_bytes`]). `LARP_SWRT_VIEW`: every five seconds the tree is compared with the picture's depth and a
//! line says how much of the picture agrees; a folder there also gets the two as pictures.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

pub(crate) mod atonce;
mod colour;
#[cfg(test)]
pub(crate) const RUNS_AT: u64 = colour::RUNS_AT;
#[cfg(test)]
mod replay;
mod ring;
mod whole;
mod shape;
pub(crate) mod tree;
mod trim;

pub use colour::PaintAt;
use shape::{Not, Raw, Read, Shape, read, read_all};
use tree::{Box3, V, Way};

/// How far from the camera an instance's box may begin, and a ray's reach (metres).
const REACH: f32 = 24.0;
/// The instance mask of the title's own rays for the screen probes (its trace program's three searches for the nearest
/// surface): they pass through an instance with none of these bits.
const MASK: u32 = 0xDA;
/// Rounds until a structure that could not be read is tried again.
const AGAIN: u64 = 40;
/// The same for its first tries: what was just listed has its memory a few frames later. Until these are over it is a gap in the tree.
const AGAIN_SOON: u64 = 4;
const TRIES: u8 = 10;
/// Things with no side as long as this are left out.
const SMALL: f32 = 0.3;
/// The top level: its place in the buffer behind the header, the bytes kept for both, its most instances.
pub(crate) const TOP_AT: u64 = 64;
pub(crate) const TOP_BYTES: u64 = 1 << 20;
const MOST: usize = 3400;
/// Where the tree over what moves lies ([`Work::top`]), a node over it and the one of what stands still first.
const MOVES_AT: u64 = colour::RUNS_AT - (256 << 10);
/// So far the camera may be from where the tree over what stands still is about: what a ray knows ends at the reach from there.
const DRIFTS: f32 = 1.0;
/// Maps and sets asked many times in a round, by numbers of ours.
type Few<K, V> = HashMap<K, V, crate::host::FastHash>;
type Set<K> = HashSet<K, crate::host::FastHash>;
/// The least time between two top levels, and what the thread spends on structures between them.
const EVERY: Duration = Duration::from_millis(50);
const SPELL: Duration = Duration::from_millis(30);
/// The least time between rounds until the tree is whole to [`HURRIES`] metres.
const EVERY_AT_FIRST: Duration = Duration::from_millis(33);
const HURRIES: f32 = 8.0;
/// Triangles read for their box and not built yet, at most.
const FRESH: usize = 16 << 20;
const FRESH_AT_ONCE: usize = 64 << 20;
/// Upload memory: a chunk's bytes, and how many there are.
const CHUNK: usize = 2 << 20;
const CHUNKS: usize = 6;
/// How many while all is wanted at once ([`atonce`]): a whole tree goes up in one list.
const CHUNKS_AT_ONCE: usize = 24;
/// What the thread spends on a round then: less than the frame that waits for it.
const SPELL_AT_ONCE: Duration = Duration::from_millis(80);
/// How long a scene told is gone over again for the frame that waits.
const AGAIN_FOR: Duration = Duration::from_millis(250);
/// The most structures known.
const KNOWN: usize = 40_000;

/// What `LARP_SWRT` asks for: nothing, our rays (`1`), or those on a card with the memory for them (`auto`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Switch {
    No,
    Yes,
    Auto,
}
impl Switch {
    fn of(v: Option<&str>) -> Switch {
        match v.map(str::trim) {
            Some("1") => Switch::Yes,
            Some("auto") => Switch::Auto,
            _ => Switch::No,
        }
    }
    /// Whether a card of so many MB (0: not known) gets them.
    fn on_card(self, mb: u64) -> bool {
        self == Switch::Yes || (self == Switch::Auto && mb >= CARD_MB)
    }
}
/// The least card, in MB, that `auto` takes: those of 6 GB are over their budget without the tree.
const CARD_MB: u64 = 7_000;
fn switch() -> Switch {
    Switch::of(crate::lightset::var("LARP_SWRT").as_deref())
}
/// Whether the variables ask for our rays, before there is a device to say whether they run.
pub(crate) fn wanted() -> bool {
    switch() != Switch::No
}

/// Whether the card can run their programs, as the host device said when it was made ([`card`]).
static CARD: OnceLock<bool> = OnceLock::new();
/// The host device is made: before it is there for all to ask.
pub(crate) fn card(caps: &crate::caps::Caps) {
    let _ = CARD.set(walks(caps));
}
/// Whether our rays run: asked for, and only where the host has none of its own.
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    if let Some(&on) = ON.get() {
        return on;
    }
    if !wanted() {
        return *ON.get_or_init(|| false);
    }
    // The host's device first, and not inside the answer: while it is made it settles what our rays do ([`card`],
    // `crate::swrttitle::settle`) and asks here itself. Inside, it would wait for this very answer, and nothing would go on.
    if CARD.get().is_none() {
        crate::host::host();
    }
    *ON.get_or_init(|| {
        let on = !larp_shader::emit::host_ray_queries() && crate::screenprobes::lights();
        let card = crate::card_memory_mb();
        if on && !switch().on_card(card) {
            tracing::info!(card_mb = card, least_mb = CARD_MB, "software rays: LARP_SWRT=auto leaves them out: the card has too little memory for them (1 asks for them all the same)");
            return false;
        }
        // (Their programs ask for waves of 32 lanes; half on, the trace would leave to them what nobody then does.)
        let able = crate::screenprobes::rays_built() && CARD.get().is_some_and(|able| *able);
        if on && !able {
            // (Asked for by the set of switches alone it is no fault of anybody's; its own line says so.)
            if larp_core::switch::is_set("LARP_SWRT") {
                tracing::warn!("software rays: LARP_SWRT does nothing here: the card has no waves of 32 lanes with shader model 6.6, or this build has no programs for them");
            }
            return false;
        }
        if on {
            tracing::info!(reach = REACH, mb = pool_bytes() >> 20, "software rays: on (LARP_SWRT): rays of rooms' probes that reach nothing on screen walk a tree of our own");
            if whole::on() {
                tracing::info!("software rays: the tree has all that the title's own scene has, near and far (LARP_SWRT_WHOLE; 0: 24 m about the camera)");
            }
        } else {
            tracing::info!("software rays: LARP_SWRT does nothing here: the host has ray tracing, or the probes are not lit by us");
        }
        on
    })
}

/// Why they do not run where they are asked for, for the log.
pub(crate) fn why_not() -> Option<&'static str> {
    if switch() == Switch::No || on() {
        None
    } else if larp_shader::emit::host_ray_queries() {
        Some("ray tracing is in use")
    } else if !crate::screenprobes::lights() {
        Some("the light of the screen probes is not ours")
    } else if !switch().on_card(crate::card_memory_mb()) {
        Some("the card has too little memory")
    } else {
        Some("the card has no waves of 32 lanes with shader model 6.6, or this build has no programs for them")
    }
}

/// Whether a card can run their programs: shader model 6.6 and waves of 32 lanes.
fn walks(caps: &crate::caps::Caps) -> bool {
    // (The tests' software device: its programs are those for waves of 4, `crate::rootbounds::guard`.)
    #[cfg(test)]
    if crate::rootbounds::guard::on() {
        return true;
    }
    caps.shader_model >= 0x66 && caps.wave_lanes.is_some_and(|(least, most)| (least..=most).contains(&32))
}

/// Whether a stand-in for light our rays now find stays on (`LARP_SWRT_KEEP`, names with commas): `day`, `hits`.
pub(crate) fn keeps(name: &str) -> bool {
    static KEPT: OnceLock<String> = OnceLock::new();
    let kept = KEPT.get_or_init(|| {
        let v = std::env::var("LARP_SWRT_KEEP").unwrap_or_default();
        if on() {
            tracing::info!(keep = v.trim(), "software rays: what counted the same light twice beside them is off, but for what LARP_SWRT_KEEP names (day, hits)");
        }
        v
    });
    kept.split(',').any(|v| v.trim() == name)
}

/// Whether a part of the tree's making is left out, to compare (`LARP_SWRT_PLAIN`, names with commas): `trim`, `pairs`, `panes`, `shelf`.
fn plain(name: &str) -> bool {
    static PLAIN: OnceLock<String> = OnceLock::new();
    let plain = PLAIN.get_or_init(|| {
        let v = std::env::var("LARP_SWRT_PLAIN").unwrap_or_default();
        if !v.trim().is_empty() {
            tracing::info!(plain = v.trim(), "software rays: the tree is made without what LARP_SWRT_PLAIN names (trim, pairs, panes, shelf)");
        }
        v
    });
    plain.split(',').any(|v| v.trim() == name)
}

/// The buffer's bytes (`LARP_SWRT_MB`, 16 to 256; for the whole scene, `whole`, 96 or 128, and no more than that): 48 MB, 64 with the street's table in it; with nothing drawn together 96, 80 on a card
/// of less than 8 GB, and 16 more with the street.
fn pool_bytes() -> u64 {
    static BYTES: OnceLock<u64> = OnceLock::new();
    *BYTES.get_or_init(|| {
        std::env::var("LARP_SWRT_MB").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or_else(|| if whole::on() { whole::own_mb(crate::card_memory_mb()) } else { own_mb(crate::card_memory_mb(), !plain("trim"), crate::swrtstreet::bytes() != 0) }).clamp(16, if whole::on() { whole::MOST_MB } else { 256 }) << 20
    })
}
/// By the card's memory in MB: a furnished flat's structures take 60 to 65 MB, which 80 hold ([`room_of`]) and 64 did not; `trimmed`
/// 26 to 30. `street`: its table of 4.25 MB lies in it too; out of the 48 it left structures of a house by the water without room.
fn own_mb(card: u64, trimmed: bool, street: bool) -> u64 {
    let own = if trimmed {
        48
    } else if card >= CARD_MB {
        96
    } else {
        80
    };
    own + if street { 16 } else { 0 }
}
/// What a buffer of `pool` bytes has for structures: all but the top level, the light kept and a sixteenth, for the gaps
/// between them.
fn room_of(pool: u64) -> u64 {
    (pool - TOP_BYTES - kept_bytes()) / 16 * 15
}
/// How much a thing `long` metres along its longest side and `distance` off counts for the light, more the larger: where not all have room,
/// first what is within [`REACH`], by how large it looks from the camera, then what is only driven up to, likewise. `made`: it is there, and
/// gives way only to what counts clearly more.
fn rank(long: f32, distance: f32, made: bool) -> f32 {
    let looks = long / distance.max(1.0) * if made { 1.4 } else { 1.0 };
    looks.min(999.0) + if distance <= REACH { 1000.0 } else { 0.0 }
}
/// Of the pieces of the buffer, one behind the other (bytes, and the rank of what lies there, below 0 for nothing), those to clear for
/// `len` bytes in one: the row whose highest rank is the least, and below `rank`.
fn row_for(pieces: &[(u64, f32)], len: u64, rank: f32) -> Option<std::ops::Range<usize>> {
    let mut best: Option<(f32, u64, std::ops::Range<usize>)> = None;
    for from in 0..pieces.len() {
        let (mut have, mut most, mut gone) = (0, -1.0f32, 0);
        for (k, &(bytes, r)) in pieces.iter().enumerate().skip(from) {
            if r >= rank {
                break;
            }
            (have, most, gone) = (have + bytes, most.max(r), gone + if r < 0.0 { 0 } else { bytes });
            if have >= len {
                if best.as_ref().is_none_or(|b| (most, gone) < (b.0, b.1)) {
                    best = Some((most, gone, from..k + 1));
                }
                break;
            }
        }
    }
    best.map(|b| b.2)
}
/// Which of the structures wanted, by their bytes and what counts most first, there is room for in `room`: one too large leaves the next in.
fn fitting(sizes: impl Iterator<Item = u64>, mut room: u64) -> Vec<bool> {
    sizes
        .map(|s| {
            let fits = s <= room;
            room -= if fits { s } else { 0 };
            fits
        })
        .collect()
}
/// The bytes of a tree over so many triangles, about, until it has been built once.
fn bytes_of(triangles: u32, trimmed: bool) -> u64 {
    (u64::from(triangles) * if trimmed { 40 } else { 68 } + 256).next_multiple_of(256)
}
/// System memory for triangles whose own memory may be another's later ([`Known::held`]).
const HELD: usize = 128 << 20;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// What the title tells.

/// Where the title keeps its ray-tracing scene, as addresses (`larp_game::hooks::RtScene` in the image).
#[derive(Clone, Copy, Debug)]
pub struct SceneAt {
    /// The title's record of a cube of its own, which it makes once at the start: its names stand at +8 and +24.
    pub own: usize,
    /// The heads of the two kinds of records' tables, each with one for either set, and the number of the frame's set.
    pub tables: [usize; 2],
    pub set: usize,
    /// The look-up in each: (table, out: group and place, key).
    pub find: [usize; 2],
    /// The list of the frame's objects whose structure is to be made.
    pub list: usize,
    /// The camera's place, twice: within its sector, and whole.
    pub camera: [usize; 2],
    /// Where the address of the frame's material records stands, and their count (16 bits).
    pub materials: [usize; 2],
    /// Where the address of the objects' records stands, and how many the frame took of them (16 bits).
    pub objects: [usize; 2],
    /// What the materials are made of.
    pub paint: PaintAt,
    /// Where the address of the table of bones' matrices stands (48 bytes each).
    pub bones: usize,
}

/// A structure the title would have built: the names instances may call it by, and what it is made of.
struct Named {
    names: [u64; 2],
    shape: Shape,
}
enum Told {
    /// As the title's records have it, not looked at yet: its names, its inputs.
    Listed([u64; 2], Raw),
    Structure(Named),
    /// One not taken: its names, why, its build's flags and geometries.
    Not([u64; 2], Not, [u32; 2]),
    /// How the bones of the structure of that name stand now.
    Posed(u64, Vec<shape::Pose>),
    /// How somebody's parts of that name stand in this frame ([`shape::Part`]).
    Parts(u64, Vec<Way>),
    /// One the title may move, for the log: its names, and what it is.
    Mover([u64; 2], Mover),
    /// Which geometries of the structure of that name let rays through, by their number.
    Panes(u64, Vec<bool>),
    /// The title's records of its geometries' materials.
    Materials(u64, Vec<colour::Record>),
    /// Memory given back: names in it are none any more.
    Gone(u64, u64),
}
/// What the log says of a structure whose build allows updates.
#[derive(Clone, Copy)]
struct Mover {
    /// The title's kind of it ([`kind_word`]).
    kind: u32,
    geometries: u32,
    /// Triangles of its first geometry.
    triangles: u32,
    /// Why it is left out; none: taken at rest.
    out: Option<&'static str>,
}
/// How the title moves a structure's vertices, by the low four bits of its record (0x143260DB0): 0 and 1 are things, the others
/// have programs of their own.
fn kind_word(kind: u32) -> &'static str {
    match kind {
        0 | 1 => "thing",
        2 => "vehicle",
        3 | 9 | 10 => "tree",
        4 => "cable",
        5 => "rope",
        6 | 7 => "person or animal",
        _ => "other",
    }
}
/// Which of what the title moves by its vertices is in the tree all the same, each with a switch of its own.
#[derive(Clone, Copy, Default)]
struct Moving {
    /// Cloth, bedding and other things, as their models stand at rest (`LARP_SWRT_CLOTH=1`).
    cloth: bool,
    /// Vehicles, likewise: without their dents (`LARP_SWRT_CARS=1`).
    cars: bool,
    /// People and animals, each as a plain standing shape of its size (`LARP_SWRT_PEOPLE=1`).
    people: bool,
    /// Trees, cables and ropes, those too that the title makes on the card once (the crossed cards of far trees).
    trees: bool,
}
impl Moving {
    fn takes(self, kind: u32) -> bool {
        match kind {
            0 | 1 => self.cloth,
            2 => self.cars,
            6 | 7 => self.people,
            // (Trees, cables, ropes: they sway about how their model stands.)
            3 | 4 | 5 | 9 | 10 => self.trees,
            _ => false,
        }
    }
    fn any(self) -> bool {
        self.cloth || self.cars || self.people
    }
}
fn moving() -> Moving {
    static ON: OnceLock<Moving> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = |name: &str| crate::lightset::var(name).is_some_and(|v| v.trim() == "1");
        // (Where every probe has its own rays each frame, `LARP_SWRT_EVERY`, nothing kept trails behind what moves: there they are in.)
        let every = crate::swrtevery::wanted() != 0 || whole::on();
        let body = |name: &str| std::env::var_os(name).map_or(every, |_| on(name));
        let m = Moving { cloth: on("LARP_SWRT_CLOTH") || (whole::on() && crate::lightset::var("LARP_SWRT_CLOTH").is_none()), trees: whole::on(), cars: body("LARP_SWRT_CARS"), people: body("LARP_SWRT_PEOPLE") };
        if m.any() {
            tracing::info!(cloth = m.cloth, cars = m.cars, people = m.people, "software rays: what the game moves by its vertices is in the tree: things (LARP_SWRT_CLOTH) and vehicles (LARP_SWRT_CARS) as they are at rest, people and animals (LARP_SWRT_PEOPLE) as plain standing shapes");
        }
        m
    })
}
/// Whether things are read in the pose their bones have, not at rest (`LARP_SWRT_POSED=1`, with `LARP_SWRT_CLOTH=1`).
fn posed() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = moving().cloth && crate::lightset::var("LARP_SWRT_POSED").is_some_and(|v| v.trim() == "1");
        if on {
            tracing::info!("software rays: such things are read as their bones stand (LARP_SWRT_POSED=1)");
        }
        on
    })
}
/// Whether people and animals stand in the tree by their parts, each where its bone has it in this frame, and not as one plain standing shape
/// (`LARP_SWRT_PARTS`, on with all of the scene; 0: the plain shape).
fn in_parts() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| whole::on() && moving().people && larp_core::switch::on_or("LARP_SWRT_PARTS", true))
}
/// The bones whose places the title's thread is to copy in each frame, by the structure's name; and whether our thread has others.
static PARTS: Mutex<BTreeMap<u64, Arc<[shape::Part]>>> = Mutex::new(BTreeMap::new());
static PARTS_NEWS: AtomicBool = AtomicBool::new(false);
/// A thing's bones are looked at once in so many frames, and it is read again at most once in so many rounds.
const POSES_EVERY: u64 = 32;
const POSED_AGAIN: u64 = 20;
/// Things read again for their pose in one round.
const POSED_MOST: u32 = 4;
static POSED: AtomicU64 = AtomicU64::new(0);
/// Whether what changed its place is told to the rays (`LARP_SWRT_MOVED=1`, [`moved`]).
fn tells_moved() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_SWRT_MOVED").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!("software rays: where a door, a vehicle or somebody moved is told to the rays (LARP_SWRT_MOVED=1)");
        }
        on
    })
}
/// Places where something moved, not taken yet: the middle in the world and the radius of a ball about the thing where it was and
/// where it is.
static MOVED: Mutex<Vec<[f32; 4]>> = Mutex::new(Vec::new());
/// As many are kept, and told at once, the nearest to the camera of a round.
pub(crate) const MOVED_MOST: usize = 16;
/// What moved since this was last asked, for the surfaces about it to be traced first; empty without `LARP_SWRT_MOVED=1`.
#[allow(dead_code)] // (Asked by the rays' pass once it spends rays on them.)
pub(crate) fn moved() -> Vec<[f32; 4]> {
    std::mem::take(&mut *lock(&MOVED))
}
/// A thing has moved where a side of its box is so far from where it was last told (metres).
const MOVES_BY: f32 = 0.05;
/// Of one structure's instances, by their boxes in the world (`was` as last told, `now`): the balls about those that moved. A box with
/// no other left to have come from is new, not moved: what is only read in, or goes, is not told. `was` is then as told.
fn moved_of(was: &mut Vec<Box3>, now: &[Box3]) -> Vec<[f32; 4]> {
    let off = |a: &Box3, b: &Box3| (0..3).map(|k| (a.lo[k] - b.lo[k]).abs().max((a.hi[k] - b.hi[k]).abs())).fold(0.0, f32::max);
    let mut left = std::mem::take(was);
    let mut others = Vec::new();
    for b in now {
        match left.iter().position(|a| off(a, b) <= MOVES_BY) {
            Some(i) => was.push(left.swap_remove(i)),
            None => others.push(*b),
        }
    }
    let mut out = Vec::new();
    for b in others {
        if let Some(i) = (0..left.len()).min_by(|&i, &k| off(&left[i], &b).total_cmp(&off(&left[k], &b))) {
            let a = left.swap_remove(i);
            let ball = |lo: V, hi: V| -> [f32; 4] {
                let half: V = std::array::from_fn(|k| (hi[k] - lo[k]) / 2.0);
                [lo[0] + half[0], lo[1] + half[1], lo[2] + half[2], half.iter().map(|v| v * v).sum::<f32>().sqrt()]
            };
            let (lo, hi): (V, V) = (std::array::from_fn(|k| a.lo[k].min(b.lo[k])), std::array::from_fn(|k| a.hi[k].max(b.hi[k])));
            // (Far from where it was: two places, not all there is between.)
            let (one, from, to) = (ball(lo, hi), ball(a.lo, a.hi), ball(b.lo, b.hi));
            if one[3] <= from[3] + to[3] { out.push(one) } else { out.extend([to, from]) }
        }
        was.push(b);
    }
    out
}
/// Whether the tree says of which geometry of the title's build each triangle is (`LARP_SWRT_NUMBERS=1`; the layout is `tree`'s):
/// always where the title lights what is met, whose colours go by it (`colour`).
pub(crate) fn numbered() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_SWRT_NUMBERS").is_ok_and(|v| v.trim() == "1") || crate::swrttitle::on();
        if on {
            tracing::info!("software rays: the tree says of which geometry each triangle is (LARP_SWRT_NUMBERS=1)");
        }
        on
    })
}
#[derive(Clone)]
struct Tops {
    /// Instance arrays: address and count.
    arrays: Vec<(u64, u32)>,
    /// What stood in them, where the frames behind this one have none of their own (`crate::rthold`).
    held: Option<Vec<Arc<Vec<u8>>>>,
    cameras: [V; 2],
    /// The objects' rooms, by the number instances call them by (none: not asked for).
    rooms: Option<Vec<u16>>,
}

impl Tops {
    /// The bytes of array `i`.
    fn array(&self, i: usize) -> Option<std::borrow::Cow<'_, [u8]>> {
        if let Some(held) = &self.held {
            return held.get(i).map(|b| b.as_slice().into());
        }
        let (at, count) = self.arrays[i];
        let mut b = vec![0u8; count as usize * INSTANCE];
        crate::host::read_title(at as *const u8, &mut b).then_some(b.into())
    }
    /// The same, in `copy` where they are read.
    fn array_in<'a>(&'a self, i: usize, copy: &'a mut Vec<u8>) -> Option<&'a [u8]> {
        if let Some(held) = &self.held {
            return held.get(i).map(|b| b.as_slice());
        }
        let (at, count) = self.arrays[i];
        copy.resize(count as usize * INSTANCE, 0);
        crate::host::read_title(at as *const u8, copy).then_some(copy)
    }
    /// The same scene about where the camera is now: the instances' places are about it.
    fn about(&self, cameras: [V; 2]) -> Tops {
        let by: V = std::array::from_fn(|k| self.cameras[1][k] - cameras[1][k]);
        let mut out = Tops { cameras, ..self.clone() };
        if by == [0.0; 3] || by.iter().any(|v| !v.is_finite()) {
            return out;
        }
        for b in out.held.iter_mut().flatten() {
            for d in Arc::make_mut(b).chunks_exact_mut(INSTANCE) {
                for (k, by) in by.iter().enumerate() {
                    let at = 12 + 16 * k;
                    let v = f32::from_le_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]]) + by;
                    d[at..at + 4].copy_from_slice(&v.to_le_bytes());
                }
            }
        }
        out
    }
}
/// The bytes of an instance.
const INSTANCE: usize = 64;

/// What a frame of the title's told: [`scene`] sends it, our thread takes it.
#[derive(Default)]
struct News {
    told: Vec<Told>,
    tops: Option<Tops>,
    /// A frame whose records are held: where its camera is.
    still: Option<[V; 2]>,
    /// The scene's number ([`atonce::told`]).
    n: u64,
}
impl News {
    /// What came behind it.
    fn and(&mut self, more: News) {
        self.told.extend(more.told);
        self.n = self.n.max(more.n);
        if more.tops.is_some() {
            (self.tops, self.still) = (more.tops, None);
        }
        self.still = more.still.or(self.still);
    }
}
/// Both ways to a thread of ours or the title's are channels, which have no lock to be held by a sender: whoever is taken off the
/// processor while it tells something keeps nobody waiting.
struct Pipe<T> {
    send: Sender<T>,
    take: Mutex<Receiver<T>>,
}
impl<T> Pipe<T> {
    fn new() -> Pipe<T> {
        let (send, take) = channel();
        Pipe { send, take: Mutex::new(take) }
    }
}
fn news() -> &'static Pipe<News> {
    static NEWS: OnceLock<Pipe<News>> = OnceLock::new();
    NEWS.get_or_init(Pipe::new)
}
/// Memory the title gave back ([`gone`]), from any of its threads, for the next [`scene`]; and how many such ranges wait.
fn given_back() -> &'static Pipe<(u64, u64, bool)> {
    static BACK: OnceLock<Pipe<(u64, u64, bool)>> = OnceLock::new();
    BACK.get_or_init(Pipe::new)
}
static WAIT: AtomicU64 = AtomicU64::new(0);
/// So many are not left to wait for a scene.
const WAIT_MOST: u64 = 1 << 18;
/// What was told already, by a structure's name.
#[derive(Clone, Copy, Default)]
struct Heard {
    /// Its inputs, hashed.
    hash: u64,
    /// How often it was listed again with updates allowed; from [`MOVES`] on it moves, and is not looked at again.
    again: u8,
}
const MOVES: u8 = 3;
/// Rounds without such a listing until a structure that may move is taken to rest.
const RESTS: u64 = 40;
/// What [`scene`] knows from frame to frame. Nobody else takes its lock in play.
#[derive(Default)]
struct Title {
    heard: BTreeMap<u64, Heard>,
    /// Frames told, and where the title's bones lie in this one (0: not asked).
    frame: u64,
    bones: u64,
    asked: Asked,
    /// Where the records may be held ([`streamed_out`]): where the vertices of each structure lie, by its name, and whose lie at
    /// a place; what was streamed out since that was last asked; and what it has to tell of it.
    vertices: HashMap<u64, Vec<u64>>,
    lie: BTreeMap<u64, Vec<u64>>,
    out: u32,
    told: Vec<Told>,
    /// The names of the title's own cube, once they were told.
    own: [u64; 2],
    /// Where the camera was, and when.
    camera: Option<(V, Instant)>,
}
static TITLE: Mutex<Option<Title>> = Mutex::new(None);
/// Where the title's materials are; only where their colours are asked for (`LARP_SWRT_LIGHT=title`).
static PAINT: OnceLock<PaintAt> = OnceLock::new();
/// Whether the title's scene has been told once.
static LISTENS: AtomicBool = AtomicBool::new(false);
/// Whether our rays are left out for the rest of the run ([`end`]).
static ENDED: AtomicBool = AtomicBool::new(false);
pub(crate) fn ended() -> bool {
    ENDED.load(Relaxed)
}
/// Leaves our rays out for the rest of the run: something they need could not be had. The trace is then as without them, nothing
/// more is taken from the title, and what waited goes.
pub(crate) fn end(why: &str) {
    if ENDED.swap(true, Relaxed) {
        return;
    }
    LISTENS.store(false, Relaxed);
    *lock(&TITLE) = None;
    // (Our thread may hold these: it takes what comes, and ends.)
    if let Ok(take) = news().take.try_lock() {
        take.try_iter().for_each(drop);
    }
    let _ = news().send.send(News::default());
    lock(&PACKETS).clear();
    tracing::error!("software rays: left out from here on: {why}; rooms are lit as without them");
}
/// Whether `of` ends our rays, which are as before after it; one test at a time.
#[cfg(test)]
pub(crate) fn ends(of: impl FnOnce()) -> bool {
    let _alone = lock(&ALONE);
    of();
    ENDED.swap(false, Relaxed)
}
/// The tests that hand over trees or end the rays, one at a time: what they share is the run's.
#[cfg(test)]
static ALONE: Mutex<()> = Mutex::new(());
/// The time [`scene`] took on the title's thread since the last line, in microseconds: the longest, all of it, and how often.
static TOOK: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
/// Of the longest of them: the time off the processor (taken off it, or waiting), and the structures told in it.
static LONGEST: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// Structures whose panes were told since the last line, those of them with any, and those still asked for.
static PANES: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
/// What was seen on the way since the last line: records looked up, without inputs or names, told as structures; top levels
/// at the hook; their instances, with a structure's name, with a known one, near.
static SEEN: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
fn seen_at(k: usize, n: usize) {
    SEEN[k].fetch_add(n as u64, Relaxed);
}
/// Structures not taken, by why ([`Not`]).
static LEFT: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// A record of the title's scene, the parts read here (120 bytes; offsets of the title's).
const RECORD: u64 = 120;
const GROUP: u64 = 1936;
/// The inputs of a build in the title's build record.
const INPUTS: u64 = 0x28;

/// The frame's ray-tracing scene, at the function that would have built it: `tops` its first argument (the address of an
/// array of build records' addresses, and their count). On the title's thread that made it: only what must be read now is.
pub fn scene(at: &SceneAt, tops: u64) {
    if !on() || ended() {
        return;
    }
    let frame = crate::rthold::now();
    if frame == Some(crate::rthold::Frame::Held) {
        return held(at);
    }
    // (A run of the phase without records would be taken for an empty world.)
    if crate::rtbooks::told_nothing() {
        return;
    }
    let (began, ticks, ran) = (Instant::now(), crate::phases::timestamp(), crate::phases::thread_cycles());
    let _zone = larp_tracy::zone!("software rays: the title's scene read");
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let work = || {
            // (An error of ours in it must not leave an old tree in use, nor what is told it to pile up.)
            match larp_core::caught::run(|| Work::new().run()) {
                Ok(why) => end(&why),
                Err(said) => end(&format!("their thread met an error of ours ({said})")),
            }
        };
        if let Err(e) = std::thread::Builder::new().name("software rays".into()).spawn(work) {
            end(&format!("no thread for them ({e})"));
        }
    });
    if ended() {
        return;
    }
    if crate::swrttitle::on() {
        let _ = PAINT.set(at.paint);
    }
    let mut title = lock(&TITLE);
    let title = title.get_or_insert_default();
    let mut told = std::mem::take(&mut title.told);
    LISTENS.store(true, Relaxed);
    title.given_back(&mut told);
    title.frame += 1;
    title.bones = if posed() || in_parts() { read::<u64>(at.bones as u64).unwrap_or(0) } else { 0 };
    let set = u64::from(read::<u32>(at.set as u64).unwrap_or(0) & 1);
    let count = read::<u32>(at.list as u64 + 4).unwrap_or(0).min(16384);
    let entries = read::<u64>(at.list as u64 + 8).unwrap_or(0);
    for i in 0..u64::from(count) {
        let Some([key, kind]) = read::<[u64; 2]>(entries + i * 16) else { break };
        let which = usize::from(kind & 0xFF != 1);
        // SAFETY: the title's own look-up, called on its thread as the function this stands in for calls it, for the same
        // keys, which the phase has put in the tables before.
        let (group, place) = unsafe {
            let find: extern "system" fn(usize, *mut [u64; 2], *const u64) -> u64 = std::mem::transmute(at.find[which]);
            // (The group's address, a dword not used, the place.)
            let mut out = [0u64; 2];
            find(at.tables[which] + 16 * set as usize, &mut out, &key);
            (out[0], (out[1] >> 32) as u32)
        };
        if group == 0 {
            continue;
        }
        let record = group + GROUP * u64::from(place >> 4) + 24 + RECORD * u64::from(place & 15);
        let Some(r) = read::<[u64; 6]>(record) else { continue };
        let (flags, names, inputs) = (r[0] as u32, [r[3], r[4]], r[5]);
        let prebuilt = flags & 0x200 != 0;
        seen_at(0, 1);
        if inputs == 0 || names == [0, 0] {
            seen_at(1, 1);
            continue;
        }
        let Some(w) = read::<[u64; 3]>(inputs + INPUTS) else { continue };
        // (The inputs and the first description: another structure at the same place is told anew.)
        let first = read::<[u64; 7]>(w[2]).unwrap_or_default();
        let hash = w.iter().chain(&first).fold(0xcbf29ce484222325u64, |h, v| (h ^ v).wrapping_mul(0x100000001b3).rotate_left(23));
        {
            let all = &mut title.heard;
            let may_move = (w[0] >> 32) & 1 != 0 && !prebuilt;
            if (may_move || (flags & 15 == shape::CROSSED && !prebuilt)) && moving().takes(flags & 15) {
                title.at_rest(record, flags & 15, names, inputs + INPUTS, &w, &first, &mut told);
                continue;
            }
            let (mut new, mut moves) = (false, false);
            for n in names.into_iter().filter(|&n| n != 0) {
                let was = all.get(&n).copied();
                let again = was.map_or(0, |h| if may_move { (h.again + 1).min(MOVES + 1) } else { 0 });
                all.insert(n, Heard { hash, again });
                new |= may_move || was.is_none_or(|h| h.hash != hash);
                moves |= again == MOVES;
                if again > MOVES {
                    new = false;
                    break;
                }
            }
            if moves {
                LEFT[Not::Moves as usize].fetch_add(1, Relaxed);
                told.push(Told::Not(names, Not::Moves, [w[0] >> 32, w[1]].map(|v| v as u32)));
                if moving().any() || viewed() {
                    let out = Some("its kind is left out");
                    told.push(Told::Mover(names, Mover { kind: flags & 15, geometries: w[1] as u32, triangles: first[3] as u32 / 3, out }));
                }
                continue;
            }
            if !new {
                continue;
            }
        }
        title.asked.listed(names, inputs + INPUTS, prebuilt, &mut told);
    }
    if whole::on() {
        // (Made before anything is listed: it is in no list.)
        let own = [8, 24].map(|k| read::<u64>(at.own as u64 + k).unwrap_or(0));
        if own != [0, 0] && own != title.own {
            title.own = own;
            title.asked.add(own, Raw::cube(), &mut told);
        }
    }
    let array = |i: u64| {
        let record = read::<u64>(read::<u64>(tops)? + 8 * i).filter(|&r| r != 0)?;
        let [kind, _, count, layout] = read::<[u32; 4]>(record + INPUTS)?;
        let at = read::<u64>(record + INPUTS + 16)?;
        (kind == 0 && layout == 0 && count > 0 && at != 0).then_some((at, count.min(1 << 16)))
    };
    // (Each keeps its place, which says what it is; one that is not there has no instance.)
    let arrays: Vec<(u64, u32)> = (0..u64::from(read::<u32>(tops + 8).unwrap_or(0).min(16))).map(|i| array(i).unwrap_or_default()).collect();
    let listed = told.iter().filter(|t| matches!(t, Told::Listed(..))).count();
    seen_at(2, listed);
    seen_at(3, arrays.iter().filter(|a| a.1 != 0).count());
    let cameras = at.camera.map(|c| read::<V>(c as u64).unwrap_or([f32::NAN; 3]));
    let rooms = crate::swrttitle::on().then(|| rooms_now(at));
    // (After a cut the thread is told so at once, and all panes are asked for in this frame.)
    let cut = title.camera.replace((cameras[1], began)).is_none_or(|(from, then)| {
        let far = (0..3).map(|k| (cameras[1][k] - from[k]).powi(2)).sum::<f32>().sqrt();
        Pace::of(far, began.duration_since(then).as_secs_f32()) == Pace::Cut
    });
    // (Or the title says so itself: two places near each other, or another hour.)
    let cut = cut || crate::screenprobes::cutword::now().is_some_and(|w| w.cut());
    let n = atonce::told(cut);
    title.asked.all = atonce::hurried();
    title.asked.scan(&arrays, at.materials, Instant::now(), &mut told);
    PANES[2].store(title.asked.of.len() as u64, Relaxed);
    if crate::rthold::asked() {
        for t in &told {
            if let Told::Listed(names, raw) = t {
                title.lies(*names, raw.vertices().collect());
            }
        }
    }
    // (Read here and now: our thread goes on with them for seconds.)
    let held = (frame == Some(crate::rthold::Frame::Look)).then(|| {
        let read = |&(at, count): &(u64, u32)| {
            let mut b = vec![0u8; count as usize * INSTANCE];
            Arc::new(if read_all(at, &mut b) { b } else { Vec::new() })
        };
        arrays.iter().map(read).collect()
    });
    let _ = news().send.send(News { told, tops: Some(Tops { arrays, held, cameras, rooms }), still: None, n });
    let us = began.elapsed().as_micros() as u64;
    if us > TOOK[0].fetch_max(us, Relaxed) {
        LONGEST[0].store(crate::phases::not_run_us(us, crate::phases::timestamp() - ticks, crate::phases::thread_cycles() - ran), Relaxed);
        LONGEST[1].store(listed as u64, Relaxed);
    }
    TOOK[1].fetch_add(us, Relaxed);
    TOOK[2].fetch_add(1, Relaxed);
}

/// The same in a frame whose records are held (`crate::rthold`): the scene is that of the last look, about this frame's camera.
fn held(at: &SceneAt) {
    let cameras = at.camera.map(|c| read::<V>(c as u64).unwrap_or([f32::NAN; 3]));
    let mut title = lock(&TITLE);
    let Some(title) = title.as_mut() else { return };
    let _ = news().send.send(News { told: std::mem::take(&mut title.told), tops: None, still: Some(cameras), n: atonce::told(false) });
}
/// How much of what the title named to us the streaming has taken back since this was last asked (`crate::rthold`). What the title frees
/// itself is not in it: its record went before it, so nothing held can be taken for what comes there.
pub(crate) fn streamed_out() -> u32 {
    let mut title = lock(&TITLE);
    let Some(title) = title.as_mut() else { return 0 };
    let mut told = std::mem::take(&mut title.told);
    title.given_back(&mut told);
    title.told = told;
    std::mem::take(&mut title.out)
}

impl Title {
    /// A thing the title would have moved by its vertices: taken as its model stands at rest, once, and again where its record names
    /// another model. (The vertices moved are the card's, in turn in one of two places, and without ray tracing nobody writes them.)
    /// Its place is its instance's, as of any other.
    #[allow(clippy::too_many_arguments)]
    fn at_rest(&mut self, record: u64, kind: u32, names: [u64; 2], inputs: u64, w: &[u64; 3], first: &[u64; 7], told: &mut Vec<Told>) {
        let entries = read::<u64>(record + shape::ENTRIES).unwrap_or(0);
        // (Neither where the descriptions and transforms lie nor the place of the moved vertices: they change from frame to frame.)
        let hash = [w[0], w[1], first[0], first[2], first[3], first[4]]
            .into_iter()
            .chain(shape::model(entries))
            .fold(0xcbf29ce484222325u64, |h, v| (h ^ v).wrapping_mul(0x100000001b3).rotate_left(23));
        // (`again` counts the tries that failed: a model's memory may come late.)
        let was = names.iter().filter(|&&n| n != 0).map(|n| self.heard.get(n).copied().filter(|h| h.hash == hash));
        let tries = was.fold(Some(0), |t: Option<u8>, h| Some(t?.max(h?.again)));
        if tries.is_some_and(|t| t == 0 || t >= MOVES) {
            // (Kind 1 sways in the wind: it stays at rest.)
            if tries == Some(0)
                && kind == 0
                && self.bones != 0
                && posed()
                && let Some(name) = names.into_iter().find(|&n| n != 0)
                && (self.frame ^ name >> 10) % POSES_EVERY == 0
            {
                told.push(Told::Posed(name, shape::poses(entries, w[1] as u32, self.bones).0));
            }
            if tries == Some(0)
                && matches!(kind, 6 | 7)
                && self.bones != 0
                && in_parts()
                && let Some((name, parts)) = names.into_iter().filter(|&n| n != 0).find_map(|n| Some((n, lock(&PARTS).get(&n)?.clone())))
                && let Some(ways) = shape::part_ways(entries, self.bones, &parts)
            {
                told.push(Told::Parts(name, ways));
            }
            return;
        }
        let mut raw = Raw::copied(inputs, false);
        let figure = matches!(kind, 6 | 7);
        let done = raw.at_rest(entries, figure, if (kind == 0 && posed()) || (figure && in_parts()) { self.bones } else { 0 });
        raw.car = done.is_ok() && kind == 2;
        if matches!(kind, 3 | 4 | 5 | 9 | shape::CROSSED) {
            raw.sways(kind == shape::CROSSED);
        }
        let again = if done.is_err() { tries.unwrap_or(0) + 1 } else { 0 };
        for n in names.into_iter().filter(|&n| n != 0) {
            self.heard.insert(n, Heard { hash, again });
        }
        if done.is_ok() && figure {
            // (No panes in a plain shape: they are not asked for.)
            told.push(Told::Listed(names, raw));
            told.extend(names.into_iter().find(|&n| n != 0).map(|n| Told::Panes(n, Vec::new())));
        } else if done.is_ok() {
            self.asked.add(names, raw, told);
        } else {
            if again < MOVES {
                return;
            }
            LEFT[Not::Moves as usize].fetch_add(1, Relaxed);
            told.push(Told::Not(names, Not::Moves, raw.what()));
        }
        told.push(Told::Mover(names, Mover { kind, geometries: w[1] as u32, triangles: first[3] as u32 / 3, out: done.err() }));
    }
    /// What was given back since the last time: names in it are none any more.
    fn given_back(&mut self, told: &mut Vec<Told>) {
        let all = lock(&given_back().take);
        for (from, to, streamed) in all.try_iter() {
            WAIT.fetch_sub(1, Relaxed);
            self.gone(from, to, streamed, told);
        }
    }
    fn gone(&mut self, from: u64, to: u64, streamed: bool, told: &mut Vec<Told>) {
        let names: Vec<u64> = self.heard.range(from..to).map(|(&n, _)| n).collect();
        if streamed {
            // (A place stays noted until its structure ends: where the same model comes back to it nothing is listed anew.)
            self.out += (names.len() + self.lie.range(from..to).count()) as u32;
        }
        for n in &names {
            self.heard.remove(n);
            self.asked.of.remove(n);
            self.lies([*n, 0], Vec::new());
        }
        if !names.is_empty() {
            told.push(Told::Gone(from, to));
        }
    }
    /// The vertices of the structure of these names lie there now, and no more where they lay. (With the structure they go from here, or
    /// its model's later end would be taken for that of something the title still has a record of.)
    fn lies(&mut self, names: [u64; 2], places: Vec<u64>) {
        for n in names.into_iter().filter(|&n| n != 0) {
            for at in self.vertices.remove(&n).into_iter().flatten() {
                if let std::collections::btree_map::Entry::Occupied(mut e) = self.lie.entry(at) {
                    // (By its name: what was streamed out there may be another's place by now.)
                    e.get_mut().retain(|&o| o != n);
                    if e.get().is_empty() {
                        e.remove();
                    }
                }
            }
            if !places.is_empty() {
                for &at in &places {
                    self.lie.entry(at).or_default().push(n);
                }
                self.vertices.insert(n, places.clone());
            }
        }
    }
}

/// The title's record of a geometry's material, as its own rays read it: the frame's records lie in a row, a geometry's at its
/// instance's number of the hit group and its own in the build; the first word says what it is.
const MATERIAL: u64 = 116;
/// The bits of what the title's probe rays go on through: glass and two kinds near it, and two of volumes; and of cloth, which
/// they pass too, taking its colour. Ours have no colour to take, so cloth stops them and is lit like any surface.
const THROUGH: u32 = 1 << 11 | 1 << 12 | 1 << 14 | 1 << 15 | 1 << 17;
const CLOTH: u32 = 1 << 16;
fn lets_through(material: u32) -> bool {
    material & THROUGH != 0 && material & CLOTH == 0
}
/// The first word of the record of nothing, which the title writes anew each frame. It is the first one written by phase 78, but not
/// the first of all: the update before it keeps up to three for things of its own (0x1455751E0, 0x14325FCE0 and 0x144E93230 each
/// take the next number where they have something to show), so it is one of the first [`FIRST_ONES`].
const NO_MATERIAL: u32 = 0xFFC0_0000;
const FIRST_ONES: u64 = 4;

/// Structures whose panes are not known yet: by name, all its names and its geometries. The answer stands in the records of the
/// frame that has an instance of it, so it is looked for on the title's thread.
#[derive(Default)]
struct Asked {
    of: HashMap<u64, ([u64; 2], u32)>,
    /// Some came since the last look; when that was.
    new: bool,
    last: Option<Instant>,
    /// The instance the look goes on from in the next frame, of all arrays' counted on; 0: none is under way.
    at: usize,
    /// All of them in this frame ([`atonce`]).
    all: bool,
}
/// Instances looked at in one frame: there are up to five thousand.
const LOOKS: usize = 2048;

impl Asked {
    /// A structure is listed, new or with other inputs: they are copied for our thread, and its panes are asked for.
    fn listed(&mut self, names: [u64; 2], inputs: u64, prebuilt: bool, told: &mut Vec<Told>) {
        self.add(names, Raw::copied(inputs, prebuilt), told);
    }
    fn add(&mut self, names: [u64; 2], raw: Raw, told: &mut Vec<Told>) {
        if let Some(count) = raw.count().filter(|_| !plain("panes")) {
            self.new = true;
            for n in names.into_iter().filter(|&n| n != 0) {
                self.of.insert(n, (names, count));
            }
        }
        told.push(Told::Listed(names, raw));
    }

    /// Looks through the instances of `arrays` (address and count) for those asked for, while there are any: [`LOOKS`] a frame, all
    /// of them at most every [`EVERY`], five times as seldom where nothing new came. (What comes or moves in the arrays while a
    /// look is under way is met by the next.) No record, no answer: the structure's panes then stay walls.
    fn scan(&mut self, arrays: &[(u64, u32)], materials: [usize; 2], now: Instant, told: &mut Vec<Told>) {
        let pause = if self.new && atonce::on() { Duration::ZERO } else if self.new { EVERY } else { EVERY * 5 };
        if self.of.is_empty() || (self.at == 0 && self.last.is_some_and(|l| now.duration_since(l) < pause)) {
            return;
        }
        if self.at == 0 {
            (self.new, self.last) = (false, Some(now));
        }
        let from = std::mem::take(&mut self.at);
        let table = read::<u64>(materials[0] as u64).unwrap_or(0);
        let count = u64::from(read::<u16>(materials[1] as u64).unwrap_or(0));
        let first = |i: u64| read::<u32>(table + i * MATERIAL);
        if !(0..count.min(FIRST_ONES)).any(|i| first(i) == Some(NO_MATERIAL)) {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                let words: Vec<String> = (0..FIRST_ONES).map(|i| first(i).map_or("not readable".into(), |w| format!("{w:#x}"))).collect();
                tracing::warn!(
                    "software rays: the title's materials are not where they are looked for: panes stop rays while that is so (said once): {count} records at {table:#x}, the first words {}",
                    words.join(" ")
                );
            });
            return;
        }
        let (mut before, mut left) = (0, if self.all { usize::MAX } else { LOOKS });
        for &(at, n) in arrays {
            let n = n as usize;
            let (skip, start) = (from.saturating_sub(before).min(n), before);
            before += n;
            let looks = (n - skip).min(left);
            if looks == 0 {
                if skip < n {
                    self.at = start + skip;
                    return;
                }
                continue;
            }
            left -= looks;
            if skip + looks < n {
                self.at = start + skip + looks;
            }
            let mut b = vec![0u8; looks * 64];
            if !read_all(at + skip as u64 * 64, &mut b) {
                continue;
            }
            for d in b.chunks_exact(64) {
                let long = |k: usize| u64::from_le_bytes(std::array::from_fn(|i| d[k + i]));
                let name = long(56);
                let Some(&(names, geometries)) = self.of.get(&name) else { continue };
                // (One without a size is none any more: the title has put its cube's name there, and says nothing of it.)
                if d[..44].iter().enumerate().all(|(i, b)| i % 16 >= 12 || *b == 0) {
                    continue;
                }
                let first = long(48) >> 32 & 0xFF_FFFF;
                if first + u64::from(geometries) > count {
                    continue;
                }
                // (Of the last only its first word, where no more is asked for.)
                let last = if PAINT.get().is_some() { MATERIAL as usize } else { 4 };
                let mut records = vec![0u8; (u64::from(geometries - 1) * MATERIAL) as usize + last];
                if !read_all(table + first * MATERIAL, &mut records) {
                    continue;
                }
                let panes: Vec<bool> = records.chunks(MATERIAL as usize).map(|r| lets_through(u32::from_le_bytes([r[0], r[1], r[2], r[3]]))).collect();
                PANES[0].fetch_add(1, Relaxed);
                PANES[1].fetch_add(u64::from(panes.contains(&true)), Relaxed);
                told.push(Told::Panes(name, panes));
                if PAINT.get().is_some() {
                    let word = |r: &[u8], k: usize| u32::from_le_bytes(std::array::from_fn(|b| r[4 * k + b]));
                    told.push(Told::Materials(name, records.chunks_exact(MATERIAL as usize).map(|r| std::array::from_fn(|k| word(r, k))).collect()));
                }
                for n in names {
                    self.of.remove(&n);
                }
                self.new = true;
            }
            if self.at != 0 {
                return;
            }
        }
    }
}

/// The streaming takes `[at, at + len)` back. Noted here, on whichever of its
/// threads (which may hold its pager's lock); the next [`scene`] says which names went. What is listed there again was made after
/// this, as the memory is handed out only behind it.
pub(crate) fn gone(at: u64, len: u64) {
    if !LISTENS.load(Relaxed) || ended() || len == 0 {
        return;
    }
    tell_gone(at, at.saturating_add(len), true);
}
/// The title frees the structure at `at`, a while after it dropped the record of it.
pub(crate) fn ended_by_title(at: u64) {
    if LISTENS.load(Relaxed) && !ended() {
        tell_gone(at, at.saturating_add(1), false);
    }
}
fn tell_gone(from: u64, to: u64, streamed: bool) {
    let _ = given_back().send.send((from, to, streamed));
    // (With no scene for long.)
    if WAIT.fetch_add(1, Relaxed) >= WAIT_MOST
        && let Some(title) = lock(&TITLE).as_mut()
    {
        let mut told = Vec::new();
        title.given_back(&mut told);
        let _ = news().send.send(News { told, ..News::default() });
    }
}

// To the card.

/// A piece of upload memory, the thread's until it is handed over, then a list's until that has run.
pub(crate) struct Chunk(Option<Mapped>);
struct Mapped {
    buffer: ID3D12Resource,
    to: *mut u8,
}
// SAFETY: a buffer mapped for as long as it lives, written by the one who holds the chunk.
unsafe impl Send for Mapped {}

struct Chunks {
    free: Vec<Mapped>,
    made: usize,
    /// How many there may be: as many as there are once one more was refused.
    most: usize,
    /// The same while all is wanted at once.
    at_once: usize,
}
static CHUNKS_FREE: Mutex<Chunks> = Mutex::new(Chunks { free: Vec::new(), made: 0, most: CHUNKS, at_once: CHUNKS_AT_ONCE });

impl Drop for Chunk {
    fn drop(&mut self) {
        if let Some(m) = self.0.take() {
            let mut c = lock(&CHUNKS_FREE);
            // (What a cut asked for beyond the usual goes again.)
            if c.made > CHUNKS && !atonce::hurried() {
                c.made -= 1;
                c.at_once = CHUNKS_AT_ONCE;
                drop(c);
                drop(m);
            } else {
                c.free.push(m);
            }
        }
    }
}
impl Chunk {
    /// A free one, or a new one while there may be more.
    fn take() -> Option<Chunk> {
        let mut c = lock(&CHUNKS_FREE);
        if let Some(m) = c.free.pop() {
            return Some(Chunk(Some(m)));
        }
        let most = if atonce::hurries() { c.at_once } else { c.most };
        if c.made >= most {
            return None;
        }
        let Some((buffer, to)) = crate::host::host().and_then(|h| h.upload_buffer(crate::hostmem::Pool::Upload, CHUNK as u64)) else {
            // (Asked for again at the next cut, and in ordinary play no more than there were of the usual ones.)
            (c.most, c.at_once) = (c.most.min(c.made), c.made);
            return None;
        };
        c.made += 1;
        Some(Chunk(Some(Mapped { buffer, to })))
    }
    /// Whether there is none at all, not one in use: asked for again at the next [`Chunk::take`].
    fn refused() -> bool {
        let mut c = lock(&CHUNKS_FREE);
        let none = c.made == 0;
        if none {
            (c.most, c.at_once) = (CHUNKS, CHUNKS_AT_ONCE);
        }
        none
    }
    pub(crate) fn buffer(&self) -> Option<&ID3D12Resource> {
        self.0.as_ref().map(|m| &m.buffer)
    }
}

/// Copies out of one chunk: (place in it, place in the tree's buffer, bytes); `top`: a top level is among them, and whether the
/// rays may walk the tree it stands for ([`Stand`]).
pub(crate) struct Packet {
    pub(crate) chunk: Chunk,
    pub(crate) copies: Vec<(u64, u64, u64)>,
    pub(crate) top: Option<bool>,
}
static PACKETS: Mutex<VecDeque<Packet>> = Mutex::new(VecDeque::new());

/// The next copies, in their order: for the probes' pass, which records them before its rays.
pub(crate) fn packet() -> Option<Packet> {
    lock(&PACKETS).pop_front()
}

/// Whether a card with these `figures` has room for `bytes` more and keeps [`crate::cardmem::NEAR`] under its budget, where it is not yet
/// one that stalls. That is less than what a level of the streamed textures waits for to come back (`cardmem::BACK_ROOM` and what the level
/// takes), and it is asked more often: so on a card that was full the light comes back first. (Under the layer's target, 420 MB and more
/// below the budget of a card of 8 GB, a full card came never again, and rooms had no rays for the whole run.) A budget of 0 is none the system means: then by `card`, the card's own memory. What is not known refuses nothing.
fn has_room(figures: Option<crate::cardmem::Figures>, card: u64, bytes: u64) -> bool {
    let Some(mut f) = figures else { return true };
    if f.system == 0 {
        f.budget = card;
    }
    f.budget == 0 || f.used.saturating_add(bytes).saturating_add(crate::cardmem::NEAR) <= f.budget
}
/// What an [`Asking`] says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Room {
    Make,
    /// Not now: asked again later.
    Wait,
}
/// The card is asked for the tree's room, once a second at first, as its use goes up and down by hundreds of MB while a place is
/// read in; after [`ASKS`] refusals every ten seconds, as long as pictures ask for our rays. (Late ones go over in steps too.)
#[derive(Default)]
struct Asking {
    /// Refusals since pictures ask for our rays.
    refused: u32,
    last: Option<Instant>,
    /// The card's use and budget at the last ask, in bytes; 0: not known.
    saw: [u64; 2],
}
const ASKS: u32 = 30;
const ASK_EVERY: Duration = Duration::from_secs(1);
const ASK_LATER: Duration = Duration::from_secs(10);
impl Asking {
    fn next(&mut self, now: Instant, has_room: impl FnOnce() -> bool) -> Room {
        let every = if self.refused < ASKS { ASK_EVERY } else { ASK_LATER };
        if self.last.is_some_and(|at| now.duration_since(at) < every) {
            return Room::Wait;
        }
        self.last = Some(now);
        if has_room() {
            return Room::Make;
        }
        self.refused += 1;
        Room::Wait
    }
    /// Why there is no tree yet, for one of `bytes`.
    fn why(&self, bytes: u64) -> String {
        let [used, budget] = self.saw.map(|b| b >> 20);
        format!("the card has no room for the tree's {} MB, refused {} times ({used} MB in use of a budget of {budget})", bytes >> 20, self.refused)
    }
}

/// For a simulated card (`crate::cardmem`): a run's asks for `bytes`, at a second of it with the card's figures; whether they are had.
#[cfg(test)]
pub(crate) fn asker(bytes: u64) -> impl FnMut(u64, crate::cardmem::Figures) -> bool {
    let (start, mut asking) = (Instant::now(), Asking::default());
    move |second, f| asking.next(start + Duration::from_secs(second), || has_room(Some(f), f.system, bytes)) == Room::Make
}

/// The buffer the tree lies in and its bytes; `None` while there is none.
static TREE: OnceLock<ID3D12Resource> = OnceLock::new();
pub(crate) fn buffer() -> Option<(&'static ID3D12Resource, u64)> {
    TREE.get().map(|t| (t, pool_bytes()))
}
/// Makes it, where it is not there yet: whether it is now. One that could not be made is asked for again like one there was no room for.
fn make(bytes: u64) -> bool {
    static MAKING: Mutex<u32> = Mutex::new(0);
    let mut failed = lock(&MAKING);
    if TREE.get().is_some() {
        return true;
    }
    match crate::screenprobes::tree_buffer(bytes) {
        Ok(tree) => TREE.set(tree).is_ok(),
        Err(e) => {
            if crate::screenprobes::tells(*failed) {
                tracing::warn!(error = %e, failed_before = *failed, "software rays: the tree's memory could not be had; asked for again (said the first time and every tenth)");
            }
            *failed += 1;
            false
        }
    }
}

/// The tree's buffer with `words` at its start, standing from the next pass of the probes on, for a test.
#[cfg(test)]
pub(crate) fn stand_for_test(words: &[u32]) {
    assert!(make(pool_bytes()));
    let (all, mut at) = (words.len() * 4, 0);
    while at < all {
        let chunk = Chunk::take().expect("upload memory");
        let n = (all - at).min(CHUNK);
        // SAFETY: a mapped piece of `CHUNK` bytes, ours until it is handed over; as many bytes of `words`.
        unsafe { std::ptr::copy_nonoverlapping(words.as_ptr().cast::<u8>().add(at), chunk.0.as_ref().expect("a piece").to, n) };
        let last = at + n == all;
        lock(&PACKETS).push_back(Packet { chunk, copies: vec![(0, at as u64, n as u64)], top: last.then_some(true) });
        at += n;
    }
}

/// Takes the tree's memory before the first world is read in (`LARP_SWRT_EARLY`), where the light drawn has our rays: the title fills a
/// card of 8 GB with it, and a tree asked for by the first room found no place any more. It is then counted in the card's use from the first
/// load on, by which the streaming goes. Under Simple lighting it is left until the other light is asked for.
pub(crate) fn early() {
    if !on() || ended() || crate::lighting::simple_for_now() || !larp_core::switch::on_or("LARP_SWRT_EARLY", true) {
        return;
    }
    let (figures, bytes) = (crate::cardmem::figures(), pool_bytes());
    if has_room(figures, crate::card_memory_mb() << 20, bytes) && make(bytes) {
        let [used, budget] = figures.map_or([0; 2], |f| [f.used >> 20, f.budget >> 20]);
        tracing::info!(mb = bytes >> 20, used, budget, refused = 0, at_the_start = true, "software rays: the tree's memory taken (in MB: its size, the card's use before and the budget; 0: not known)");
    }
}

/// Where in that buffer the light of the surfaces' pieces lies, the street's before the rooms', and its bytes.
pub(crate) fn pieces() -> Option<(&'static ID3D12Resource, u64, u64)> {
    let (buffer, bytes) = buffer().filter(|_| cached())?;
    let (from, len) = pieces_in(bytes, crate::swrtstreet::bytes());
    Some((buffer, from, len))
}
/// The same in a buffer of `bytes` with `street` bytes of the street's: from there up to `CACHE_PICKS` in `swrt_cache.hlsli`.
fn pieces_in(bytes: u64, street: u64) -> (u64, u64) {
    /// The rooms' pieces and their sums.
    const ROOMS: u64 = 32_768 * (48 + 80);
    (bytes - KEPT_BYTES - street, street + ROOMS)
}

/// The camera of the probes' pass (the title's frame constants), by which the scene's own is told apart.
static EYE: Mutex<Option<(V, Instant)>> = Mutex::new(None);
pub(crate) fn eye(at: Option<V>) {
    if on()
        && let Some(at) = at
    {
        *lock(&EYE) = Some((at, Instant::now()));
    }
}
/// Since when no pass has asked for our rays until no tree is made for them: under Simple lighting, or with no picture.
const UNASKED: Duration = Duration::from_secs(2);
const NO_PICTURE: &str = "no picture asks for them (Simple lighting, or no probes)";

// The thread.

/// Does `work` below normal priority. For reckoning alone: with a lock held that recording threads take too (the streamed pieces',
/// a queue's), a thread that a busy processor keeps waiting keeps them waiting.
fn aside<T>(work: impl FnOnce() -> T) -> T {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_NORMAL};
    // SAFETY: the calling thread's own priority.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    let out = work();
    // SAFETY: as above.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_NORMAL) };
    out
}

/// A structure known by name.
struct Known {
    /// The names it still has.
    names: u32,
    shape: Arc<Shape>,
    /// The inputs it was listed with last ([`Raw::print`]); 0: not known.
    said: u64,
    /// Its triangles, read at once where nothing says later whether the memory is still its own, and kept for when its tree has
    /// to be built again.
    held: Option<Arc<Read>>,
    /// A box about it that needs no triangles read (`Shape::about`), once it has been asked for.
    about: Option<Option<Box3>>,
    /// Which of its geometries let rays through; not known: none, from [`UNTOLD`] rounds after `wants` on.
    panes: Option<Vec<bool>>,
    /// The colours of its geometries.
    run: Option<colour::Run>,
    /// The round it was first to be built in.
    wants: Option<u64>,
    /// How large it stood in the world when it was built.
    scale: f32,
    /// Nothing of it stops a ray.
    clear: bool,
    /// It has a tree that is right but for its panes or its detail: it is built again, and that stands until then.
    redo: bool,
    /// The round from which that is tried, where there was no room for it.
    redo_from: u64,
    /// Its tree and box are those it had before it was told anew, or in another pose: they stand until it is read.
    stale: bool,
    /// Its vertices were not all there when it was read ([`Read::short`]): how often that was, and the round it is read again in.
    short: (u8, u64),
    /// Somebody's parts as their bones have them in this frame, by [`shape::Part`]; none: a plain standing shape.
    posed_parts: Vec<Way>,
    parts: Vec<shape::Part>,
    /// The bytes its tree takes, once it has been built.
    size: u64,
    /// Its box, once its vertices have been read.
    bounds: Option<Box3>,
    /// The round it could not be read in, or had no triangles: tried again [`AGAIN`] rounds later, its memory may be filled by
    /// then.
    bad: Option<u64>,
    /// How often that was.
    tries: u8,
    /// Why it could not be read.
    why: &'static str,
    /// The round from which it may be used ([`RESTS`]), and the one from which it is known (no sooner than that).
    from: u64,
    came: u64,
    /// Its tree on the card: the root's word, its range, its triangles.
    made: Option<(u32, (u64, u64), u32)>,
    /// What that was built of ([`Read::print`]).
    print: u64,
    /// It has the tree of another telling: the round from which its triangles are read once more ([`Work::looked_at_again`]).
    look: Option<u64>,
    /// The round it was read again in for its pose (0: never).
    posed: u64,
    wanted: u64,
}

impl Known {
    fn new(shape: Shape, (from, round): (u64, u64), held: Option<Arc<Read>>) -> Known {
        let (about, panes) = (None, if plain("panes") { Some(Vec::new()) } else { None });
        Known { names: 0, shape: Arc::new(shape), said: 0, held, about, panes, wants: None, scale: 1.0, clear: false, redo: false, redo_from: 0, stale: false, short: (0, 0), posed_parts: Vec::new(), parts: Vec::new(), size: 0, bounds: None, run: None, bad: None, tries: 0, why: "", from, came: from.max(round), made: None, print: 0, look: None, posed: 0, wanted: 0 }
    }
    /// Whether it still has to be built, as far as is known.
    fn lacks(&self, round: u64) -> bool {
        self.made.is_none() && !self.clear && !self.rests(round)
    }
    /// Whether it is not to be read again yet.
    fn rests(&self, round: u64) -> bool {
        round < self.from || self.bad.is_some_and(|at| round < at + if atonce::on() && self.tries < TRIES { AGAIN_SOON } else { AGAIN })
    }
    /// What it waits for, being missing in round `round`.
    fn waits_for(&self, round: u64) -> &'static str {
        if self.bounds.is_none() {
            "not read yet"
        } else if self.panes.is_none() && self.wants.is_none_or(|w| round < w + untold(false)) {
            "waits for word of its panes"
        } else {
            "waits for its turn to be built"
        }
    }
}

/// Triangles and the box about them, or why they could not be read.
type Got = Result<(Arc<Read>, Box3), &'static str>;
impl Known {
    /// Its triangles, read now, on any thread; none while it rests.
    fn got(&self, round: u64) -> Option<Got> {
        if self.rests(round) {
            return None;
        }
        Some(self.held.clone().map_or_else(|| self.shape.read().map(Arc::new), Ok).and_then(|t| {
            if t.triangles.is_empty() {
                return Err("no triangle in it");
            }
            let bounds = self.bounds.filter(|_| !self.stale).unwrap_or_else(|| box_of(&t));
            Ok((t, bounds))
        }))
    }
}

/// A vehicle's corners are drawn together to a grid so many times as wide as a still thing's: 12 cm.
const CAR_GRAIN: f32 = 3.0;
/// The most vehicles and people in the tree, the nearest; the others are gaps.
const CARS_MOST: usize = 24;
const PEOPLE_MOST: usize = 48;

/// What a structure that is told anew stands with until it is built ([`Work::last_shape`]).
struct Last {
    made: Option<(u32, (u64, u64), u32)>,
    print: u64,
    scale: f32,
    size: u64,
    bounds: Option<Box3>,
    panes: Option<Vec<bool>>,
    wants: Option<u64>,
    came: u64,
    parts: Vec<shape::Part>,
    posed_parts: Vec<Way>,
    /// It waited for that already, and until which round.
    waits: bool,
    redo_from: u64,
}
/// Rounds between two buildings of what is told in every frame.
const OFTEN: u64 = 20;

/// A structure to be built, and what came of it.
struct Job {
    of: usize,
    scale: f32,
    read: Option<Arc<Read>>,
}
struct Built {
    got: Option<Got>,
    print: u64,
    /// Triangles of panes left out, those left, and the tree over them; none: nothing stops a ray.
    through: usize,
    count: u32,
    words: Option<tree::Words>,
}
impl Job {
    /// On any thread. `low`: the reckoning below normal priority ([`aside`]).
    fn done(&self, k: &Known, round: u64, low: bool) -> Built {
        let got = match &self.read {
            Some(t) => Some(Ok((t.clone(), k.bounds.unwrap_or(Box3::NONE)))),
            None => k.got(round),
        };
        let Some(Ok((read, _))) = &got else { return Built { got, print: 0, through: 0, count: 0, words: None } };
        let make = || tree_of(read, &k.shape, k.panes.as_deref().unwrap_or(&[]), self.scale);
        let (print, through, count, words) = if low { aside(make) } else { make() };
        Built { got, print, through, count, words }
    }
}

/// Of the triangles `read` of `shape`, without the geometries that are `panes`, standing so large: their print, the triangles of panes left out,
/// those left, and the tree over them; none: nothing stops a ray.
fn tree_of(read: &Read, shape: &Shape, panes: &[bool], scale: f32) -> (u64, usize, u32, Option<tree::Words>) {
    let t = read.without(panes);
    let numbers = if numbered() { read.numbers(panes) } else { Vec::new() };
    let through = read.triangles.len() - t.len();
    let (t, numbers) = if shape.fine || plain("trim") { (t, numbers) } else { trim::trimmed_of(t, numbers, if shape.car { scale / CAR_GRAIN } else { scale }) };
    (read.print(), through, t.len() as u32, tree::structure_of(&t, &numbers, !plain("pairs")))
}
fn box_of(read: &Read) -> Box3 {
    read.triangles.iter().flatten().fold(Box3::NONE, |mut b, &p| (b.add(p), b).1)
}

/// A structure's tree in the buffer, by where it begins: for each structure made of its triangles, and without any ("on the shelf")
/// for [`SHELF`] rounds more. Rays meet it only where an instance of the title's names one of its structures ([`Work::top`]), so
/// one on the shelf is nowhere.
struct Laid {
    made: (u32, (u64, u64), u32),
    /// What its structure is by its header and by its triangles ([`Shape::kind`], [`Read::print`]); no kind: of one that may move,
    /// for that one alone.
    kind: Option<u64>,
    print: u64,
    scale: f32,
    size: u64,
    bounds: Option<Box3>,
    panes: Option<Vec<bool>>,
    /// The structures that have it, and the round the last of them went in.
    users: u32,
    left: u64,
}
/// Two to three seconds: a wall freed is told again within a few frames, if it is.
const SHELF: u64 = 60;

/// Rounds until a structure that has another's tree is read once more.
const UNTOLD: u64 = 20;
/// Rounds a structure waits for word of its panes. The word stands in the records of the very frame that has the thing, so it comes with
/// it or a frame later. Then the thing is built as a wall: too dark behind a window for a moment, never the sky through a wall. When
/// the word comes it is built again ([`Known::redo`]).
fn untold(hurry: bool) -> u64 {
    if hurry { 0 } else if atonce::on() { 2 } else { UNTOLD }
}

/// How often a structure was told.
#[derive(Clone, Copy, Default)]
struct Times {
    /// In all; in a row with less than [`QUICK`] rounds between; in which round last.
    all: u32,
    row: u32,
    last: u64,
}
const QUICK: u64 = 400;
impl Times {
    /// Told once more in `round` (0: before the first, while a world loads, when all is told and told again).
    fn next(self, round: u64) -> Times {
        let row = if round > 0 && round < self.last + QUICK { self.row + 1 } else { 1 };
        Times { all: self.all + 1, row, last: round }
    }
    /// The rounds it must rest before it is taken: told anew more than [`MOVES`] times in a row it is as good as moving, and has to
    /// rest the longer the more often it was. (Else each telling began its wait for its panes again, and a thing near the camera
    /// told in every frame kept the rays off for ever.)
    fn rests(self) -> u64 {
        match self.row.checked_sub(u32::from(MOVES) + 1) {
            Some(more) => RESTS << more.min(3),
            None => 0,
        }
    }
}

/// What the tree lacks: how far off the nearest thing is, and the nearest of those that are no longer new ([`YOUNG`]); how many
/// there are, and which is the nearest.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Lack {
    nearest: f32,
    old: f32,
    count: usize,
    which: Option<usize>,
}
impl Lack {
    const NONE: Lack = Lack { nearest: f32::INFINITY, old: f32::INFINITY, count: 0, which: None };
    fn add(&mut self, of: usize, distance: f32, young: bool) {
        self.count += 1;
        if distance < self.nearest {
            (self.nearest, self.which) = (distance, Some(of));
        }
        if !young {
            self.old = self.old.min(distance);
        }
    }
}
/// Rounds in which a thing is new: long enough to hear of its panes and be built. Where there are always new ones close by, told under
/// another name each time perhaps, they do not hold the rays back for more than [`PATIENCE`] rounds, nor stop them.
const YOUNG: u64 = 30;
/// Whether the rays go on while a thing near the camera is not built yet (`LARP_SWRT_GAPS`, on; 0: they stop, as before): its box stands
/// in the tree, and a ray that comes to it first has no answer (`tree_unknown` in `swrt.hlsl`).
fn gaps() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on_or("LARP_SWRT_GAPS", true))
}
/// Rounds until what was read with vertices that were not all there is read once more, each time later.
const SHORT_AGAIN: [u64; 4] = [20, 60, 200, 600];
/// So far ahead, in seconds of the way, things are read and built before they are near, and at most so many metres.
const AHEAD: f32 = 0.6;
const AHEAD_MOST: f32 = 16.0;
/// The most boxes of what is missing in the tree. (Those of the nearest things come first.)
const GAPS_MOST: usize = 1024;
/// The box of what is missing, whether it is a vehicle's or somebody's, and which rays meet it: those that would meet the thing itself.
type Gap = (Box3, bool, u8);
/// Leaves the nearest [`GAPS_MOST`] boxes; how far off the nearest of the others is: the tree is whole no farther.
fn nearest_only(boxes: &mut Vec<Gap>) -> f32 {
    let far = |b: &Gap| b.0.distance([0.0; 3]);
    boxes.sort_by(|a, b| far(a).total_cmp(&far(b)));
    let left = boxes.get(GAPS_MOST).map_or(f32::INFINITY, far);
    boxes.truncate(GAPS_MOST);
    left
}
/// More new things than this are read and built on all hands.
const MANY: usize = 12;
const PATIENCE: u32 = 100;

/// How far from the camera the tree is whole, and whether rays may walk it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Stand {
    on: bool,
    whole: f32,
    /// Rounds since less was whole; before the rays run, those in a row in which little was missing, but close by.
    less: u32,
}
/// The rays start when nothing is missing within so many metres, and stop when it is less than this again.
const STARTS: f32 = 4.0;
const STOPS: f32 = 2.0;
/// Rounds for what comes near while the rays run (a door opened, a street walked down) to be built, before their reach shrinks.
const GRACE: u32 = 20;
impl Stand {
    /// The same where what is missing stands in the tree as a gap ([`gaps`]): the rays run while there is anything to meet, and it is whole to
    /// the nearest of what has no box yet.
    fn with_gaps(have: usize, boxless: f32) -> Stand {
        Stand { on: have > 0, whole: (boxless.min(REACH) * 2.0).floor() / 2.0, less: 0 }
    }
    /// After a round with `have` structures about the camera in the tree and `lack` missing.
    /// Where the world is never at rest one such round is enough to start; a new place, with most of it missing, stops them at once.
    fn next(self, have: usize, lack: &Lack) -> Stand {
        self.forgiving(have, lack, have / 4)
    }
    /// The same where the title lights what the rays meet (`crate::swrttitle`): as much may be missing as there is. A shot of a cutscene
    /// brings its own things by the hundred into a room that stands; without them for a second the light is nearer than without all.
    fn next_titles(self, have: usize, lack: &Lack) -> Stand {
        self.forgiving(have, lack, have)
    }
    /// `most`: so many missing are few.
    fn forgiving(self, have: usize, lack: &Lack, most: usize) -> Stand {
        // (By half metres: a tree is not handed over again for less.)
        let [found, old] = [lack.nearest, lack.old].map(|m| (m.min(REACH) * 2.0).floor() / 2.0);
        let few = lack.count <= most;
        if have == 0 {
            return Stand::default();
        }
        if !self.on {
            if found >= STARTS {
                return Stand { on: true, whole: found, less: 0 };
            }
            if few && self.less >= PATIENCE && old >= STARTS {
                return Stand { on: true, whole: old, less: GRACE };
            }
            return Stand { on: false, whole: found, less: if few { self.less.saturating_add(1) } else { 0 } };
        }
        if found >= self.whole {
            return Stand { on: true, whole: found, less: 0 };
        }
        if self.less < GRACE && few {
            return Stand { less: self.less + 1, ..self };
        }
        // (What is new still has its time.)
        let found = if few { old } else { found };
        Stand { on: found >= STOPS, whole: found, less: if found >= self.whole { self.less } else { 0 } }
    }
}

/// How often the rays started and stopped, and how long they wait to start again: not at all the first time, which may be a cut to
/// another place; the longer the sooner they stopped again, so that a drive does not switch the light of a room on and off.
/// - **A cut** is no reason to wait: the whole picture changes with it, so the rays stop and start once for each and no more.
/// - **At a walk or at rest** they wait for [`CALM`] rounds at most, four to six seconds: what stopped them so often was a camera
///   faster than the tree is built. Counted from the stop on, so that whatever the reason, there are never less than [`WAITS`]
///   rounds from a second stop to the next start, nor less than twice that from a third on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Turns {
    starts: u32,
    stops: u32,
    /// Stops in a row, with fewer than [`STEADY`] rounds of rays between; the rounds of rays since the last; those still to wait.
    row: u32,
    ran: u32,
    wait: u32,
    /// Rounds at a walk or at rest since the last stop, less those that were faster.
    calm: u32,
    /// Rounds left in which a stop is taken to come from the last cut.
    cut: u32,
    /// The title lights what the rays meet: there the light goes over in steps both ways (`screenprobes::rays`), and today's in the
    /// middle of a shot is worse than one change more. No wait after a stop.
    titles: bool,
}
/// How the camera came from its place in the round before.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Pace {
    Calm,
    Fast,
    Cut,
}
impl Pace {
    /// `far` metres in `s` seconds. (Faster than anything drives is a cut, and one of a few metres stays in the same tree. Turning
    /// about the player is fast too, but short.)
    fn of(far: f32, s: f32) -> Pace {
        if far > 8.0 + 80.0 * s {
            Pace::Cut
        } else if far > 8.0 * s.max(0.01) {
            Pace::Fast
        } else {
            Pace::Calm
        }
    }
}
/// The camera's speed over the rounds since the last line of the log: how many, their sum in metres a second, the fastest, those at
/// [`DRIVES`] and more, and the cuts, which have none.
#[derive(Clone, Copy, Debug, Default)]
struct Speeds {
    rounds: u32,
    sum: f32,
    most: f32,
    fast: u32,
    cuts: u32,
}
/// From where on the street has none of our light by night (`STREET_FAST` in `swrt_cache.hlsli`).
const DRIVES: f32 = 14.0;
impl Speeds {
    fn saw(&mut self, speed: f32, pace: Pace) {
        if pace == Pace::Cut {
            self.cuts += 1;
            return;
        }
        self.rounds += 1;
        self.sum += speed;
        self.most = self.most.max(speed);
        self.fast += u32::from(speed >= DRIVES);
    }
}
impl std::fmt::Display for Speeds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let n = self.rounds.max(1) as f32;
        write!(f, "the camera at {:.0} m/s, at most {:.0}, in {:.0} % of the rounds at {DRIVES:.0} or more, {} cuts", self.sum / n, self.most, 100.0 * self.fast as f32 / n, self.cuts)
    }
}
const CALM: u32 = 2 * WAITS;
/// Rounds in which the title lists what is at a new place.
const CUTS: u32 = 60;
/// The least rounds to wait after a second stop, twice as many after each further one, three times.
const WAITS: u32 = 60;
const STEADY: u32 = 600;
impl Turns {
    /// A round: `have` structures about the camera in the tree, `lack` missing. (Soon after a cut what is missing may be the walls of
    /// another place: then as little is forgiven as ever.)
    fn after(&mut self, was: Stand, have: usize, lack: &Lack, pace: Pace) -> Stand {
        let next = if self.titles && pace != Pace::Cut && self.cut == 0 { was.next_titles(have, lack) } else { was.next(have, lack) };
        self.held(was, next, pace)
    }
    /// Counts alone: with gaps in the tree nothing waits to start again.
    fn held_not(&mut self, was: Stand, next: Stand) -> Stand {
        self.starts += u32::from(!was.on && next.on);
        self.stops += u32::from(was.on && !next.on);
        next
    }
    /// What `next` becomes after `was`.
    fn held(&mut self, was: Stand, next: Stand, pace: Pace) -> Stand {
        self.cut = self.cut.saturating_sub(1);
        match pace {
            Pace::Calm => self.calm += 1,
            Pace::Fast => self.calm = self.calm.saturating_sub(2),
            Pace::Cut => (self.cut, self.wait) = (CUTS, 0),
        }
        if self.calm >= CALM {
            self.wait = 0;
        }
        if was.on {
            self.ran += 1;
            if self.ran >= STEADY {
                self.row = 0;
            }
        }
        match (was.on, next.on) {
            (true, false) => {
                self.stops += 1;
                self.calm = 0;
                if self.titles || std::mem::take(&mut self.cut) > 0 {
                    return next;
                }
                self.row += 1;
                self.wait = if self.row < 2 { 0 } else { WAITS << (self.row - 2).min(3) };
                next
            }
            (false, on) if self.wait > 0 => {
                self.wait -= 1;
                Stand { on: false, less: if on { was.less } else { next.less }, ..next }
            }
            (false, true) => {
                self.starts += 1;
                self.ran = 0;
                next
            }
            _ => next,
        }
    }
}
/// Seconds without rays until the log says why, at first; each further line takes twice as long.
const SAYS: f32 = 10.0;

/// Free ranges, first fit.
#[derive(Default)]
struct Ranges(BTreeMap<u64, u64>);
impl Ranges {
    fn take(&mut self, len: u64) -> Option<(u64, u64)> {
        let len = len.next_multiple_of(256);
        let (&at, &have) = self.0.iter().find(|r| *r.1 >= len)?;
        self.0.remove(&at);
        if have > len {
            self.0.insert(at + len, have - len);
        }
        Some((at, len))
    }
    fn give(&mut self, (mut at, mut len): (u64, u64)) {
        if let Some((&before, &have)) = self.0.range(..at).next_back()
            && before + have == at
        {
            self.0.remove(&before);
            (at, len) = (before, have + len);
        }
        if let Some(after) = self.0.remove(&(at + len)) {
            len += after;
        }
        self.0.insert(at, len);
    }
}

/// An instance of the title's near the camera: its structure (by number), the way into the scene, its box there.
struct Near {
    of: usize,
    room: u32,
    way: Way,
    bounds: Box3,
    distance: f32,
}
impl Near {
    /// How large it stands in the world, along its longest axis.
    fn scale(&self) -> f32 {
        (0..3).map(|k| (0..3).map(|r| self.way[4 * r + k].powi(2)).sum::<f32>()).fold(0.0, f32::max).sqrt()
    }
}

/// What stands still in the tree handed over last: the tree over it is made anew only when one of these is another ([`Work::top`]).
#[derive(Default)]
struct Still {
    /// The camera its places are about; its root and box, its triangles.
    about: V,
    root: Option<(u32, Box3)>,
    triangles: u32,
    /// By structure.
    of: Vec<Stood>,
}
/// An instance as it was put in, by its place in the world.
struct Stood {
    of: usize,
    /// Its structure's root, its room, where its colours begin.
    is: [u32; 3],
    way: [f64; 12],
    lo: [f64; 3],
}
impl Stood {
    /// The same thing at the same place: to two millimetres, as places about a camera that moves are no more exact.
    fn is(&self, o: &Stood) -> bool {
        self.is == o.is && (0..12).all(|k| (self.way[k] - o.way[k]).abs() < if k % 4 == 3 { 2e-3 } else { 1e-4 }) && (0..3).all(|k| (self.lo[k] - o.lo[k]).abs() < 4e-3)
    }
}
/// Whether `was` and `now`, both by structure, are the same things, in whatever order those of a structure lie. (`was` is put in the order of `now`.)
fn stands_as(was: &mut [Stood], now: &[Stood]) -> bool {
    was.len() == now.len()
        && (0..now.len()).all(|i| {
            let same = (i..was.len()).take_while(|&k| was[k].of == now[i].of).find(|&k| was[k].is(&now[i]));
            same.inspect(|&k| was.swap(i, k)).is_some()
        })
}

/// The rooms of the frame's objects, as the title's records of them say. The title gives objects their numbers anew in every frame
/// and writes the next frame's records over this one's: read here, on its own thread, before it goes on, and not when the tree is
/// made, when a number is another object's.
fn rooms_now(at: &SceneAt) -> Vec<u16> {
    let (Some(records), Some(count)) = (read::<u64>(at.objects[0] as u64).filter(|&r| r != 0), read::<u16>(at.objects[1] as u64)) else { return Vec::new() };
    rooms_of(records, usize::from(count))
}
fn rooms_of(records: u64, count: usize) -> Vec<u16> {
    const OBJECT: usize = 68;
    const ROOM: usize = 52;
    thread_local!(static COPY: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) });
    COPY.with_borrow_mut(|b| {
        // (An instance has 13 bits for its object's number.)
        b.resize(count.min(1 << 13) * OBJECT, 0);
        if b.is_empty() || !crate::host::read_title(records as *const u8, b) {
            return Vec::new();
        }
        b.chunks_exact(OBJECT).map(|o| u16::from_le_bytes([o[ROOM], o[ROOM + 1]]) & 0x1FFF).collect()
    })
}
/// An object's room by its number: 0 where none were asked for.
fn room_number(rooms: Option<&[u16]>, object: u32) -> u32 {
    rooms.map_or(0, |r| r.get(object as usize).map_or(crate::swrttitle::NO_ROOM, |&r| u32::from(r)))
}

struct Work {
    known: Vec<Option<Known>>,
    unused: Vec<usize>,
    by_name: BTreeMap<u64, usize>,
    /// The last answers of `by_name`, each name at one place: the title's arrays name the same things in every frame. Emptied with any change.
    asked_for: Vec<(u64, u32)>,
    /// An array's bytes, kept from round to round for their memory.
    copy: Vec<u8>,
    /// Names of structures not taken: why, the build's flags and geometries (for the log).
    refused: BTreeMap<u64, (Not, [u32; 2])>,
    /// Where the instances of each structure stood when last told ([`moved_of`]), and the round that saw them.
    stood: HashMap<usize, (u64, Vec<Box3>)>,
    /// Things read again for their pose in this round.
    posed: u32,
    /// Names of structures the title may move (for the log).
    movers: BTreeMap<u64, Mover>,
    /// Names whose word had panes in it, taken or not: how many of their geometries are (for the log).
    paned: BTreeMap<u64, (usize, usize)>,
    free: Ranges,
    /// Ranges the tree handed over last may still name.
    limbo: Vec<(u64, u64)>,
    /// The trees of structures it names, by where they begin, and all there are.
    in_tree: Set<u64>,
    laid: BTreeMap<u64, Laid>,
    /// What it was made of, hashed, and what of it stands still; the colours' words as they were put.
    last: u64,
    still: Still,
    painted: Vec<u32>,
    /// What stands farther off, and whether its header has been written: none yet.
    ring: ring::Ring,
    /// All of the title's scene, near and far, in place of what is near and the ring.
    whole: Option<Box<whole::Whole>>,
    headed: bool,
    round: u64,
    /// The round of the last line on that ([`Work::way_here`]).
    told_at: u64,
    open: Option<(Chunk, usize, Vec<(u64, u64, u64)>)>,
    said: Option<Instant>,
    /// For how many rounds something has had no room, and when the log last said so ([`Work::say_short`]).
    short: u32,
    said_short: Option<Instant>,
    /// The rank of what waits in this round for room that is made for it, and what was laid in it ([`Work::room_before`]).
    awaited: f32,
    now_laid: HashSet<u64>,
    traced: u32,
    build_ms: f32,
    built: u32,
    /// Triangles of panes left out since the last line.
    through: usize,
    /// Structures told anew that kept their tree since then, and the time this round's comparisons took ([`Work::as_it_was`]).
    kept: u32,
    compared: Duration,
    /// Those told under another name, or after they were gone, that have a tree there was ([`Work::laid_before`]).
    found: u32,
    /// The bytes of all [`Known::held`].
    held: usize,
    /// Triangles read for a structure's box, until it is built: at most [`FRESH`] bytes.
    fresh: HashMap<usize, Arc<Read>>,
    stand: Stand,
    turns: Turns,
    /// The camera of the round before; which of the scene's two it was, and when it last was the picture's.
    camera: Option<(V, Instant)>,
    which: Option<(usize, Instant)>,
    /// All near is wanted at once in this round ([`atonce`]).
    hurry: bool,
    /// What was read, built and built without word of its panes since that began, and how long it took.
    haste: Haste,
    /// The boxes of what is near and not read yet, and how far off the nearest thing is that has none.
    boxes: Vec<Gap>,
    /// Told anew and standing with their last shape since the last line; read again as their vertices had not been all there.
    stale: u32,
    again: u32,
    boxless: f32,
    /// Vehicles and people near.
    bodies: usize,
    /// Where the camera is going to be ([`AHEAD`]), from where it is.
    ahead: V,
    /// Rounds with something missing since the last line, and the most that was.
    with_gaps: u32,
    most_gaps: u32,
    speeds: Speeds,
    /// When the first round was, for the line that says when the rays start.
    began: Option<Instant>,
    /// Since when they do not run, and after how many seconds of it the log says why.
    without: Option<(Instant, f32)>,
    /// How often each structure was told, by name.
    times: HashMap<u64, Times>,
    /// Asks for the tree's room, until its buffer is made.
    asking: Asking,
    /// The title's kinds of material.
    kinds: colour::Kinds,
    /// The scene of the last look, while the records are held (`crate::rthold`).
    goes_on: Held,
    /// Upload memory could not be had: the thread ends.
    failed: bool,
}

/// What was done while all was wanted at once, for the log.
#[derive(Default)]
struct Haste {
    rounds: u32,
    read: u32,
    built: u32,
    blind: u32,
    ms: f32,
}

/// The scene the thread goes on with.
#[derive(Default)]
struct Held(Option<Tops>);
impl Held {
    /// The scene of a round, from what came for it.
    fn next(&mut self, tops: Option<Tops>, still: Option<[V; 2]>) -> Option<Tops> {
        if let Some(tops) = tops {
            // (A frame that is no look ends the rest, whatever came behind it.)
            self.0 = tops.held.is_some().then(|| tops.clone());
            if self.0.is_none() || still.is_none() {
                return Some(tops);
            }
        }
        self.0.as_ref().zip(still).map(|(t, cameras)| t.about(cameras))
    }
}

/// `told` without the listings of a structure that is listed again behind them: at a new place the title lists the same thousand
/// structures in frame after frame.
fn the_last(mut told: Vec<Told>) -> Vec<Told> {
    let mut behind = HashSet::new();
    let mut keep: Vec<bool> = told
        .iter()
        .rev()
        .map(|t| match t {
            Told::Listed(names, _) => behind.insert(*names),
            _ => true,
        })
        .collect();
    told.retain(|_| keep.pop().unwrap_or(true));
    told
}

impl Work {
    fn new() -> Work {
        if whole::on() && cfg!(not(test)) { Work::of_all() } else { Work::with(ring::reach()) }
    }
    /// With all of the title's scene.
    fn of_all() -> Work {
        let mut w = Work::with(0.0);
        let own = whole::Whole::bytes();
        let end = pool_bytes() - kept_bytes();
        w.free = Ranges(BTreeMap::from([(TOP_BYTES, end - TOP_BYTES - own)]));
        w.whole = Some(Box::new(whole::Whole::new(end - own)));
        w
    }
    /// With a ring that reaches so far (0: none).
    fn with(ring: f32) -> Work {
        let end = pool_bytes() - kept_bytes();
        let ring = ring::Ring::new(ring, end);
        Work {
            known: Vec::new(),
            unused: Vec::new(),
            by_name: BTreeMap::new(),
            asked_for: Vec::new(),
            copy: Vec::new(),
            refused: BTreeMap::new(),
            stood: HashMap::new(),
            posed: 0,
            movers: BTreeMap::new(),
            paned: BTreeMap::new(),
            free: Ranges(BTreeMap::from([(TOP_BYTES, end - TOP_BYTES - ring.bytes())])),
            limbo: Vec::new(),
            in_tree: Set::default(),
            laid: BTreeMap::new(),
            last: 0,
            still: Still::default(),
            painted: Vec::new(),
            ring,
            whole: None,
            headed: false,
            round: 0,
            told_at: 0,
            open: None,
            said: None,
            short: 0,
            said_short: None,
            awaited: f32::NEG_INFINITY,
            now_laid: HashSet::new(),
            traced: 0,
            build_ms: 0.0,
            built: 0,
            through: 0,
            kept: 0,
            compared: Duration::ZERO,
            found: 0,
            held: 0,
            fresh: HashMap::new(),
            stand: Stand::default(),
            turns: Turns::default(),
            camera: None,
            which: None,
            hurry: false,
            haste: Haste::default(),
            boxes: Vec::new(),
            stale: 0,
            again: 0,
            boxless: f32::INFINITY,
            bodies: 0,
            ahead: [0.0; 3],
            with_gaps: 0,
            most_gaps: 0,
            speeds: Speeds::default(),
            began: None,
            without: None,
            times: HashMap::new(),
            asking: Asking::default(),
            kinds: colour::Kinds::default(),
            goes_on: Held::default(),
            failed: false,
        }
    }

    /// Until something it needs could not be had: what that was.
    fn run(mut self) -> String {
        let take = lock(&news().take);
        // The last scene, for another round over it while all is wanted at once and the frame that told it waits.
        let mut last: Option<(Tops, u64, Instant)> = None;
        loop {
            let mut news = if last.is_some() {
                match take.recv_timeout(Duration::from_millis(2)) {
                    Ok(news) => news,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => News::default(),
                    Err(_) => return "nothing can be told any more".into(),
                }
            } else {
                let Ok(news) = take.recv() else { return "nothing can be told any more".into() };
                news
            };
            if ended() {
                return "they ended".into();
            }
            take.try_iter().for_each(|more| news.and(more));
            let News { told, tops, still, n } = news;
            let tops = match self.goes_on.next(tops, still) {
                Some(tops) => Some((tops, n, Instant::now())),
                // (Not for long: the title writes the next frame's over it.)
                None => last.take().filter(|l| l.2.elapsed() < AGAIN_FOR),
            };
            let began = Instant::now();
            self.hurry = atonce::hurried();
            self.compared = Duration::ZERO;
            for t in the_last(told) {
                self.told(t);
            }
            self.parts_told();
            last = None;
            if let Some((tops, n, at)) = tops
                && self.tree(began)
            {
                let whole = self.scene(&tops, began);
                // (The frame that a cut holds up has this too, as far as its time goes.)
                if self.hurry && whole && let Some(spare) = atonce::spare() {
                    self.ring_at_once(spare);
                }
                // (With all of the scene the places are always those of this frame: a door is no body.)
                atonce::round(n, whole, self.bodies != 0 || self.whole.is_some());
                self.ring();
                last = (self.hurry && !whole).then_some((tops, n, at));
            }
            if self.failed {
                return "no upload memory for the tree".into();
            }
            self.say_haste();
            // (With vehicles or people near the title's next word is waited for, not a time: they are somewhere else in every frame.)
            if !self.hurry && self.bodies == 0 {
                let every = if self.presses() { Duration::ZERO } else if self.stand.whole < HURRIES { EVERY_AT_FIRST } else { EVERY };
                atonce::rest(every.saturating_sub(began.elapsed()).max(Duration::from_millis(5)));
            }
        }
    }
    /// Tells the title's thread whose bones it is to copy, where that is another list.
    fn parts_told(&self) {
        if !PARTS_NEWS.swap(false, Relaxed) {
            return;
        }
        let all = self.by_name.iter().filter_map(|(&n, &i)| self.known[i].as_ref().filter(|k| !k.parts.is_empty()).map(|k| (n, k.parts.clone().into()))).collect();
        *lock(&PARTS) = all;
    }
    /// Something near is missing in the tree handed over: the next round follows at once.
    fn presses(&self) -> bool {
        gaps() && !self.boxes.is_empty()
    }
    /// What a cut cost, once its time is over.
    fn say_haste(&mut self) {
        if self.hurry {
            return;
        }
        let Some((all, longest, frames, s)) = atonce::to_say() else { return };
        let h = std::mem::take(&mut self.haste);
        tracing::info!(
            "software rays: all at once for {s:.1} s: {} structures read and {} built in {} rounds of {:.0} ms in all, {} of them without word of their panes (as walls until it comes); {frames} frames waited, {longest:.0} ms at most, {all:.0} in all",
            h.read, h.built, h.rounds, h.ms, h.blind
        );
    }

    /// Whether the tree's buffer is there. Where it was not taken at the start ([`early`]) it is made once a picture asks for our rays
    /// and the card has room for it; until then what the title tells is only noted.
    fn tree(&mut self, now: Instant) -> bool {
        if TREE.get().is_some() {
            return true;
        }
        if ended() {
            return false;
        }
        if lock(&EYE).is_none_or(|(_, at)| at.elapsed() >= UNASKED) {
            // (When they ask again, the card is asked at once, and each second at first.)
            self.asking = Asking::default();
            self.why_not(now, NO_PICTURE);
            return false;
        }
        let bytes = pool_bytes();
        let before = self.asking.refused;
        let mut saw = self.asking.saw;
        let room = self.asking.next(now, || {
            let figures = crate::cardmem::figures();
            saw = figures.map_or([0; 2], |f| [f.used, f.budget]);
            has_room(figures, crate::card_memory_mb() << 20, bytes) && make(bytes)
        });
        self.asking.saw = saw;
        let [used, budget] = saw.map(|b| b >> 20);
        match room {
            Room::Wait => {
                let why = self.asking.why(bytes);
                if before == 0 {
                    // (The log's seconds are those of the refusals, not of a time under Simple lighting before.)
                    self.without = None;
                }
                if before < ASKS && self.asking.refused == ASKS {
                    static SAID: std::sync::Once = std::sync::Once::new();
                    SAID.call_once(|| tracing::warn!("software rays: {why}; asked every {} s from here on, and rooms are lit as without them until it has (said once)", ASK_LATER.as_secs()));
                }
                self.why_not(now, &why);
                false
            }
            Room::Make => {
                tracing::info!(mb = bytes >> 20, used, budget, refused = self.asking.refused, at_the_start = false, "software rays: the tree's memory taken (in MB: its size, the card's use before and the budget; 0: not known)");
                true
            }
        }
    }

    fn told(&mut self, t: Told) {
        match t {
            Told::Listed(names, raw) => {
                let said = raw.print();
                if self.is_the_same(names, said) {
                    self.kept += 1;
                    return;
                }
                match raw.shape() {
                    Ok(shape) => {
                        self.told(Told::Structure(Named { names, shape }));
                        if let Some(k) = names.iter().find(|n| **n != 0).and_then(|n| self.by_name.get(n)).and_then(|&i| self.known[i].as_mut()) {
                            k.said = said;
                        }
                    }
                    Err(why) => {
                        LEFT[why as usize].fetch_add(1, Relaxed);
                        self.told(Told::Not(names, why, raw.what()));
                    }
                }
            }
            Told::Not(names, why, what) => {
                for n in names.into_iter().filter(|&n| n != 0) {
                    self.forget(n);
                    if self.refused.len() < KNOWN {
                        self.refused.insert(n, (why, what));
                    }
                }
            }
            Told::Posed(name, poses) => self.pose(name, &poses),
            Told::Parts(name, ways) => {
                if let Some(k) = self.by_name.get(&name).and_then(|&i| self.known[i].as_mut()) {
                    k.posed_parts = ways;
                }
            }
            Told::Mover(names, m) => {
                for n in names.into_iter().filter(|&n| n != 0) {
                    if self.movers.len() < KNOWN {
                        self.movers.insert(n, m);
                    }
                }
            }
            Told::Panes(name, panes) => {
                let some = panes.iter().filter(|p| **p).count();
                if some == 0 {
                    self.paned.remove(&name);
                } else if self.paned.len() < KNOWN {
                    self.paned.insert(name, (some, panes.len()));
                }
                let Some(&i) = self.by_name.get(&name) else { return };
                let Some(k) = self.known[i].as_mut() else { return };
                // (Told again of one that was only told anew, it is no news.)
                let news = k.panes.as_ref().map_or_else(|| panes.contains(&true), |was| *was != panes);
                let late = news && (k.made.is_some() || k.size != 0 || k.clear);
                k.panes = Some(panes);
                if late && atonce::on() && k.made.is_some() {
                    k.redo = true;
                } else if late {
                    self.unmade(i);
                }
            }
            Told::Materials(name, records) => {
                if let Some(k) = self.by_name.get(&name).and_then(|&i| self.known[i].as_mut()) {
                    k.run = Some(colour::Run::new(records));
                }
            }
            Told::Gone(from, to) => {
                self.refused.retain(|&n, _| n < from || n >= to);
                self.movers.retain(|&n, _| n < from || n >= to);
                self.paned.retain(|&n, _| n < from || n >= to);
                let names: Vec<u64> = self.by_name.range(from..to).map(|(&n, _)| n).collect();
                for n in names {
                    self.forget(n);
                }
            }
            Told::Structure(Named { names, shape }) => {
                let told_so_often = self.once_more(names);
                let Some((shape, read)) = self.as_it_was(names, shape) else { return };
                let last = self.last_shape(names, &shape);
                // (What had these names is no more, whether or not there is a place for the new.)
                for n in names.into_iter().filter(|&n| n != 0) {
                    self.forget(n);
                    self.refused.remove(&n);
                }
                if self.by_name.len() >= KNOWN {
                    if let Some((at, ..)) = last.and_then(|l| l.made).map(|m| m.1) {
                        self.let_go(at, false);
                    }
                    static SAID: std::sync::Once = std::sync::Once::new();
                    SAID.call_once(|| tracing::warn!(most = KNOWN, "software rays: more structures than are kept: new ones are left out while that is so (said once)"));
                    return;
                }
                let (laid, read) = self.laid_before(&shape, read);
                let held = if shape.lasts() || self.held >= HELD { None } else { read.or_else(|| shape.read().ok()).map(Arc::new) };
                self.held += held.as_ref().map_or(0, |t| t.bytes());
                // (With all of the scene nothing that the title's rays meet is left out because it is told again and again: it stands as it was.)
                let often = if self.whole.is_some() { 0 } else { told_so_often };
                let rests = if laid.is_some() { 0 } else { often.max(if shape.may_move { RESTS } else { 0 }) };
                let mut known = Known::new(shape, (if rests > 0 { self.round + rests } else { 0 }, self.round), held);
                if let Some(t) = laid.and_then(|at| self.laid.get_mut(&at)) {
                    t.users += 1;
                    (known.made, known.print, known.scale, known.size) = (Some(t.made), t.print, t.scale, t.size);
                    // (Its own panes are asked for all the same; if they are others, it is built.)
                    (known.bounds, known.panes) = (t.bounds, t.panes.clone());
                    known.wanted = self.round;
                    known.look = known.shape.lasts().then_some(self.round + UNTOLD);
                    self.found += 1;
                    if let Some((at, ..)) = last.and_then(|l| l.made).map(|m| m.1) {
                        self.let_go(at, false);
                    }
                } else if let Some(l) = last {
                    // (It stands with the shape it had until it is built again; one that is told in every frame at most every second or so.)
                    (known.made, known.print, known.scale, known.size, known.bounds) = (l.made, l.print, l.scale, l.size, l.bounds);
                    (known.panes, known.wants, known.came, known.wanted) = (l.panes, l.wants, l.came, self.round);
                    (known.stale, known.redo) = (l.made.is_some(), l.made.is_some());
                    known.redo_from = if l.made.is_none() || told_so_often == 0 { 0 } else if l.waits { l.redo_from } else { self.round + OFTEN };
                    (known.parts, known.posed_parts) = (l.parts, l.posed_parts);
                    self.stale += 1;
                }
                let i = self.unused.pop().unwrap_or_else(|| {
                    self.known.push(None);
                    self.known.len() - 1
                });
                self.known[i] = Some(known);
                for n in names.into_iter().filter(|&n| n != 0) {
                    self.asked_for.clear();
                    if self.by_name.insert(n, i).is_none()
                        && let Some(k) = self.known[i].as_mut()
                    {
                        k.names += 1;
                    }
                }
            }
        }
    }

    /// What stood under these names, which are told anew as `shape`, for that to stand with until it is built: with [`Whole`] alone, and not where
    /// it is another kind of thing, or lies where the new one cannot. Its tree has one user more.
    fn last_shape(&mut self, names: [u64; 2], shape: &Shape) -> Option<Last> {
        self.whole.as_ref()?;
        let i = names.into_iter().filter(|&n| n != 0).find_map(|n| self.by_name.get(&n).copied())?;
        let k = self.known[i].as_ref()?;
        if shape.may_move || k.shape.may_move || k.shape.figure != shape.figure || k.shape.car != shape.car {
            return None;
        }
        if let (Some(b), Some(now)) = (&k.bounds, shape.about()) {
            let more = 0.5 + 0.5 * now.longest();
            if (0..3).any(|a| b.lo[a] < now.lo[a] - more || b.hi[a] > now.hi[a] + more) {
                return None;
            }
        }
        let out = Last { made: k.made, print: k.print, scale: k.scale, size: k.size, bounds: k.bounds, panes: k.panes.clone().filter(|_| k.shape.count == shape.count), wants: k.wants, came: k.came, parts: k.parts.clone(), posed_parts: k.posed_parts.clone(), waits: k.stale, redo_from: k.redo_from };
        if let Some((_, range, _)) = out.made {
            self.laid.get_mut(&range.0)?.users += 1;
        }
        Some(out)
    }

    /// Whether the structure with these names is the very one listed with the inputs `said` ([`Raw::print`]): its buffers are the
    /// streamed ones it named then, which are its own still. Then nothing about it is new, whether it is built, read or waits, and
    /// it was not told once more.
    fn is_the_same(&self, names: [u64; 2], said: u64) -> bool {
        let mut each = names.into_iter().filter(|&n| n != 0).map(|n| self.by_name.get(&n));
        let Some(Some(i)) = each.next() else { return false };
        each.all(|other| other == Some(i)) && self.known[*i].as_ref().is_some_and(|k| k.said == said && !k.shape.may_move && k.shape.stands())
    }

    /// The structure of these names is told once more: the rounds it must rest ([`Times::rests`]).
    fn once_more(&mut self, names: [u64; 2]) -> u64 {
        let round = self.round;
        if self.times.len() >= 2 * KNOWN {
            self.times.retain(|_, t| round < t.last + QUICK);
        }
        let told = |n| {
            let t = self.times.entry(n).or_default();
            *t = t.next(round);
            t.rests()
        };
        names.into_iter().filter(|&n| n != 0).map(told).max().unwrap_or(0)
    }

    /// Whether `shape`, told under the names of a structure that is built, is that one again, by its triangles: walls are told anew
    /// too, from other places in memory. Then its tree stays, and it neither rests nor waits; else `shape` is given back. (Of what
    /// really changes no old tree is kept: it would stand where nothing is any more.) With it what was read of it, if anything was.
    fn as_it_was(&mut self, names: [u64; 2], shape: Shape) -> Option<(Shape, Option<Read>)> {
        let mut each: Vec<u64> = names.into_iter().filter(|&n| n != 0).collect();
        each.sort_unstable();
        each.dedup();
        let Some(&i) = each.first().and_then(|n| self.by_name.get(n)) else { return Some((shape, None)) };
        let Some(k) = self.known[i].as_mut() else { return Some((shape, None)) };
        let one = each.iter().all(|n| self.by_name.get(n) == Some(&i)) && k.names as usize == each.len();
        if !one || k.made.is_none() || shape.may_move || k.shape.may_move || k.shape.count != shape.count || k.shape.triangles != shape.triangles || self.compared > SPELL {
            return Some((shape, None));
        }
        let start = Instant::now();
        let read = shape.read().ok();
        let same = read.as_ref().is_some_and(|t| t.print() == k.print);
        self.compared += start.elapsed();
        let Some(read) = read.filter(|_| same) else { return Some((shape, None)) };
        if k.held.is_none() && !shape.lasts() {
            if self.held >= HELD {
                return Some((shape, Some(read)));
            }
            self.held += read.bytes();
            k.held = Some(Arc::new(read));
        }
        k.shape = Arc::new(shape);
        self.kept += 1;
        None
    }

    /// Where the tree begins that was built of the triangles of `shape`, which has a name not known: walls are told anew under other
    /// names too, or given back first. Only what has one of its kind is read, and for a third of the round at most, so that the rest
    /// is left for building. With it what was read, `read` before or here.
    fn laid_before(&mut self, shape: &Shape, mut read: Option<Read>) -> (Option<u64>, Option<Read>) {
        if shape.may_move || self.compared > SPELL / 3 {
            return (None, read);
        }
        let start = Instant::now();
        let kind = Some(shape.kind());
        let mut at = None;
        if self.laid.values().any(|t| t.kind == kind) {
            read = read.or_else(|| shape.read().ok());
            if let Some(print) = read.as_ref().map(Read::print) {
                // (The finest, if there are more.)
                at = self.laid.iter().filter(|(_, t)| t.kind == kind && t.print == print).max_by(|a, b| a.1.scale.total_cmp(&b.1.scale)).map(|t| *t.0);
            }
        }
        self.compared += start.elapsed();
        (at, read)
    }

    /// Structure `i`, which has the tree of another telling, is read once more some rounds later, when it is wanted: what stood in
    /// its memory when it was told may have been the other's still. If it is another thing by now it is built anew.
    fn looked_at_again(&mut self, i: usize) {
        let round = self.round;
        let Some(k) = self.known[i].as_mut().filter(|k| k.look.is_some_and(|at| round >= at)) else { return };
        k.look = None;
        if k.made.is_some() && k.shape.read().is_ok_and(|t| t.print() != k.print) {
            if self.whole.is_some() {
                (k.stale, k.redo) = (true, true);
                return;
            }
            k.bounds = None;
            self.unmade(i);
        }
    }

    /// Structure `i` is built: its tree lies in the buffer.
    fn lay(&mut self, i: usize, made: (u32, (u64, u64), u32)) {
        let Some(k) = self.known[i].as_mut() else { return };
        k.redo = false;
        let was = k.made.replace(made);
        let kind = (!k.shape.may_move && !plain("shelf")).then(|| k.shape.kind());
        self.laid.insert(made.1.0, Laid { made, kind, print: k.print, scale: k.scale, size: k.size, bounds: k.bounds, panes: k.panes.clone(), users: 1, left: 0 });
        if let Some((_, range, _)) = was {
            self.let_go(range.0, false);
        }
    }

    /// A structure has the tree at `at` no more. With its last the tree goes, or is laid on the shelf (`shelve`).
    fn let_go(&mut self, at: u64, shelve: bool) {
        let Some(t) = self.laid.get_mut(&at) else { return };
        t.users -= 1;
        if t.users > 0 {
            return;
        }
        if shelve && t.kind.is_some() {
            t.left = self.round;
        } else {
            self.clear(at);
        }
    }
    /// The tree at `at` is none any more: its room is free, after the next tree if the one on the card may name it.
    fn clear(&mut self, at: u64) {
        let Some(t) = self.laid.remove(&at) else { return };
        if self.in_tree.remove(&at) {
            self.limbo.push(t.made.1);
        } else {
            self.free.give(t.made.1);
        }
    }
    /// What has lain on the shelf for [`SHELF`] rounds goes.
    fn tidy(&mut self) {
        let old: Vec<u64> = self.laid.iter().filter(|(_, t)| t.users == 0 && self.round >= t.left + SHELF).map(|t| *t.0).collect();
        old.into_iter().for_each(|at| self.clear(at));
    }

    /// A name that is none any more; the structure goes with its last.
    fn forget(&mut self, name: u64) {
        let Some(i) = self.by_name.remove(&name) else { return };
        self.asked_for.clear();
        if let Some(k) = self.known[i].as_mut() {
            k.names -= 1;
            if k.names > 0 {
                return;
            }
        }
        if let Some(k) = self.known[i].take() {
            self.held -= k.held.as_ref().map_or(0, |t| t.bytes());
            if let Some((_, range, _)) = k.made {
                self.let_go(range.0, true);
            }
        }
        self.fresh.remove(&i);
        self.ring.gone(i);
        if let Some(w) = self.whole.as_mut() {
            w.gone(i);
        }
        PARTS_NEWS.store(true, Relaxed);
        self.unused.push(i);
    }

    /// The structure of that name stands so now: where that is another pose than it was read in, it is read and built again. What is
    /// known of its panes stays.
    fn pose(&mut self, name: u64, now: &[shape::Pose]) {
        let round = self.round;
        let Some(&i) = self.by_name.get(&name) else { return };
        let Some(k) = self.known[i].as_mut() else { return };
        if self.posed >= POSED_MOST || (k.posed != 0 && round < k.posed + POSED_AGAIN) || !Arc::get_mut(&mut k.shape).is_some_and(|s| s.pose(now)) {
            return;
        }
        self.posed += 1;
        POSED.fetch_add(1, Relaxed);
        let stands = self.whole.is_some() && k.made.is_some();
        (k.posed, k.look) = (round.max(1), None);
        if stands {
            (k.stale, k.redo) = (true, true);
        } else {
            k.bounds = None;
        }
        if let Some(t) = k.held.take() {
            self.held -= t.bytes();
            if let Ok(t) = k.shape.read() {
                self.held += t.bytes();
                k.held = Some(Arc::new(t));
            }
        }
        self.fresh.remove(&i);
        self.ring.gone(i);
        if stands {
            // (Its other pose stands until this one is built.)
            if let Some(w) = self.whole.as_mut() {
                w.asks_no_more(i);
            }
            return;
        }
        if let Some(w) = self.whole.as_mut() {
            w.gone(i);
        }
        self.unmade(i);
    }

    /// Structure `i` is to be built anew.
    fn unmade(&mut self, i: usize) {
        let Some(k) = self.known[i].as_mut() else { return };
        (k.size, k.clear, k.redo) = (0, false, false);
        if let Some((_, range, _)) = k.made.take() {
            self.let_go(range.0, false);
        }
    }

    /// Reads the triangles of structure `i`, and its box with them.
    fn triangles(&mut self, i: usize) -> Option<Arc<Read>> {
        if let Some(t) = self.fresh.remove(&i) {
            return Some(t);
        }
        let got = self.known[i].as_ref()?.got(self.round)?;
        self.took(i, got)
    }
    /// What [`Known::got`] gave for structure `i` is noted.
    fn took(&mut self, i: usize, got: Got) -> Option<Arc<Read>> {
        let round = self.round;
        let k = self.known[i].as_mut()?;
        let (t, bounds) = match got {
            Ok(got) => got,
            Err(why) => {
                (k.bad, k.why, k.tries) = (Some(round), why, k.tries.saturating_add(1));
                return None;
            }
        };
        k.bad = None;
        // (Its memory was not filled when it was told: from now on this copy is what counts.)
        if k.held.is_none() && !k.shape.lasts() {
            if self.held >= HELD {
                (k.bad, k.why) = (Some(round), "no room to hold its triangles");
                return None;
            }
            self.held += t.bytes();
            k.held = Some(t.clone());
        }
        if std::mem::take(&mut k.stale) {
            k.bounds = Some(bounds);
        }
        k.bounds.get_or_insert(bounds);
        k.short = match k.short {
            // (Only what is read from the streamed buffers again is another by then.)
            (n, _) if t.short && n < SHORT_AGAIN.len() as u8 && k.held.is_none() => (n + 1, round + SHORT_AGAIN[usize::from(n)]),
            (n, _) => (n, 0),
        };
        if k.shape.figure && k.parts.len() != t.parts.len() {
            k.parts = t.parts.clone();
            PARTS_NEWS.store(true, Relaxed);
        }
        Some(t)
    }

    /// The instances of the title's top level that holds the most of what is known, those near the camera, nearest first; and
    /// those whose box is not known yet, by the least distance each can have.
    fn near(&mut self, tops: &Tops, began: Instant) -> (Vec<Near>, Lack) {
        // (With how far off each begins.)
        let mut best: Vec<(f32, usize, Way, u32)> = Vec::new();
        let (mut most, mut from) = (0, 0);
        let mut copy = std::mem::take(&mut self.copy);
        if self.asked_for.is_empty() {
            self.asked_for.resize(1 << 13, (0, 0));
        }
        let (ahead, camera) = (self.ahead, self.camera.map_or([0.0; 3], |c| c.0));
        // (And farther off, for the ring, every now and then.)
        let looks = self.ring.looks(self.round, camera);
        let (mut best_far, farther) = (Vec::new(), self.ring.reach);
        let reach = REACH + ahead.iter().map(|v| v * v).sum::<f32>().sqrt() + 0.1;
        for (i, &(at, count)) in tops.arrays.iter().enumerate() {
            let Some(b) = tops.array_in(i, &mut copy) else { continue };
            seen_at(4, count as usize);
            let named = |d: &[u8]| d[56..64] != [0; 8];
            if self.line_due() {
                self.strangers(at, b);
                self.movers_met(tops.cameras[1], b);
                self.far_count(at, b);
            }
            seen_at(5, b.chunks_exact(64).filter(|d| named(d)).count());
            if self.traced < 6
                && let Some(d) = b.chunks_exact(64).find(|d| named(d))
            {
                // (The first arrays with anything in them, for the log.)
                self.traced += 1;
                let w: [u32; 16] = std::array::from_fn(|k| u32::from_le_bytes([d[4 * k], d[4 * k + 1], d[4 * k + 2], d[4 * k + 3]]));
                let f = |k: usize| f32::from_bits(w[k]);
                let names: Vec<String> = self.by_name.keys().take(3).chain(self.by_name.keys().rev().take(3)).map(|n| format!("{n:#x}")).collect();
                tracing::info!(
                    "software rays: an array of {count} instances at {at:#x}: the first with a structure: {:#x}, at ({}, {}, {}), rows ({}, {}, {}) ..., \
                     words {:#x} {:#x}; cameras {:?}; names known, lowest and highest: {}",
                    u64::from(w[14]) | u64::from(w[15]) << 32, f(3), f(7), f(11), f(0), f(1), f(2), w[12], w[13], tops.cameras, names.join(" "),
                );
            }
            let (mut n, mut found, mut far) = (0, Vec::new(), Vec::new());
            for d in b.chunks_exact(64) {
                let word = |k: usize| u32::from_le_bytes([d[4 * k], d[4 * k + 1], d[4 * k + 2], d[4 * k + 3]]);
                let name = u64::from(word(14)) | u64::from(word(15)) << 32;
                if name == 0 {
                    continue;
                }
                let kept = &mut self.asked_for[(name.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 51) as usize];
                if kept.0 != name {
                    *kept = (name, self.by_name.get(&name).map_or(u32::MAX, |&of| of as u32));
                }
                if kept.1 == u32::MAX {
                    continue;
                }
                let of = kept.1 as usize;
                let way: Way = std::array::from_fn(|k| f32::from_bits(word(k)));
                if (word(12) >> 24) & MASK == 0 || !way.iter().all(|v| v.is_finite()) {
                    continue;
                }
                n += 1;
                // (Most of the title's things are far off: no more than a ball about each is asked.)
                let away = (way[3] * way[3] + way[7] * way[7] + way[11] * way[11]).sqrt();
                let most = match self.known[of].as_ref().and_then(|k| k.bounds) {
                    Some(b) => {
                        let (wide, large) = ((0..3).map(|k| b.lo[k].abs().max(b.hi[k].abs()).powi(2)).sum::<f32>(), (0..12).filter(|k| k % 4 != 3).map(|k| way[k] * way[k]).sum::<f32>());
                        (wide * large).sqrt() * 1.001 + reach
                    }
                    None => 150.0,
                };
                let object = word(12) >> 10 & 0x1FFF;
                if away <= most {
                    found.push((away, of, way, object));
                }
                if looks && away <= most + farther {
                    far.push((away, of, way, object));
                }
            }
            seen_at(6, n);
            if n > most {
                (best, best_far, most, from) = (found, far, n, at);
            }
        }
        self.copy = copy;
        if looks {
            best_far.iter_mut().for_each(|f| f.3 = room_number(tops.rooms.as_deref(), f.3));
            self.ring.see(self.round, camera, best_far);
        }
        if self.line_due() {
            tracing::info!("software rays: {}", self.panes_met(tops, from));
        }
        // The places are about the camera. What stands far off by its origin is not read for its box unless it can be large.
        best.sort_by(|a, b| a.0.total_cmp(&b.0));
        // (What the camera drives up to is near before it is there.)
        let least_of = |b: &Box3| b.distance([0.0; 3]).min(b.distance(ahead));
        let mut near = Vec::new();
        let mut add = |of: usize, way: Way, object: u32, bounds: Box3| {
            let b = bounds.carried(&way);
            let distance = b.distance([0.0; 3]);
            if least_of(&b) <= REACH && b.longest() >= SMALL {
                near.push(Near { of, room: room_number(tops.rooms.as_deref(), object), way, bounds: b, distance });
            }
        };
        // Those never read, by the least distance their header leaves them (0 without one).
        let mut unread: Vec<(f32, usize, Way, u32)> = Vec::new();
        let round = self.round;
        let mut unfilled: Vec<Gap> = Vec::new();
        for (away, of, way, object) in best {
            let Some(k) = self.known[of].as_mut() else { continue };
            if round < k.from {
                continue;
            }
            if let Some(b) = k.bounds {
                add(of, way, object, b);
            } else if !k.rests(round) && away <= 150.0 {
                let about = *k.about.get_or_insert_with(|| k.shape.about());
                let least = about.map_or(0.0, |b| least_of(&b.carried(&way)));
                if least <= REACH {
                    unread.push((least, of, way, object));
                }
            } else if k.bad.is_some() && k.tries < TRIES && away <= 150.0 {
                let about = k.about.get_or_insert_with(|| k.shape.about()).map(|b| b.carried(&way));
                unfilled.extend(about.filter(|b| least_of(b) <= REACH).map(|b| (b, k.shape.body(), tree::EVERY)));
            }
        }
        unread.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut unknown = Lack::NONE;
        self.boxes = unfilled;
        self.boxless = f32::INFINITY;
        let mut fresh: usize = self.fresh.values().map(|t| t.bytes()).sum();
        let mut each = HashSet::new();
        let ask: Vec<usize> = unread.iter().map(|u| u.1).filter(|&of| each.insert(of)).collect();
        let hands = atonce::hands(self.hurry || ask.len() > MANY);
        let mut had: HashMap<usize, Arc<Read>> = HashMap::new();
        for some in ask.chunks(if hands > 1 { 4 * hands } else { 1 }) {
            // (Half of the round is left for building; what is read here is built from the same triangles.)
            if fresh >= if self.hurry { FRESH_AT_ONCE } else { FRESH } || began.elapsed() >= self.spell() / 2 {
                break;
            }
            let got = {
                let known = &self.known;
                atonce::beside(some, hands, |&of| known[of].as_ref().and_then(|k| k.got(round)))
            };
            for (&of, got) in some.iter().zip(got) {
                if let Some(t) = got.and_then(|got| self.took(of, got)) {
                    fresh += t.bytes();
                    had.insert(of, t);
                }
            }
        }
        if self.hurry {
            self.haste.read += had.len() as u32;
        }
        for (least, of, way, object) in unread {
            let near = || self.known[of].as_ref().and_then(|k| k.bounds).is_some_and(|b| least_of(&b.carried(&way)) <= REACH);
            if had.contains_key(&of) && near() && let Some(t) = had.remove(&of) {
                self.fresh.insert(of, t);
            }
            match self.known[of].as_ref() {
                Some(Known { bounds: Some(b), .. }) => add(of, way, object, *b),
                // (What cannot be read holds nothing up: it is tried again.)
                Some(k) if !k.rests(round) => {
                    unknown.add(of, least, round < k.came + YOUNG);
                    match k.about.flatten() {
                        Some(b) => self.boxes.push((b.carried(&way), k.shape.body(), tree::EVERY)),
                        None => self.boxless = self.boxless.min(least),
                    }
                }
                _ => {}
            }
        }
        near.sort_by(|a, b| a.distance.total_cmp(&b.distance));
        let mut bodies = [0; 2];
        near.retain(|n| {
            let Some((which, most)) = self.known[n.of].as_ref().and_then(|k| if k.shape.car { Some((0, CARS_MOST)) } else { k.shape.figure.then_some((1, PEOPLE_MOST)) }) else { return true };
            bodies[which] += 1;
            if bodies[which] > most {
                self.boxes.push((n.bounds, true, tree::EVERY));
            }
            bodies[which] <= most
        });
        self.bodies = bodies[0] + bodies[1];
        if let Some(cut) = near.get(MOST) {
            self.boxless = self.boxless.min(cut.distance);
        }
        near.truncate(MOST);
        seen_at(7, near.len());
        (near, unknown)
    }

    /// What a round may take.
    fn spell(&self) -> Duration {
        if self.hurry { SPELL_AT_ONCE } else { SPELL }
    }

    /// Room for `len` bytes: free, or made by letting go of what no tree handed over names: what is on the shelf, then the longest unwanted.
    fn room(&mut self, len: u64) -> Option<(u64, u64)> {
        loop {
            if let Some(r) = self.free.take(len) {
                return Some(r);
            }
            let shelved = self.laid.iter().filter(|(at, t)| t.users == 0 && !self.in_tree.contains(at)).min_by_key(|t| t.1.left).map(|t| *t.0);
            if let Some(at) = shelved {
                self.clear(at);
                continue;
            }
            let free = |k: &&Known| k.wanted < self.round && k.made.is_some_and(|(_, range, _)| !self.in_tree.contains(&range.0));
            let oldest = (0..self.known.len()).filter_map(|i| self.known[i].as_ref().filter(free).map(|k| (k.wanted, i))).min()?;
            if let Some((_, range, _)) = self.known[oldest.1].as_mut().and_then(|k| k.made.take()) {
                self.let_go(range.0, false);
            }
        }
    }

    /// The same, and where there is none in one piece, what counts less than `rank` gives way (`ranks`, by structure): the room is there at once, or
    /// after the next tree where the one on the card names what lay there. While it is waited for nothing that counts less takes room: what
    /// gave way would be back in a part of that very row, and give way again in every round.
    fn room_before(&mut self, len: u64, rank: f32, ranks: &Few<usize, f32>) -> Option<(u64, u64)> {
        if rank < self.awaited {
            return None;
        }
        if let Some(r) = self.room(len) {
            return Some(r);
        }
        let mut users: HashMap<u64, (f32, Vec<usize>)> = HashMap::new();
        for (i, k) in self.known.iter().enumerate() {
            let Some((_, range, _)) = k.as_ref().and_then(|k| k.made) else { continue };
            let wanted = k.as_ref().is_some_and(|k| k.wanted == self.round);
            let u = users.entry(range.0).or_default();
            u.0 = u.0.max(if wanted { ranks.get(&i).copied().unwrap_or(0.0) } else { 0.0 });
            u.1.push(i);
        }
        let mut pieces: Vec<(u64, u64, f32)> = self.free.0.iter().map(|(&at, &len)| (at, len, -1.0)).chain(self.limbo.iter().map(|r| (r.0, r.1, -1.0))).collect();
        // (What was laid in this round stays in it: its bytes are on their way to the card.)
        let counts = |at: &u64, t: &Laid| if self.now_laid.contains(at) { f32::INFINITY } else { users.get(at).map_or(if t.users == 0 { 0.0 } else { f32::INFINITY }, |u| u.0) };
        pieces.extend(self.laid.iter().map(|(at, t)| (*at, t.made.1.1, counts(at, t))));
        pieces.sort_by_key(|p| p.0);
        let row = row_for(&pieces.iter().map(|p| (p.1, p.2)).collect::<Vec<_>>(), len.next_multiple_of(256), rank)?;
        for &(at, _, r) in &pieces[row] {
            if r < 0.0 {
                continue;
            }
            match users.remove(&at) {
                Some((_, of)) => {
                    for i in of {
                        if self.known[i].as_mut().and_then(|k| k.made.take()).is_some() {
                            self.let_go(at, false);
                        }
                    }
                }
                None => self.clear(at),
            }
        }
        let got = self.free.take(len);
        if got.is_none() {
            self.awaited = rank;
        }
        got
    }

    /// Writes `bytes` for place `to` of the tree's buffer; `whole`: in one copy.
    fn put(&mut self, mut to: u64, mut bytes: &[u8], whole: bool) {
        #[cfg(test)]
        {
            tests::wrote(to, bytes);
            if tests::DRY.get() {
                return;
            }
        }
        while !bytes.is_empty() && !self.failed {
            let left = self.open.as_ref().map_or(0, |o| CHUNK - o.1);
            if left == 0 || (whole && left < bytes.len()) {
                self.send(None);
                let mut refused = 0;
                let chunk = loop {
                    if let Some(c) = Chunk::take() {
                        break c;
                    }
                    // (The lists that hold them run, or no picture is drawn. With none made at all there is nothing to wait for but
                    // memory: a few seconds.)
                    let none = Chunk::refused();
                    refused += u32::from(none);
                    if refused > 20 || ended() {
                        self.failed = true;
                        return;
                    }
                    atonce::starves(true);
                    std::thread::sleep(Duration::from_millis(if none { 250 } else if self.hurry { 1 } else { 5 }));
                };
                atonce::starves(false);
                self.open = Some((chunk, 0, Vec::new()));
            }
            let Some((chunk, used, copies)) = self.open.as_mut() else { return };
            let n = bytes.len().min(CHUNK - *used);
            if let Some(m) = &chunk.0 {
                // SAFETY: `used + n` bytes at most of the chunk's, which are ours to write.
                unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), m.to.add(*used), n) };
            }
            copies.push((*used as u64, to, n as u64));
            *used = (*used + n).next_multiple_of(16).min(CHUNK);
            to += n as u64;
            bytes = &bytes[n..];
        }
    }
    /// Hands over what is written.
    fn send(&mut self, top: Option<bool>) {
        if let Some((chunk, _, copies)) = self.open.take()
            && !copies.is_empty()
        {
            lock(&PACKETS).push_back(Packet { chunk, copies, top });
        }
    }

    /// A round over `tops`: whether nothing near is missing that can be had.
    fn scene(&mut self, tops: &Tops, began: Instant) -> bool {
        // Whose place the tree is about: the scene's camera as the probes' pass knows it.
        let Some(eye) = lock(&EYE).filter(|(_, at)| at.elapsed() < UNASKED).map(|(eye, _)| eye) else {
            self.why_not(began, NO_PICTURE);
            return false;
        };
        let off = |c: &V| (0..3).map(|k| (c[k] - eye[k]).powi(2)).sum::<f32>();
        let finite = |c: &V| c.iter().all(|v| v.is_finite());
        let found = tops.cameras.iter().enumerate().filter(|c| finite(c.1)).min_by(|a, b| off(a.1).total_cmp(&off(b.1))).map(|(i, c)| (i, *c)).filter(|(_, c)| off(c) < 100.0 * 100.0);
        if let Some((i, _)) = found {
            self.which = Some((i, began));
        }
        // (In the first frame after a jump the picture's camera is the one of the frame before: the scene's is then the same of its two.)
        let after = || {
            let (i, at) = self.which.filter(|_| self.hurry)?;
            (began.saturating_duration_since(at) < Duration::from_secs(1) && finite(&tops.cameras[i])).then_some(tops.cameras[i])
        };
        let Some(camera) = found.map(|f| f.1).or_else(after) else {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| tracing::warn!(eye = ?eye, scene = ?tops.cameras, "software rays: the scene's camera is not the picture's; no tree while that is so (said once)"));
            self.why_not(began, "the scene's camera is not the picture's");
            return false;
        };
        self.round += 1;
        self.posed = 0;
        self.awaited = f32::NEG_INFINITY;
        self.now_laid.clear();
        self.began.get_or_insert(began);
        self.tidy();
        let before = self.camera.replace((camera, began));
        let (pace, speed) = before.map_or((Pace::Calm, 0.0), |(from, at)| {
            let (far, s) = ((0..3).map(|k| (camera[k] - from[k]).powi(2)).sum::<f32>().sqrt(), began.duration_since(at).as_secs_f32());
            (Pace::of(far, s), far / s.max(0.01))
        });
        self.ahead = [0.0; 3];
        if let Some((from, then)) = before.filter(|_| pace == Pace::Fast && gaps()) {
            let s = began.duration_since(then).as_secs_f32().max(0.01);
            let by = AHEAD.min(AHEAD_MOST / speed.max(0.01));
            self.ahead = std::array::from_fn(|k| (camera[k] - from[k]) / s * by);
        }
        if pace == Pace::Cut && atonce::on() {
            // (Nothing of the place before is met here: its room is free for this one.)
            self.in_tree.clear();
            self.empty(camera);
            if let Some(w) = self.whole.as_mut() {
                w.clear();
            }
        }
        if self.whole.is_some() {
            return self.scene_whole(tops, began, camera, (pace, speed));
        }
        let (near, mut lack) = self.near(tops, began);
        let mut waiting = 0;
        let mut full = 0;
        let round = self.round;
        // What there is room for ([`room_of`]), what counts most first ([`rank`]); only that is kept or built.
        let mut each = Set::default();
        let mut wanted: Vec<usize> = near.iter().map(|n| n.of).filter(|&of| each.insert(of)).collect();
        let mut ranks: Few<usize, f32> = Few::default();
        for n in &near {
            let r = rank(n.bounds.longest(), n.distance, self.known[n.of].as_ref().is_some_and(|k| k.made.is_some()));
            let of = ranks.entry(n.of).or_insert(r);
            *of = of.max(r);
        }
        let by_rank = |a: &usize, b: &usize| ranks[b].total_cmp(&ranks[a]);
        let mut first = wanted.clone();
        first.sort_by(by_rank);
        let size = |&of: &usize| self.known[of].as_ref().map_or(0, |k: &Known| if k.size != 0 { k.size } else { bytes_of(k.shape.triangles, !plain("trim")) });
        let fits = fitting(first.iter().map(size), room_of(pool_bytes() - self.ring.bytes()));
        for (&of, fits) in first.iter().zip(fits) {
            match self.known[of].as_mut() {
                Some(k) if fits => k.wanted = round,
                _ => full += 1,
            }
        }
        // (What was built for a smaller place than it stands at now is too coarse there.)
        let mut scales: Few<usize, f32> = Few::default();
        for n in &near {
            let s = scales.entry(n.of).or_insert(0.0);
            *s = s.max(n.scale());
        }
        let coarse: Vec<usize> = scales.iter().filter(|(of, s)| self.known[**of].as_ref().is_some_and(|k| k.made.is_some() && **s > 1.25 * k.scale)).map(|s| *s.0).collect();
        for of in coarse {
            match self.known[of].as_mut() {
                Some(k) if atonce::on() => k.redo = true,
                _ => self.unmade(of),
            }
        }
        // (In the first half of the round, so that many of them at once do not keep others from being built.)
        for &of in &wanted {
            if began.elapsed() < self.spell() / 2 && self.known[of].as_ref().is_some_and(|k| k.wanted == round) {
                self.looked_at_again(of);
            }
        }
        // (Built in the order of their distance; while something has no room, in that of what counts most: what has just given way is not to
        // be back first.)
        if self.short != 0 {
            wanted.sort_by(by_rank);
        }
        // Without room: these hold nothing up.
        let mut left_out = HashSet::new();
        let hurry = self.hurry;
        // (Where nothing stands yet no word is waited for either.)
        let bare = atonce::on() && !wanted.iter().any(|&of| self.known[of].as_ref().is_some_and(|k| k.made.is_some()));
        let mut queue = Vec::new();
        for &of in &wanted {
            let Some(k) = self.known[of].as_mut().filter(|k| k.wanted == round) else { continue };
            let again = k.redo && k.made.is_some() && round >= k.redo_from;
            if !k.lacks(round) && !again {
                continue;
            }
            let since = *k.wants.get_or_insert(round);
            if k.panes.is_none() && round < since + untold(hurry || bare) {
                waiting += 1;
            } else {
                queue.push(of);
            }
        }
        // (What there is stands meanwhile: what is missing comes first.)
        queue.sort_by_key(|&of| self.known[of].as_ref().is_some_and(|k| k.made.is_some()));
        if gaps() && self.short == 0 && queue.len() > 1 {
            // The nearest and largest first, by where the camera is and where it is going to be: what shuts the most ways.
            let mut shuts: Few<usize, f32> = Few::default();
            for n in &near {
                let v = n.bounds.longest() / (1.0 + n.distance.min(n.bounds.distance(self.ahead)));
                let most = shuts.entry(n.of).or_insert(v);
                *most = most.max(v);
            }
            queue.sort_by(|a, b| {
                let of = |i: &usize| (self.known[*i].as_ref().is_some_and(|k| k.made.is_some()), -shuts.get(i).copied().unwrap_or(0.0));
                let (a, b) = (of(a), of(b));
                a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
            });
        }
        self.build_these(&queue, (&ranks, &scales), began, (&mut waiting, &mut full, &mut left_out));
        self.short = if full == 0 { 0 } else { self.short + 1 };
        self.say_short(&near, &left_out);
        // How far nothing is missing.
        let mut have = 0;
        for n in &near {
            let Some(k) = self.known[n.of].as_ref().filter(|k| k.wanted == round) else { continue };
            if k.made.is_some() {
                have += 1;
            } else if k.lacks(round) && !left_out.contains(&n.of) {
                lack.add(n.of, n.distance, round < k.came + YOUNG);
            }
        }
        // (Nearest first: what else was read waits for its turn, unless it is wanted no more.)
        self.fresh.retain(|&i, _| self.known[i].as_ref().is_some_and(|k| k.wanted == round && k.lacks(round)));
        let was = self.stand;
        self.turns.titles = crate::screenprobes::title::able();
        if gaps() {
            let gap = |n: &&Near| self.known[n.of].as_ref().is_some_and(|k| k.lacks(round));
            // (What has no room is as unknown to a ray as what is not built yet.)
            let more: Vec<Gap> = near.iter().filter(gap).map(|n| (n.bounds, self.known[n.of].as_ref().is_some_and(|k| k.shape.body()), tree::EVERY)).collect();
            self.boxes.extend(more);
            self.boxless = self.boxless.min(nearest_only(&mut self.boxes));
            self.with_gaps += u32::from(!self.boxes.is_empty());
            self.most_gaps = self.most_gaps.max(self.boxes.len() as u32);
        } else {
            self.boxes.clear();
        }
        self.stand = if gaps() { self.turns.held_not(was, Stand::with_gaps(have, self.boxless)) } else { self.turns.after(was, have, &lack, pace) };
        self.speeds.saw(speed, pace);
        if was.on != self.stand.on {
            let s = self.began.map_or(0.0, |b| b.elapsed().as_secs_f32());
            tracing::info!(
                "software rays: {} {s:.1} s after the first round, with the tree whole to {:.1} m: {have} instances in it, {} missing{}; {} starts and {} stops so far; the camera {}",
                if self.stand.on { "they start" } else { "they stop" }, self.stand.whole, lack.count, self.missing(&lack), self.turns.starts, self.turns.stops,
                if pace == Pace::Cut { "was cut to here".to_owned() } else { format!("at {speed:.0} m/s") },
            );
        }
        if self.stand.on {
            self.without = None;
        } else if let Some(s) = self.without_for(began) {
            let wait = if self.turns.wait > 0 { format!(", {} rounds to wait after {} stops", self.turns.wait, self.turns.stops) } else { String::new() };
            tracing::info!("software rays: none for {s:.0} s now{wait}: {have} instances in the tree, {} missing{}", lack.count, self.missing(&lack));
        }
        self.top(&near, camera, waiting, full);
        if crate::rthold::asked() {
            crate::rthold::settled(self.stand.on && lack.count == 0 && waiting == 0);
        }
        self.way_here();
        if hurry {
            self.haste.rounds += 1;
            self.haste.ms += began.elapsed().as_secs_f32() * 1e3;
        }
        lack.count == 0
    }

    /// Builds the structures of `queue`, as far as the round's time and the room go: those left for later, those without room, and which those are.
    /// By their numbers: how much each counts, and how large it stands.
    fn build_these(&mut self, queue: &[usize], (ranks, scales): (&Few<usize, f32>, &Few<usize, f32>), began: Instant, (waiting, full, left_out): (&mut usize, &mut usize, &mut HashSet<usize>)) {
        let (round, hurry) = (self.round, self.hurry);
        // Several at a time; one by one while something has no room, as each may make room or take it.
        // (All of them too where much is new at once: a district listed late.)
        let hands = atonce::hands(hurry || queue.len() > MANY);
        let mut rest = queue;
        // Built again for nothing: these stand as they are, and are not tried in every round.
        let mut no_room = Vec::new();
        while !rest.is_empty() {
            let (some, after) = rest.split_at(rest.len().min(if hands > 1 && self.short == 0 && *full == 0 { 3 * hands } else { 1 }));
            rest = after;
            if began.elapsed() > self.spell() {
                *waiting += some.len();
                continue;
            }
            let start = Instant::now();
            let mut jobs = Vec::with_capacity(some.len());
            // (Built once, its bytes are known: the room is found before it is built again. Of several it is looked for afterwards.)
            let mut ready = None;
            for &of in some {
                let Some(k) = self.known[of].as_ref() else { continue };
                let (size, stands) = (k.size, k.made.is_some());
                let mut none = ranks[&of] < self.awaited;
                if !none && some.len() == 1 && size != 0 {
                    ready = self.room_before(size, ranks[&of], ranks);
                    none = ready.is_none();
                }
                if none {
                    if stands {
                        no_room.push(of);
                    } else {
                        *full += 1;
                        left_out.insert(of);
                    }
                    continue;
                }
                jobs.push(Job { of, scale: scales.get(&of).copied().unwrap_or(1.0), read: self.fresh.remove(&of) });
            }
            // (The largest are begun first: the others fill the time beside them.)
            jobs.sort_by_key(|j| std::cmp::Reverse(self.known[j.of].as_ref().map_or(0, |k| k.shape.triangles)));
            let all = {
                let known = &self.known;
                atonce::beside(&jobs, hands, |j| known[j.of].as_ref().map(|k| j.done(k, round, !hurry)))
            };
            for (job, built) in jobs.iter().zip(all) {
                let of = job.of;
                let mut ready = ready.take();
                let Some(built) = built else { continue };
                if built.got.and_then(|got| self.took(of, got)).is_none() {
                    ready.into_iter().for_each(|r| self.free.give(r));
                    continue;
                }
                let Some(k) = self.known[of].as_mut() else { continue };
                self.through += built.through;
                let Some(mut words) = built.words else {
                    ready.into_iter().for_each(|r| self.free.give(r));
                    // (What was a wall is all pane.)
                    self.unmade(of);
                    if let Some(k) = self.known[of].as_mut() {
                        (k.scale, k.print, k.clear) = (job.scale, built.print, true);
                    }
                    continue;
                };
                let bytes = (words.words.len() as u64 * 4).next_multiple_of(256);
                let (stands, blind) = (k.made.is_some(), k.panes.is_none());
                if !stands {
                    k.size = bytes;
                }
                // (A room kept for the size it had, if that is not its size now.)
                if let Some(r) = ready.take_if(|r| r.1 < bytes) {
                    self.free.give(r);
                }
                let Some(range) = ready.or_else(|| self.room_before(bytes, ranks[&of], ranks)) else {
                    if self.known[of].as_ref().is_some_and(|k| k.made.is_some()) {
                        no_room.push(of);
                    } else {
                        *full += 1;
                        left_out.insert(of);
                    }
                    continue;
                };
                if let Some(k) = self.known[of].as_mut() {
                    (k.scale, k.print, k.size) = (job.scale, built.print, bytes);
                }
                let root = words.placed(range.0);
                self.put(range.0, as_bytes(&words.words), false);
                self.lay(of, (root, range, built.count));
                self.now_laid.insert(range.0);
                self.built += 1;
                if hurry {
                    self.haste.built += 1;
                    self.haste.blind += u32::from(blind);
                }
            }
            self.build_ms += start.elapsed().as_secs_f32() * 1e3;
        }
        for of in no_room {
            if let Some(k) = self.known[of].as_mut() {
                k.redo_from = round + AGAIN;
            }
        }
    }

    /// Says, once a minute at most, that something close by has had no room for a second and more.
    fn say_short(&mut self, near: &[Near], left_out: &HashSet<usize>) {
        const ROUNDS: u32 = 20;
        if self.short < ROUNDS || self.said_short.is_some_and(|s| s.elapsed() < Duration::from_secs(60)) {
            return;
        }
        let without = |n: &&Near| n.distance <= REACH && (left_out.contains(&n.of) || self.known[n.of].as_ref().is_some_and(|k| k.wanted != self.round));
        let close: Vec<&Near> = near.iter().filter(without).collect();
        // (`near` is by the distance.)
        let Some(n) = close.first() else { return };
        tracing::warn!(
            "software rays: {} things within {REACH:.0} m have no room in the tree's {} MB (LARP_SWRT_MB): the nearest is {:.1} m long, {:.1} m off, {} triangles; what rays meet there is not known",
            close.len(),
            pool_bytes() >> 20,
            n.bounds.longest(),
            n.distance,
            self.known[n.of].as_ref().map_or(0, |k| k.shape.triangles),
        );
        self.said_short = Some(Instant::now());
    }

    /// The nearest thing missing, for the log.
    fn missing(&self, lack: &Lack) -> String {
        let Some((i, k)) = lack.which.and_then(|i| Some((i, self.known[i].as_ref()?))) else { return String::new() };
        let name = self.by_name.iter().find(|n| *n.1 == i).map_or(0, |n| *n.0);
        let told = self.times.get(&name).map_or(0, |t| t.all);
        let resting = self.known.iter().flatten().filter(|k| self.round < k.from).count();
        format!(
            ", the nearest {:.1} m off ({name:#x}, {} triangles, told {told} times, known for {} rounds: {}); {resting} left out until they rest",
            lack.nearest, k.shape.triangles, self.round.saturating_sub(k.came), k.waits_for(self.round),
        )
    }
    /// The rays do not run at `now`: for how many seconds, when the log is to say why ([`SAYS`]).
    fn without_for(&mut self, now: Instant) -> Option<f32> {
        let (since, says) = self.without.get_or_insert((now, SAYS));
        let s = now.duration_since(*since).as_secs_f32();
        (s >= *says).then(|| {
            *says *= 2.0;
            s
        })
    }
    fn why_not(&mut self, now: Instant, why: &str) {
        if let Some(s) = self.without_for(now) {
            tracing::info!("software rays: none for {s:.0} s now: {why}");
        }
    }

    /// Whether this round ends with the line on the way here: every ten seconds, the first sooner.
    fn line_due(&self) -> bool {
        let n = self.round - self.told_at;
        n >= 200 || (self.told_at == 0 && n >= 40)
    }

    /// Says which instances of an array have a structure that is not one of ours, by structure, the nearest first, and why.
    fn strangers(&self, at: u64, array: &[u8]) {
        let mut all: BTreeMap<u64, (u32, f32, u32, f32)> = BTreeMap::new();
        let mut moving = 0;
        for d in array.chunks_exact(64) {
            let w: [u32; 16] = std::array::from_fn(|k| u32::from_le_bytes([d[4 * k], d[4 * k + 1], d[4 * k + 2], d[4 * k + 3]]));
            let f = |k: usize| f32::from_bits(w[k]);
            let name = u64::from(w[14]) | u64::from(w[15]) << 32;
            let ours = self.by_name.get(&name).and_then(|&i| self.known[i].as_ref()).is_some_and(|k| k.bad.is_none() && self.round >= k.from);
            let met = (w[12] >> 24) & MASK != 0;
            if name == 0 || (ours && met) {
                continue;
            }
            if matches!(self.refused.get(&name), Some((Not::Moves, _))) {
                moving += 1;
                continue;
            }
            let far = (f(3).powi(2) + f(7).powi(2) + f(11).powi(2)).sqrt();
            let s = all.entry(name).or_insert((0, f32::INFINITY, 0, 0.0));
            s.0 += 1;
            s.2 |= w[12] >> 24;
            if far < s.1 {
                s.1 = far;
                s.3 = (f(0).powi(2) + f(4).powi(2) + f(8).powi(2)).sqrt();
            }
        }
        let instances: u32 = all.values().map(|s| s.0).sum();
        let mut near: Vec<_> = all.iter().collect();
        near.sort_by(|a, b| a.1.1.total_cmp(&b.1.1));
        let why = |n: &u64| match (self.by_name.contains_key(n), self.refused.get(n)) {
            (true, _) => match self.by_name.get(n).and_then(|&i| self.known[i].as_ref()) {
                Some(k) if k.bad.is_some() => format!("not readable ({}), {} triangles", k.why, k.shape.triangles),
                Some(k) => format!("{}, {} triangles, box {:.1?}", if self.round < k.from { "may move, or told anew too often" } else { "not in the rays' mask" }, k.shape.triangles, k.bounds.map(|b| b.longest())),
                None => String::new(),
            },
            (_, Some((why, [flags, count]))) => format!("{why:?}, flags {flags:#x}, {count} geometries"),
            _ => "never told".to_string(),
        };
        let line: Vec<String> =
            near.iter().take(24).map(|(n, s)| format!("{n:#x} x{} at {:.1} m, mask {:#x}, scale {:.2}: {}", s.0, s.1, s.2, s.3, why(n))).collect();
        tracing::info!(
            "software rays: strangers in the array at {at:#x} ({} instances): {moving} moving; {instances} others of {} structures; {}",
            array.len() / 64,
            all.len(),
            line.join("; ")
        );
    }

    /// How much of what stands still could be read farther off than our tree reaches, by the distance of its box or, where none is known,
    /// of its origin: what a coarse tree of the distance would be made of.
    fn far_count(&self, at: u64, array: &[u8]) {
        const TO: [f32; 5] = [REACH, 64.0, 128.0, 256.0, f32::INFINITY];
        // Instances, their triangles, structures, those structures' triangles, instances whose memory is not there, of vehicles and people,
        // without a structure known here; and all their masks together.
        let mut n = [[0u64; 8]; 5];
        let mut seen: [HashSet<usize>; 5] = Default::default();
        for d in array.chunks_exact(INSTANCE) {
            let w: [u32; 16] = std::array::from_fn(|k| u32::from_le_bytes([d[4 * k], d[4 * k + 1], d[4 * k + 2], d[4 * k + 3]]));
            let way: Way = std::array::from_fn(|k| f32::from_bits(w[k]));
            let name = u64::from(w[14]) | u64::from(w[15]) << 32;
            if name == 0 || !way.iter().all(|v| v.is_finite()) {
                continue;
            }
            let known = self.by_name.get(&name).and_then(|&i| Some((i, self.known[i].as_ref().filter(|k| self.round >= k.from)?)));
            let Some((of, k)) = known else {
                let far = (way[3] * way[3] + way[7] * way[7] + way[11] * way[11]).sqrt();
                let r = TO.iter().position(|&t| far <= t).unwrap_or(4);
                (n[r][6], n[r][7]) = (n[r][6] + 1, n[r][7] | u64::from(w[12] >> 24));
                continue;
            };
            let far = k.bounds.or(k.about.flatten()).map_or_else(|| (way[3] * way[3] + way[7] * way[7] + way[11] * way[11]).sqrt(), |b| b.carried(&way).distance([0.0; 3]));
            let r = TO.iter().position(|&t| far <= t).unwrap_or(4);
            n[r][7] |= u64::from(w[12] >> 24);
            if k.shape.body() {
                n[r][5] += 1;
                continue;
            }
            if k.bad.is_some() || !k.shape.stands() {
                n[r][4] += 1;
                continue;
            }
            let t = u64::from(k.shape.triangles);
            (n[r][0], n[r][1]) = (n[r][0] + 1, n[r][1] + t);
            if seen[r].insert(of) {
                (n[r][2], n[r][3]) = (n[r][2] + 1, n[r][3] + t);
            }
        }
        let line: Vec<String> = n
            .iter()
            .zip(["to 24 m", "to 64", "to 128", "to 256", "beyond"])
            .map(|(n, to)| format!("{to}: {} instances of {} triangles, {} structures of {} ({:.1} MB as a tree), {} not readable, {} of what moves, {} without a structure known here, masks {:#x}", n[0], n[1], n[2], n[3], (n[3] * 40) as f32 / 1048576.0, n[4], n[5], n[6], n[7]))
            .collect();
        tracing::info!("software rays: what stands still in the array at {at:#x} ({} instances), by distance: {}", array.len() / INSTANCE, line.join("; "));
    }

    /// Says of each thing near the camera that the title may move what it is, where it stands and whether it is in the tree, the
    /// nearest first. The number of its triangles' places (`shape`) is the same in every run.
    fn movers_met(&self, camera: V, array: &[u8]) {
        if self.movers.is_empty() {
            return;
        }
        let mut near: Vec<(f32, V, u64, &Mover)> = Vec::new();
        for d in array.chunks_exact(64) {
            let w: [u32; 16] = std::array::from_fn(|k| u32::from_le_bytes([d[4 * k], d[4 * k + 1], d[4 * k + 2], d[4 * k + 3]]));
            let name = u64::from(w[14]) | u64::from(w[15]) << 32;
            let Some(m) = self.movers.get(&name) else { continue };
            let at = [3, 7, 11].map(|k| f32::from_bits(w[k]));
            let far = at.iter().map(|v| v * v).sum::<f32>().sqrt();
            if far <= REACH {
                near.push((far, std::array::from_fn(|k| at[k] + camera[k]), name, m));
            }
        }
        if near.is_empty() {
            return;
        }
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        let line: Vec<String> = near
            .iter()
            .take(48)
            .map(|(far, at, name, m)| {
                let state = match (m.out, self.by_name.get(name).and_then(|&i| self.known[i].as_ref())) {
                    (Some(why), _) => format!("out: {why}"),
                    (None, None) => "out: not taken".into(),
                    (None, Some(k)) if k.bad.is_some() => format!("out: not readable ({})", k.why),
                    (None, Some(k)) => {
                        let size = k.bounds.map(|b| std::array::from_fn::<f32, 3, _>(|i| b.hi[i] - b.lo[i]));
                        let how = if k.made.is_some() { "in" } else { "taken, not built" };
                        let how = if k.shape.figure { format!("{how}, a plain shape") } else { how.into() };
                        format!("{how}: at rest, {} triangles, size {size:.2?}, shape {:#x}", k.shape.triangles, k.print)
                    }
                };
                format!("{name:#x} kind {} ({}) at {at:.2?}, {far:.1} m, {} geometries, first {} triangles: {state}", m.kind, kind_word(m.kind), m.geometries, m.triangles)
            })
            .collect();
        tracing::info!("software rays: {} things the game may move within {REACH} m ({} read again for their pose since the start): {}", near.len(), POSED.load(Relaxed), line.join("; "));
    }

    /// Where the structures with panes stand, and what became of each: only of one that is built do panes let rays through, and one
    /// the rays never meet needs none. Each structure is counted once, by the instance that came furthest. `from`: the array the tree
    /// is made of.
    fn panes_met(&self, tops: &Tops, from: u64) -> String {
        // By structure (ours by its number, others by name): how far it came and what became of it, how far off the nearest such
        // instance is, its mask, its name.
        let mut all: BTreeMap<(bool, u64), (u32, &'static str, f32, u32, u64)> = BTreeMap::new();
        // Those built with no word of their panes: how far off, the mask, the name, the geometries.
        let mut wordless: BTreeMap<u64, (f32, u32, u64, u32)> = BTreeMap::new();
        for (i, &(at, _)) in tops.arrays.iter().enumerate() {
            let Some(b) = tops.array(i) else { continue };
            for d in b.chunks_exact(64) {
                let w: [u32; 16] = std::array::from_fn(|k| u32::from_le_bytes([d[4 * k], d[4 * k + 1], d[4 * k + 2], d[4 * k + 3]]));
                let (name, mask) = (u64::from(w[14]) | u64::from(w[15]) << 32, w[12] >> 24);
                let of = self.by_name.get(&name).copied();
                let known = of.and_then(|i| self.known[i].as_ref());
                let way: Way = std::array::from_fn(|k| f32::from_bits(w[k]));
                let bounds = known.and_then(|k| k.bounds).map(|b| b.carried(&way));
                let far = bounds.map_or((way[3] * way[3] + way[7] * way[7] + way[11] * way[11]).sqrt(), |b| b.distance([0.0; 3]));
                if let (Some(i), Some(k)) = (of, known.filter(|k| k.made.is_some() && k.panes.is_none())) {
                    let s = wordless.entry(i as u64).or_insert((far, mask, name, k.shape.count));
                    if far < s.0 {
                        (s.0, s.1, s.2) = (far, mask, name);
                    }
                }
                if !self.paned.contains_key(&name) {
                    continue;
                }
                let (came, what) = match (known, self.refused.get(&name)) {
                    _ if mask & MASK == 0 => (0, "not in the rays' mask"),
                    (None, Some((Not::Moves, _))) => (1, "moves"),
                    (None, Some(_)) => (1, "not taken"),
                    (None, None) => (1, "not known"),
                    _ if at != from => (1, "in another array"),
                    (Some(k), _) if k.bad.is_some() => (2, "not readable"),
                    (Some(k), _) if self.round < k.from => (2, "rests"),
                    _ if far > REACH => (3, "out of reach"),
                    _ if bounds.is_some_and(|b| b.longest() < SMALL) => (4, "too small"),
                    // (Listed anew as another thing; the word there was is the old one's.)
                    (Some(k), _) if k.made.is_some() && k.panes.is_none() => (6, "built as a wall, its word is missing"),
                    (Some(k), _) if k.made.is_some() => (6, "built without its panes"),
                    (Some(k), _) if k.clear => (6, "nothing but panes, left out"),
                    _ => (5, "not built yet"),
                };
                let s = all.entry((of.is_some(), of.map_or(name, |i| i as u64))).or_insert((came, what, far, mask, name));
                if came > s.0 || (came == s.0 && far < s.2) {
                    *s = (came, what, far, mask, name);
                }
            }
        }
        let mut each: BTreeMap<&str, usize> = BTreeMap::new();
        all.values().for_each(|s| *each.entry(s.1).or_default() += 1);
        let each: Vec<String> = each.iter().map(|(what, n)| format!("{n} {what}")).collect();
        let mut near: Vec<_> = all.values().collect();
        near.sort_by(|a, b| a.2.total_cmp(&b.2));
        let near: Vec<String> = near
            .iter()
            .take(12)
            .map(|(_, what, far, mask, name)| {
                let (some, of) = self.paned[name];
                format!("{name:#x} at {far:.1} m, mask {mask:#x}, {some} of {of} geometries: {what}")
            })
            .collect();
        let mut walls: Vec<_> = wordless.values().collect();
        walls.sort_by(|a, b| a.0.total_cmp(&b.0));
        let walls: Vec<String> =
            walls.iter().take(6).map(|(far, mask, name, of)| format!("{name:#x} at {far:.1} m, mask {mask:#x}, {of} geometries")).collect();
        let list = |v: Vec<String>, between: &str| if v.is_empty() { "none".into() } else { v.join(between) };
        format!(
            "{} structures with panes in the title's arrays: {}; the nearest: {}; {} built that still wait for word of theirs, the nearest: {}",
            all.len(),
            list(each, ", "),
            list(near, "; "),
            wordless.len(),
            list(walls, "; ")
        )
    }

    /// How far the title's scene came, every ten seconds.
    fn way_here(&mut self) {
        if !self.line_due() {
            return;
        }
        let n = self.round - self.told_at;
        self.told_at = self.round;
        let s: [f32; 8] = std::array::from_fn(|k| SEEN[k].swap(0, Relaxed) as f32);
        let took: [f32; 3] = std::array::from_fn(|k| TOOK[k].swap(0, Relaxed) as f32);
        let longest: [u64; 2] = std::array::from_fn(|k| LONGEST[k].swap(0, Relaxed));
        let panes = [PANES[0].swap(0, Relaxed), PANES[1].swap(0, Relaxed), PANES[2].load(Relaxed)];
        tracing::info!(
            "software rays: over {n} rounds: {} records looked up, {} without inputs or names, {} told as structures (known {}, left out: moving {}, without \
             triangles {}, other {}, not readable {}; geometries dropped from structures taken: format {}, size {}, memory {}); {} top levels at the hook; a round: {:.0} instances, {:.0} with a structure, {:.0} with a \
             known one, {:.0} near; on the title's thread at most {:.2} ms a frame ({:.2} of it off the processor, {} structures told in it), {:.3} on average; in {} of the rounds something near was not built yet, {} things at most; {} starts and {} stops of the rays so far; \
             word of the panes of {} structures, {} with some, {} asked for; {}; {}",
            s[0], s[1], s[2],
            self.known.iter().flatten().count(),
            LEFT[Not::Moves as usize].load(Relaxed),
            LEFT[Not::Empty as usize].load(Relaxed),
            LEFT[Not::Other as usize].load(Relaxed),
            self.known.iter().flatten().filter(|k| k.bad.is_some()).count(),
            shape::DROPPED[0].load(Relaxed),
            shape::DROPPED[1].load(Relaxed),
            shape::DROPPED[2].load(Relaxed),
            s[3], s[4] / n as f32, s[5] / n as f32, s[6] / n as f32, s[7] / n as f32,
            took[0] / 1e3,
            longest[0] as f32 / 1e3,
            longest[1],
            took[1] / 1e3 / took[2].max(1.0),
            std::mem::take(&mut self.with_gaps),
            std::mem::take(&mut self.most_gaps),
            self.turns.starts,
            self.turns.stops,
            panes[0], panes[1], panes[2],
            std::mem::take(&mut self.speeds),
            atonce::places(),
        );
    }

    /// Notes which of `near` that are in the tree moved, for the rays ([`moved`]).
    fn tell_moved(&mut self, near: &[Near], camera: V) {
        let mut now: HashMap<usize, Vec<Box3>> = HashMap::new();
        for n in near.iter().filter(|n| self.known[n.of].as_ref().is_some_and(|k| k.wanted == self.round && k.made.is_some())) {
            let to = |p: V| std::array::from_fn(|k| p[k] + camera[k]);
            now.entry(n.of).or_default().push(Box3 { lo: to(n.bounds.lo), hi: to(n.bounds.hi) });
        }
        let mut all = Vec::new();
        for (of, now) in now {
            // (A number may be another structure's by now; one not seen in the round before says nothing of this one.)
            let (seen, was) = self.stood.entry(of).or_default();
            if *seen + 1 < self.round {
                was.clear();
            }
            *seen = self.round;
            all.extend(moved_of(was, &now));
        }
        let round = self.round;
        self.stood.retain(|_, s| s.0 == round);
        if all.is_empty() {
            return;
        }
        let far = |b: &[f32; 4]| (0..3).map(|k| (b[k] - camera[k]).powi(2)).sum::<f32>();
        all.sort_by(|a, b| far(a).total_cmp(&far(b)));
        let mut to = lock(&MOVED);
        // (Those nobody took yet are the older: the new ones first.)
        all.append(&mut to);
        all.truncate(MOVED_MOST);
        *to = all;
    }

    /// Hands over a tree of nothing: what lay in it is named by no tree any more.
    fn empty(&mut self, camera: V) {
        let mut all = vec![0u32; TOP_AT as usize / 4];
        all[..tree::HEADER / 4].copy_from_slice(&tree::header(0, 0, 0, camera, REACH));
        all[tree::WHOLE] = 0;
        self.put(0, as_bytes(&all), true);
        self.send(Some(false));
        self.last = 0;
        self.still = Still::default();
        for r in std::mem::take(&mut self.limbo) {
            self.free.give(r);
        }
    }

    /// The top level over what is made of `near`, unless it is the one handed over last.
    fn top(&mut self, near: &[Near], camera: V, waiting: usize, full: usize) {
        let start = Instant::now();
        let mut in_tree = Set::default();
        let mut hash = 0xcbf29ce484222325u64;
        let mut mix = |v: u64| hash = (hash ^ v).wrapping_mul(0x100000001b3).rotate_left(23);
        // By structure, so that the camera's way past them changes nothing: what stands still, and what does not.
        let mut each: Vec<&Near> = near.iter().filter(|n| self.known[n.of].as_ref().is_some_and(|k| k.wanted == self.round && k.made.is_some())).collect();
        each.sort_by_key(|n| (self.known[n.of].as_ref().is_some_and(|k| k.shape.body()), n.of));
        let runs = self.runs(near, &each);
        let world = |n: &Near| -> [f64; 12] { std::array::from_fn(|k| f64::from(n.way[k]) + if k % 4 == 3 { f64::from(camera[k / 4]) } else { 0.0 }) };
        let (mut still, mut stands, mut moves) = (Vec::with_capacity(each.len()), Vec::with_capacity(each.len()), Vec::new());
        for n in each {
            let Some((k, (root, range, count))) = self.known[n.of].as_ref().and_then(|k| Some((k, k.made?))) else { continue };
            in_tree.insert(range.0);
            if k.shape.body() {
                moves.push((n, root, count));
            } else {
                still.push(Stood { of: n.of, is: [root, n.room, runs.of(n.of)], way: world(n), lo: std::array::from_fn(|k| f64::from(n.bounds.lo[k]) + f64::from(camera[k])) });
                stands.push((n, count));
            }
        }
        if tells_moved() {
            self.tell_moved(near, camera);
        }
        // What stands still keeps its tree, and the camera that one is about, until one of them is another or the camera has
        // gone on.
        let whole = self.stand.whole.to_bits();
        let off = (0..3).map(|k| (camera[k] - self.still.about[k]).powi(2)).sum::<f32>().sqrt();
        let anew = !stands_as(&mut self.still.of, &still) || off > DRIFTS || (off > 0.0 && self.stand.whole < REACH);
        let mut words = Vec::new();
        if anew {
            let (mut instances, mut triangles) = (Vec::with_capacity(stands.len()), 0u32);
            for (s, (n, count)) in still.iter().zip(&stands) {
                let Some(into) = tree::inverse(&n.way) else { continue };
                triangles = triangles.saturating_add(*count);
                instances.push(tree::Instance { bounds: n.bounds, into, root: s.is[0], room: s.is[1], run: s.is[2], mask: tree::EVERY, person: false, car: false });
            }
            let mut root = None;
            if let Some(mut t) = aside(|| tree::top(&instances)) {
                root = Some((t.placed(TOP_AT), t.bounds));
                words = t.words;
            }
            debug_assert!(TOP_AT + words.len() as u64 * 4 <= MOVES_AT);
            self.still = Still { about: camera, root, triangles, of: still };
        }
        let about = self.still.about;
        let by: V = std::array::from_fn(|k| camera[k] - about[k]);
        let shifted = |b: &Box3| Box3 { lo: std::array::from_fn(|k| b.lo[k] + by[k]), hi: std::array::from_fn(|k| b.hi[k] + by[k]) };
        let mut triangles = self.still.triangles;
        let mut instances = Vec::with_capacity(moves.len() + self.boxes.len());
        for (n, root, count) in moves {
            // (Its place in the world, to about a millimetre: the same as the camera moves.)
            world(n).iter().for_each(|v| mix((v * 512.0).round() as i64 as u64));
            let way: Way = std::array::from_fn(|k| n.way[k] + if k % 4 == 3 { by[k / 4] } else { 0.0 });
            let Some(into) = tree::inverse(&way) else { continue };
            let run = runs.of(n.of);
            mix(u64::from(root) ^ u64::from(n.room) << 32);
            mix(u64::from(run));
            triangles = triangles.saturating_add(count);
            let (person, car) = self.known[n.of].as_ref().map_or((false, false), |k| (k.shape.figure, k.shape.car));
            instances.push(tree::Instance { bounds: shifted(&n.bounds), into, root, room: n.room, run, mask: tree::EVERY, person, car });
        }
        for (b, body, _) in &self.boxes {
            for v in b.lo.iter().chain(&b.hi).zip([0, 1, 2, 0, 1, 2]).map(|(v, k)| f64::from(*v) + f64::from(camera[k])) {
                mix((v * 512.0).round() as i64 as u64);
            }
            mix(u64::from(*body));
            instances.push(tree::Instance { bounds: shifted(b), into: [0.0; 12], root: 0, room: 0, run: 0, mask: tree::EVERY, person: false, car: *body });
        }
        // (No tree, no rays: an empty top level starts none.)
        let count = self.still.of.len() + instances.len();
        let on = self.stand.on && count != 0;
        mix(u64::from(whole) << 1 ^ u64::from(on));
        mix(self.still.of.len() as u64);
        let painted = runs.words != self.painted;
        if !anew && !painted && hash == self.last && self.limbo.is_empty() {
            return;
        }
        self.last = hash;
        let mut all = vec![0u32; TOP_AT as usize / 4];
        let (above, root) = match aside(|| tree::top(&instances)) {
            Some(mut t) => t.beside(self.still.root, MOVES_AT),
            None => (Vec::new(), self.still.root.map_or(0, |r| r.0)),
        };
        debug_assert!(MOVES_AT + above.len() as u64 * 4 <= colour::RUNS_AT);
        all[..tree::HEADER / 4].copy_from_slice(&tree::header(root, triangles, count as u32, about, REACH));
        all[tree::WHOLE] = whole;
        // (All of it in one chunk, which one list copies: a header never stands over another's nodes.)
        let bytes = 4 * (all.len() + words.len() + above.len() + runs.words.len()) + 128;
        if self.open.as_ref().is_some_and(|o| CHUNK - o.1 < bytes) {
            self.send(None);
        }
        if !std::mem::replace(&mut self.headed, true) {
            self.put(ring::HEADER_AT, &[0; 64], true);
        }
        for (at, words) in [(TOP_AT, &words), (MOVES_AT, &above), (0, &all)] {
            if !words.is_empty() {
                self.put(at, as_bytes(words), true);
            }
        }
        if painted {
            self.put(colour::RUNS_AT, as_bytes(&runs.words), true);
            self.painted = runs.words;
        }
        self.send(Some(on));
        self.in_tree = in_tree;
        for r in std::mem::take(&mut self.limbo) {
            self.free.give(r);
        }
        self.say(count, triangles, start.elapsed().as_secs_f32() * 1e3, waiting, full);
    }

    /// The colours of what is near, each structure's once; none unless they are asked for.
    /// They are looked at in the order of `near`, and lie in that of `each`.
    fn runs(&mut self, near: &[Near], each: &[&Near]) -> colour::Runs {
        let mut runs = colour::Runs::default();
        let Some(at) = PAINT.get() else { return runs };
        let day = colour::day_now(at);
        let mut looks = colour::LOOKS;
        let mut seen = Set::default();
        for n in near {
            let Some(k) = self.known[n.of].as_mut().filter(|k| k.wanted == self.round && k.made.is_some()) else { continue };
            let Known { run: Some(run), shape, .. } = k else { continue };
            if seen.insert(n.of) {
                run.step(at, &mut self.kinds, shape, day, &mut looks);
            }
        }
        for n in each {
            if let Some(run) = self.known[n.of].as_ref().and_then(|k| k.run.as_ref())
                && !runs.has(n.of)
            {
                runs.put(n.of, run.words());
            }
        }
        runs
    }

    /// What there is, at the first tree and every ten seconds that made another.
    fn say(&mut self, instances: usize, triangles: u32, top_ms: f32, waiting: usize, full: usize) {
        if self.said.is_some_and(|s| s.elapsed() < Duration::from_secs(10)) || instances == 0 {
            return;
        }
        self.said = Some(Instant::now());
        let used = pool_bytes() - self.free.0.values().sum::<u64>();
        let made = self.known.iter().flatten().filter(|k| k.made.is_some()).count();
        let bad = self.known.iter().flatten().filter(|k| k.bad.is_some()).count();
        let shelf: Vec<u64> = self.laid.values().filter(|t| t.users == 0).map(|t| t.made.1.1).collect();
        tracing::info!(
            "software rays: a tree of {instances} instances, {triangles} triangles, {} structures; on the card {made} structures, {:.1} of {} MB; \
             {} structures built since the last line in {:.1} ms (our thread), {} told anew as they were, {} under another name or after they were gone, {} gone ones' trees kept for that ({:.1} MB), the top level in {top_ms:.2} ms; {waiting} waiting, {full} without \
             room, whole to {:.1} m; {} triangles of panes let rays through; {:.1} MB of triangles held; known {}, not readable {bad}; left out: moving {}, without triangles {}, other {}",
            self.in_tree.len(),
            used as f32 / 1048576.0,
            pool_bytes() >> 20,
            self.built,
            self.build_ms,
            self.kept,
            self.found,
            shelf.len(),
            shelf.iter().sum::<u64>() as f32 / 1048576.0,
            self.stand.whole,
            self.through,
            self.held as f32 / 1048576.0,
            self.known.iter().flatten().count(),
            LEFT[Not::Moves as usize].load(Relaxed),
            LEFT[Not::Empty as usize].load(Relaxed),
            LEFT[Not::Other as usize].load(Relaxed),
        );
        (self.built, self.build_ms, self.through, self.kept, self.found) = (0, 0.0, 0, 0, 0);
        self.say_ring();
        if let Some(at) = PAINT.get() {
            let (mut n, mut sum) = ([0; 4], [0f32; 3]);
            let runs = self.known.iter().flatten().filter(|k| k.wanted == self.round && k.made.is_some());
            let (with, without): (Vec<&Known>, Vec<&Known>) = runs.partition(|k| k.run.is_some());
            with.iter().filter_map(|k| k.run.as_ref()).for_each(|r| r.counted(&mut n, &mut sum));
            let mean = sum.map(|s| s / n[1].max(1) as f32);
            let ((kinds, read), (pictures, waiting)) = (self.kinds.told(), crate::screenprobes::means::told());
            tracing::info!(
                "title light: colours of {} geometries: {} with their material's, their mean {:.2} {:.2} {:.2}, {} that glow, {} not looked at yet, the rest grey; {} structures without a record; \
                 {read} of {kinds} kinds of material read; {pictures} pictures measured, {waiting} waited for; the day's share of the glow {:.2}",
                n[0], n[1], mean[0], mean[1], mean[2], n[2], n[3], without.len(), colour::day_now(at),
            );
        }
    }
}

fn as_bytes(w: &[u32]) -> &[u8] {
    // SAFETY: plain words read as their bytes.
    unsafe { std::slice::from_raw_parts(w.as_ptr().cast(), w.len() * 4) }
}

// The tree against the picture.

/// Whether the tree is compared with the picture, and the rays counted (`LARP_SWRT_VIEW`).
/// Whether pictures of the tree are asked for, for which it is to be as fresh as it can.
pub(crate) fn pictured() -> bool {
    viewed() || catch_folder().is_some()
}
pub(crate) fn viewed() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED.get_or_init(|| std::env::var_os("LARP_SWRT_VIEW").is_some_and(|v| !v.is_empty() && v != "0"))
}
/// The buffer's end: the light kept on surfaces (`swrt_cache.hlsli`, 4.75 MB), then the records of how even the light is.
pub(crate) const KEPT_BYTES: u64 = 5 << 20;
/// The same with the street's table before it, where there is one.
fn kept_bytes() -> u64 {
    KEPT_BYTES + crate::swrtstreet::bytes()
}
/// Whether the rooms' light is kept on their surfaces (`LARP_SWRT_CACHE=0`: every probe is traced every frame).
pub(crate) fn cached() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    // (Asked outside the answer, as the making of the device asks for this one too.)
    let rays = on();
    *ON.get_or_init(|| {
        let on = rays && !std::env::var("LARP_SWRT_CACHE").is_ok_and(|v| v.trim() == "0");
        if on {
            tracing::info!(rays = budget_asked() * 64, mb = KEPT_BYTES as f32 / 1048576.0, "software rays: rooms' light is kept on their surfaces, so many rays a frame (LARP_SWRT_RAYS; LARP_SWRT_CACHE=0 leaves it out)");
        }
        on
    })
}
/// For comparing within one run: a step `rays off|cache|sky` of a pad script (`LARP_INPUT_SCRIPT`) turns our rays off as without
/// them (the tree goes on), on with the light kept on surfaces, or on with the sky's rays too, from the next frame. Behind it,
/// with commas, how the surfaces are filled ([`Fill`]).
const LIVE: [&str; 4] = ["off", "cache", "sky", "away"];
static MODE: AtomicU64 = AtomicU64::new(u64::MAX);
static FILL: AtomicU64 = AtomicU64::new(u64::MAX);
/// How the surfaces are filled (`LARP_SWRT_FILL`, names with commas; 0: as built).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Fill {
    /// `swrt.hlsl`, `fill`: `share=<n>` a piece takes 1/n of new light (4); for timing, `nolamps`, `noshadow`.
    word: u32,
    /// `probes=<n>`: the probes a frame.
    probes: u32,
}
impl Fill {
    fn named(names: &str) -> Option<Fill> {
        let mut f = Fill::default();
        for n in names.split(',').filter(|n| !n.is_empty()) {
            let (name, v) = n.split_once('=').unwrap_or((n, "0"));
            let v: u32 = v.parse().ok()?;
            match name {
                "share" if (1..64).contains(&v) => f.word |= v,
                "nolamps" => f.word |= 1 << 17,
                "noshadow" => f.word |= 1 << 18,
                "probes" if (16..=16384).contains(&v) => f.probes = v,
                _ => return None,
            }
        }
        Some(f)
    }
}
pub(crate) fn fill() -> Fill {
    let v = FILL.load(Relaxed);
    if v != u64::MAX {
        return Fill { word: v as u32, probes: (v >> 32) as u32 };
    }
    static ASKED: OnceLock<Fill> = OnceLock::new();
    *ASKED.get_or_init(|| {
        let v = std::env::var("LARP_SWRT_FILL").unwrap_or_default();
        Fill::named(v.trim()).unwrap_or_else(|| {
            tracing::warn!("software rays: LARP_SWRT_FILL={v} is not understood: as built");
            Fill::default()
        })
    })
}
/// What the passes are told of it, and of [`night`] above it.
pub(crate) fn fill_word() -> u32 {
    fill().word | night() | crate::swrtstreet::drives() | u32::from(crate::swrttitle::summed()) << 21 | by_picture() | u32::from(!crate::swrttitle::counts()) << 23
}
/// `LARP_SWRT_SWITCH=0`: with the title's light too a lamp counts as switched when the picture says so, not when the surfaces' own light
/// does (`switch_by_pieces` in `swrt_cache.hlsli`).
fn by_picture() -> u32 {
    static WORD: OnceLock<u32> = OnceLock::new();
    *WORD.get_or_init(|| {
        let picture = std::env::var("LARP_SWRT_SWITCH").is_ok_and(|v| v.trim() == "0");
        if picture {
            tracing::info!("software rays: a lamp counts as switched when the picture changes, and its light then goes by half (LARP_SWRT_SWITCH=0)");
        }
        u32::from(picture) << 22
    })
}
/// Where the night's share lies in the fill's word (`swrt.hlsl`, `night_share`): seven bits that nothing else in it takes.
const NIGHT_AT: u32 = 24;
/// How much of the light a ray had a surface nobody has seen sends by night (`LARP_SWRT_NIGHT`, 0.3 to 1; 0.3), as the passes are
/// told it. By day it is all of it, whatever this says.
fn night() -> u32 {
    static WORD: OnceLock<u32> = OnceLock::new();
    *WORD.get_or_init(|| {
        let v = std::env::var("LARP_SWRT_NIGHT").unwrap_or_default();
        let above = night_asked(&v).unwrap_or_else(|| {
            tracing::warn!("software rays: LARP_SWRT_NIGHT={v} is not understood (0.3 to 1): 0.3");
            0
        });
        if above != 0 {
            tracing::info!(share = (30 + above) as f32 / 100.0, "software rays: by night a surface nobody has seen sends so much of the light the ray had, not 0.3 (LARP_SWRT_NIGHT)");
        }
        above << NIGHT_AT
    })
}
/// The hundredths above 0.3, 0 to 70. None: no number.
fn night_asked(v: &str) -> Option<u32> {
    if v.trim().is_empty() {
        return Some(0);
    }
    let share = v.trim().parse::<f32>().ok().filter(|s| s.is_finite())?;
    Some((share.clamp(0.3, 1.0) * 100.0).round() as u32 - 30)
}
/// A step's mode and fill, if it is one.
pub fn live_of(step: &str) -> Option<(usize, Fill)> {
    let (mode, fill) = step.split_once(',').unwrap_or((step, ""));
    Some((LIVE.iter().position(|l| *l == mode)?, Fill::named(fill)?))
}
pub fn live(mode: &str) {
    let Some((m, f)) = live_of(mode) else { return };
    FILL.store(u64::from(f.probes) << 32 | u64::from(f.word), Relaxed);
    MODE.store(m as u64, Relaxed);
    tracing::info!(frame = crate::queue::presented(), on = on(), "software rays: now {mode} (a step of the pad script)");
}
/// Whether a script has them off now.
pub(crate) fn off() -> bool {
    MODE.load(Relaxed) == 0
}
/// Whether a script has them away: as where the tree is not whole, so that the light goes over to the trace's and back in steps (`ease`).
pub(crate) fn away() -> bool {
    MODE.load(Relaxed) == 3
}
/// Whether what a room gets from outside is the sky its surfaces see (`LARP_SWRT_SKY=1`): the second kind of rays.
pub(crate) fn sky() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    // (The street's programs have none of it.)
    if crate::swrtstreet::on() {
        return false;
    }
    let mode = MODE.load(Relaxed);
    if mode < LIVE.len() as u64 {
        return mode == 2 && cached();
    }
    *ON.get_or_init(|| {
        let on = cached() && std::env::var("LARP_SWRT_SKY").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!("software rays: a room's light from outside is the sky its surfaces see (LARP_SWRT_SKY=1)");
        }
        on
    })
}
/// What a pass over the tree is told of it: its bytes, and in the bits below them what is on.
pub(crate) fn told_of(bytes: u64) -> u32 {
    bytes as u32 | u32::from(viewed()) | u32::from(keeps("day")) << 1 | u32::from(sky()) << 2 | (fill().word >> 17 & 3) << 3
}
/// Which part of the rays this frame leaves out, for timing each apart (`LARP_SWRT_PARTS=1`): none, the lamps with their rays,
/// the lamps' rays alone, in turn; its bits and its name among the card's times.
pub(crate) fn part() -> (u32, &'static str) {
    static ON: OnceLock<bool> = OnceLock::new();
    static NTH: AtomicU64 = AtomicU64::new(0);
    if !*ON.get_or_init(|| std::env::var("LARP_SWRT_PARTS").is_ok_and(|v| v.trim() == "1")) {
        return (0, "layer: software rays, rooms");
    }
    [(0, "layer: software rays, rooms"), (8, "layer: software rays, rooms without lamps"), (16, "layer: software rays, rooms without lamps' rays")][NTH.fetch_add(1, Relaxed) as usize % 3]
}

/// The one-shot capture (`LARP_SWRT_CATCH=<folder>`): its frames (`LARP_SWRT_CATCH_FRAMES`).
pub(crate) fn catch_frames() -> u32 {
    static FRAMES: OnceLock<u32> = OnceLock::new();
    *FRAMES.get_or_init(|| std::env::var("LARP_SWRT_CATCH_FRAMES").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(512).clamp(1, 4096))
}
fn catch_folder() -> Option<std::path::PathBuf> {
    std::env::var_os("LARP_SWRT_CATCH").map(std::path::PathBuf::from).filter(|f| f.is_dir())
}
/// Which frame of the capture this is, 0 to [`catch_frames`] (the last: to be read back): it begins fifteen seconds after the
/// tree first stands. None: no capture, not yet, or done.
pub(crate) fn catch_due() -> Option<u32> {
    static ASKED: OnceLock<bool> = OnceLock::new();
    static AT: Mutex<Option<(Instant, u32)>> = Mutex::new(None);
    if !*ASKED.get_or_init(|| catch_folder().is_some()) {
        return None;
    }
    let mut at = lock(&AT);
    let (began, nth) = at.get_or_insert_with(|| (Instant::now(), 0));
    // (A test does not wait.)
    if began.elapsed() < Duration::from_secs(if cfg!(test) { 0 } else { 15 }) || *nth > catch_frames() {
        return None;
    }
    *nth += 1;
    Some(*nth - 1)
}
/// What the capture made, back from the card: `catch.bin` behind its size, frames and camera, and the tree as it stood.
pub(crate) fn caught(cells: &[u8], tree: &[u8], (w, h): (u32, u32)) {
    let Some(folder) = catch_folder() else { return };
    let head: Vec<u8> = [w / 4, h / 4, catch_frames(), 0].iter().flat_map(|v| v.to_le_bytes()).collect();
    let wrote = std::fs::write(folder.join("catch.bin"), [&head, cells].concat()).and_then(|()| std::fs::write(folder.join("catch-tree.bin"), tree));
    match wrote {
        Ok(()) => tracing::info!(frames = catch_frames(), w, h, "software rays: the capture is written"),
        Err(e) => tracing::warn!("software rays: the capture is not written: {e}"),
    }
}
/// The probes on surfaces traced a frame (`LARP_SWRT_RAYS` rays, 64 a probe); those on what moves come on top.
pub(crate) fn budget() -> u32 {
    // (With the title's light no more than there are records for.)
    if crate::swrttitle::on() { budget_asked().min(crate::swrttitle::MOST) } else { budget_asked() }
}
fn budget_asked() -> u32 {
    let asked = fill().probes;
    if asked != 0 {
        return asked;
    }
    static RAYS: OnceLock<u32> = OnceLock::new();
    *RAYS.get_or_init(|| rays_asked(std::env::var("LARP_SWRT_RAYS").ok().as_deref())) / 64
}
fn rays_asked(v: Option<&str>) -> u32 {
    v.and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(20_480).clamp(4_096, 1 << 20)
}
/// The records of how even the light is, at the buffer's end where the rays are looked at (`swrt_even`).
pub(crate) const EVEN_BYTES: u64 = 4096 * 64;
/// Whether this frame's are kept: with a folder named, 90 frames in a row of every ten seconds.
pub(crate) fn even_due() -> bool {
    static AT: Mutex<Option<(Instant, u32)>> = Mutex::new(None);
    if !viewed() || !std::env::var_os("LARP_SWRT_VIEW").is_some_and(|f| std::path::Path::new(&f).is_dir()) {
        return false;
    }
    let mut at = lock(&AT);
    let (began, frames) = at.get_or_insert_with(|| (Instant::now(), 0));
    if began.elapsed() > Duration::from_secs(10) {
        (*began, *frames) = (Instant::now(), 0);
    }
    *frames += 1;
    *frames <= 90
}
/// A frame's records, back from the card, behind those before in `swrt-even.bin`.
pub(crate) fn even(records: &[u8]) {
    static FILE: Mutex<Option<std::fs::File>> = Mutex::new(None);
    let mut file = lock(&FILE);
    if file.is_none() {
        *file = std::env::var_os("LARP_SWRT_VIEW").and_then(|f| std::fs::File::create(std::path::Path::new(&f).join("swrt-even.bin")).ok());
    }
    if let Some(f) = file.as_mut() {
        let _ = std::io::Write::write_all(f, records);
    }
}
/// Whether a comparison is due, every five seconds.
pub(crate) fn view_due() -> bool {
    if !viewed() {
        return false;
    }
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = lock(&LAST);
    let due = last.is_none_or(|l| l.elapsed() > Duration::from_secs(5));
    if due {
        *last = Some(Instant::now());
    }
    due
}

/// How the tree's distances lie to the picture's, of the points where the picture has a surface nearer than the tree
/// reaches: agreeing within 5 cm and 2 %, the tree nearer, behind by less than [`BEHIND`] (the wall under its
/// lining), farther, and nothing met.
const BEHIND: f32 = 0.3;
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Match {
    points: u32,
    same: u32,
    nearer: u32,
    behind: u32,
    farther: u32,
    none: u32,
}
pub(crate) fn matched(words: &[[u32; 2]]) -> Match {
    let half = |h: u32| {
        let (e, m) = ((h >> 10 & 31) as i32, (h & 1023) as f32);
        if e == 0 { m * 2f32.powi(-24) } else { (1.0 + m / 1024.0) * 2f32.powi(e - 15) }
    };
    let mut out = Match::default();
    for w in words {
        let (tree, depth) = (half(w[0] & 0xffff), half(w[0] >> 16));
        if !(depth > 0.0 && depth < REACH) {
            continue;
        }
        out.points += 1;
        let room = 0.05 + 0.02 * depth;
        *(if tree == 0.0 {
            &mut out.none
        } else if (tree - depth).abs() <= room {
            &mut out.same
        } else if tree < depth {
            &mut out.nearer
        } else if tree <= depth + BEHIND {
            &mut out.behind
        } else {
            &mut out.farther
        }) += 1;
    }
    out
}

/// A comparison's words, `across` a row, back from the card: a line, and with a folder named two pictures side by side, the
/// tree's normals and where it agrees (grey, by depth), is nearer (red), just behind (light blue), farther (blue) or missing (green).
pub(crate) fn seen(words: Vec<[u32; 2]>, across: usize, counts: &[u32]) {
    if let [texels, lost, met, known, asked, lamps, lit, frames] = *counts {
        let f = frames.max(1);
        tracing::info!(
            "software rays: a frame, over the last {frames} with rooms: {} rays of {} probes in rooms, {} reached nothing on screen and were walked, {} met \
             a surface: {} seen before, {} not, with lamps about; {} shadow rays, {} reached their lamp",
            texels / f, texels / 64 / f, lost / f, met / f, known / f, asked / f, lamps / f, lit / f,
        );
    }
    let work = move || {
        static NTH: AtomicU64 = AtomicU64::new(0);
        let nth = NTH.fetch_add(1, Relaxed);
        let m = matched(&words);
        let share = |n: u32| 100.0 * n as f32 / m.points.max(1) as f32;
        tracing::info!(
            "software rays: comparison {nth}: of {} points of the picture within {REACH} m the tree agrees at {:.1} %, is nearer at {:.1} %, behind by less than {BEHIND} m at {:.1} %, farther at {:.1} %, has nothing at {:.1} %",
            m.points, share(m.same), share(m.nearer), share(m.behind), share(m.farther), share(m.none),
        );
        let Some(folder) = std::env::var_os("LARP_SWRT_VIEW").map(std::path::PathBuf::from).filter(|f| f.is_dir()) else { return };
        let down = words.len() / across.max(1);
        let file = folder.join(format!("swrt-{nth:03}.bmp"));
        if let Err(e) = std::fs::write(&file, picture(&words, across, down)) {
            tracing::warn!("software rays: {} not written: {e}", file.display());
        }
    };
    if let Err(e) = std::thread::Builder::new().name("software rays view".into()).spawn(work) {
        tracing::warn!("software rays: a comparison not looked at: {e}");
    }
}

fn picture(words: &[[u32; 2]], across: usize, down: usize) -> Vec<u8> {
    let row = (across * 6).next_multiple_of(4);
    let bytes = 54 + row * down;
    let mut b = Vec::with_capacity(bytes);
    b.extend(b"BM");
    b.extend((bytes as u32).to_le_bytes());
    b.extend([0, 0, 0, 0, 54, 0, 0, 0, 40, 0, 0, 0]);
    b.extend((across as u32 * 2).to_le_bytes());
    b.extend((down as u32).to_le_bytes());
    b.extend([1, 0, 24, 0]);
    b.extend([0; 24]);
    for y in (0..down).rev() {
        let line = &words[y * across..][..across];
        for w in line {
            b.extend([(w[1] >> 16) as u8, (w[1] >> 8) as u8, w[1] as u8]);
        }
        for w in line {
            let m = matched(&[*w]);
            let depth = (w[0] >> 26 & 31) as f32 + (w[0] >> 16 & 1023) as f32 / 1024.0;
            let grey = (depth * 9.0).min(255.0) as u8;
            b.extend(match (m.points, m.same, m.nearer, m.behind, m.farther) {
                (0, ..) => [40, 40, 40],
                (_, 1, ..) => [grey; 3],
                (_, _, 1, ..) => [0, 0, 255],
                (_, _, _, 1, _) => [255, 200, 120],
                (.., 1) => [255, 64, 0],
                _ => [0, 200, 0],
            });
        }
        b.resize(54 + row * (down - y), 0);
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a change of light clears ends where the shader's words behind its pieces begin, and begins where its first table does.
    #[test]
    fn the_pieces_cleared_are_the_shaders() {
        let text = include_str!("swrt_cache.hlsli");
        let number = |before: &str| -> u64 {
            let mut found = text.match_indices(before).map(|(i, b)| &text[i + b.len()..]);
            let at = found.next().unwrap_or_else(|| panic!("{before} is not there"));
            assert!(found.next().is_none(), "{before} is there twice");
            at.chars().take_while(char::is_ascii_digit).collect::<String>().parse().expect("a number")
        };
        let slots = number("static const uint CACHE_SLOTS = ");
        let (slot, sum) = (number("static const uint CACHE_SLOT = "), number("static const uint CACHE_SUM = "));
        for line in ["#define CACHE_SUMS (CACHE_AT + CACHE_SLOTS * CACHE_SLOT)", "#define CACHE_PICKS (CACHE_SUMS + CACHE_SLOTS * CACHE_SUM)"] {
            assert!(text.contains(line), "{line}");
        }
        let (whole, rooms, street) = (96 << 20, number("#define CACHE_AT (tree_bytes - "), number("#define STREET_AT (CACHE_AT - "));
        let picks = whole - rooms + slots * (slot + sum);
        for (street, first) in [(0, whole - rooms), (street, whole - rooms - street)] {
            let (from, len) = pieces_in(whole, street);
            assert_eq!((from, from + len), (first, picks), "with {street} bytes of the street's");
        }
        assert!([0, street].contains(&crate::swrtstreet::bytes()), "the street's bytes");
    }

    #[test]
    fn the_rays_a_frame_are_bounded() {
        assert_eq!([None, Some("x"), Some("0"), Some(" 8192 "), Some("99999999")].map(rays_asked), [20_480, 20_480, 4_096, 8_192, 1 << 20]);
    }

    /// The rooms are the frame's own: what the title writes over its records behind the look changes nothing.
    #[test]
    fn the_rooms_are_read_at_once() {
        let mut records = vec![[0u32; 17]; 3];
        for (r, room) in records.iter_mut().zip([0x61, 0, 0x1FFE]) {
            r[13] = 0x8000_2000 | room;
        }
        let rooms = rooms_of(records.as_ptr() as u64, 3);
        records.reverse();
        assert_eq!([0, 1, 2, 3].map(|o| room_number(Some(&rooms), o)), [0x61, 0, 0x1FFE, crate::swrttitle::NO_ROOM]);
        assert_eq!(room_number(None, 0), 0);
        assert!(rooms_of(records.as_ptr() as u64, 0).is_empty());
    }

    #[test]
    fn the_nights_share_is_bounded_and_has_bits_of_its_own() {
        assert_eq!(["", " ", "0.3", "0", "-1", "0.6", " 1 ", "7"].map(night_asked), [0, 0, 0, 0, 0, 30, 70, 70].map(Some));
        assert_eq!(["x", "nan", "inf", "0,6"].map(night_asked), [None; 4]);
        // The word's others: the share, what is left of the pieces' light, the two for timing, what moves with the rooms' mean.
        let others = Fill::named("share=63,nolamps,noshadow").expect("names").word | 255 << 8 | 1 << 20;
        assert_eq!(others & 127 << NIGHT_AT, 0);
        for above in [0, 30, 70] {
            let word = others | above << NIGHT_AT;
            assert_eq!((word >> NIGHT_AT & 127, word & !(127 << NIGHT_AT)), (above, others));
        }
        assert!(include_str!("swrt.hlsl").contains(&format!("(fill >> {NIGHT_AT} & 127u) * 0.01")), "the shader reads it there");
    }

    /// One too large for what is left does not keep out those behind it, however often it is asked.
    #[test]
    fn one_structure_too_large_leaves_the_others_in() {
        assert_eq!(fitting([300, 900, 200, 500, 100].into_iter(), 1000), [true, false, true, true, false]);
        assert_eq!(fitting([5].into_iter(), 4), [false]);
        assert!(bytes_of(1000, false) >= 64_500 && bytes_of(1000, true) % 256 == 0);
    }

    /// A wall close by comes before all that is small or far, however little is left.
    #[test]
    fn a_wall_close_by_never_gives_way_to_what_is_small_or_far() {
        let [wall, cup, tree] = [rank(3.0, 8.0, false), rank(0.2, 0.9, true), rank(12.0, 24.5, true)];
        assert!(wall > cup && cup > tree && rank(9.0, 0.0, false) > wall);
        assert!(rank(3.0, 8.0, true) > rank(3.2, 8.0, false), "nor to and fro between two alike");
        // By how large it looks: a crate right here before a wall far off, a front at 20 m before a crate at 15; whether it is there or not.
        assert!(rank(0.9, 0.0, false) > rank(8.0, 20.0, true) && rank(20.0, 20.0, false) > rank(1.0, 15.0, true));
        assert!(rank(2.0, 11.0, true) < rank(0.9, 0.0, false), "a car farther off that is there makes room for what is new right here");
        // The row of pieces that loses least: the two small ones and the gap between them, not the wall; and none where all count more.
        let pieces = [(300, 1000.5), (100, 1000.2), (50, -1.0), (100, 1000.1), (300, 1000.9)];
        assert_eq!(row_for(&pieces, 250, wall), Some(1..4));
        assert_eq!(row_for(&pieces, 50, wall), Some(2..3));
        assert_eq!((row_for(&pieces, 250, 1000.05), row_for(&pieces, 900, wall)), (None, None));
    }

    /// In a full buffer: what counts less gives its room, that in the tree on the card after the next one, and nothing is lost or there twice.
    #[test]
    fn what_counts_less_gives_its_room() {
        let _alone = lock(&ALONE);
        for on_the_card in [false, true] {
            let mut w = with_a_wall();
            let names: Vec<u64> = (0..6).map(|k| FIRST + 0x100 * k).collect();
            (1..6).for_each(|k| tell(&mut w, names[k], -(k as f32)));
            (0..40).for_each(|_| _ = round(&mut w, &names));
            let of: Vec<usize> = names.iter().map(|n| w.by_name[n]).collect();
            let made = |w: &Work| of.iter().filter(|&&i| w.known[i].as_ref().is_some_and(|k| k.made.is_some())).count();
            assert_eq!(made(&w), 6);
            let len = w.laid.values().map(|t| t.made.1.1).max().expect("some");
            w.free = Ranges(BTreeMap::new());
            w.now_laid.clear();
            if !on_the_card {
                w.in_tree.clear();
            }
            let ranks: Few<usize, f32> = of.iter().zip(1..).map(|(&i, r)| (i, r as f32)).collect();
            assert!(w.room_before(len, 0.5, &ranks).is_none() && made(&w) == 6, "none counts less");
            let got = w.room_before(len, 10.0, &ranks);
            assert_eq!((got.is_some(), w.limbo.is_empty()), (!on_the_card, !on_the_card));
            assert!(made(&w) == 5 && w.known[of[0]].as_ref().is_some_and(|k| k.made.is_none()), "that which counts least");
        }
    }

    /// What gives way for a larger one does not come back into the hole beside its old place, for then neither would ever rest.
    #[test]
    fn what_gave_way_does_not_come_back_before_what_waits() {
        let _alone = lock(&ALONE);
        const LARGE: u64 = FIRST + 0x100;
        let mut w = with_a_wall();
        let (at, size) = w.laid.values().next().map(|t| t.made.1).expect("the wall");
        // The buffer: the wall, a hole as large, and something that never gives way.
        let (behind, rest) = (at + 2 * size, w.free.0.values().sum::<u64>() - size);
        assert_eq!((w.laid.len(), w.free.0.len()), (1, 1));
        w.free = Ranges(BTreeMap::from([(at + size, size)]));
        w.laid.insert(behind, Laid { made: (0, (behind, rest), 0), kind: None, print: 0, scale: 1.0, size: rest, bounds: None, panes: None, users: 1, left: 0 });
        tell(&mut w, LARGE, -1.0);
        w.told(Told::Panes(LARGE, vec![false]));
        let of = [LARGE, FIRST].map(|n| w.by_name[&n]);
        w.known[of[0]].as_mut().expect("told").size = 2 * size;
        let made = |w: &Work| of.map(|i| w.known[i].as_ref().is_some_and(|k| k.made.is_some()));
        assert_eq!((round(&mut w, &[LARGE, FIRST]), made(&w), w.built), (0, [false, false], 0), "it gave way, and its place is free after this tree");
        round(&mut w, &[LARGE, FIRST]);
        assert_eq!((made(&w), w.built), ([true, false], 1));
        (0..5).for_each(|_| _ = round(&mut w, &[LARGE, FIRST]));
        assert_eq!((made(&w), w.built), ([true, false], 1), "and at rest");
    }

    /// Whoever asks first whether our rays run, before there is a device: it is made, asks the same, and all have their answer.
    #[test]
    fn the_first_to_ask_has_an_answer() {
        assert!(!cached() || on());
        let text = include_str!("swrt.rs").replace("\r\n", "\n");
        for (of, not) in [("pub fn on() -> bool {", "host::host()"), ("pub(crate) fn cached() -> bool {", " on()")] {
            let body = text.split(of).nth(1).and_then(|t| t.split("\n}\n").next()).expect("the function");
            assert_eq!(body.matches(not).count(), 1, "{of}");
            let inside = body.rsplit("*ON.get_or_init(|| {").next().expect("its answer");
            assert!(!inside.contains(not), "{of} asks inside its answer for what asks for it: {inside}");
        }
    }

    /// Threads that ask at once, in a program of its own, where nothing has made the device yet: some for the device, some for our
    /// rays, some for the light they keep. None waits for ever.
    #[test]
    fn all_who_ask_while_the_device_is_made_have_an_answer() {
        const CHILD: &str = "LARP_TEST_ASK_AT_ONCE";
        if std::env::var_os(CHILD).is_some() {
            let start = std::sync::Barrier::new(8);
            let said: Vec<Option<bool>> = std::thread::scope(|s| {
                let all: Vec<_> = (0..8)
                    .map(|k| {
                        let start = &start;
                        s.spawn(move || {
                            start.wait();
                            match k % 4 {
                                0 => {
                                    crate::host::host();
                                    None
                                }
                                1 => {
                                    cached();
                                    None
                                }
                                _ => Some(on()),
                            }
                        })
                    })
                    .collect();
                all.into_iter().map(|t| t.join().expect("a thread")).collect()
            });
            assert!(said.iter().flatten().all(|&s| s == on()), "one answer for all: {said:?}");
            return;
        }
        for (switch, value) in [("LARP_LIGHT_RAYS", "1"), ("LARP_SWRT", "1"), ("LARP_LIGHT_RAYS", "0")] {
            let mut child = std::process::Command::new(std::env::current_exe().expect("this program"))
                .args(["--exact", "swrt::tests::all_who_ask_while_the_device_is_made_have_an_answer"])
                .env_remove("LARP_LIGHT_RAYS")
                .env_remove("LARP_SWRT")
                .env(switch, value)
                .env(CHILD, "1")
                .stdout(std::process::Stdio::null())
                .spawn()
                .expect("a program");
            let began = Instant::now();
            let ended = loop {
                if let Some(s) = child.try_wait().expect("its state") {
                    break Some(s);
                }
                if began.elapsed() > Duration::from_secs(60) {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(50));
            };
            assert!(ended.is_some_and(|s| s.success()), "{switch}={value}: {ended:?} (none: they wait for each other)");
        }
    }

    /// The flat measured, 66 to 71 MB with the 6 that are no structures', fits also on a card of less than 8 GB; and drawn together,
    /// 30 MB of structures, has a quarter to spare.
    #[test]
    fn a_furnished_flat_fits_every_card() {
        assert_eq!([0, 6_100, 8_100].map(|c| own_mb(c, false, false)), [80, 80, 96]);
        // (`room_of` leaves out the street's table where this run has one.)
        let street = crate::swrtstreet::bytes() != 0;
        assert!(room_of(own_mb(6_100, false, street) << 20) >= 65 << 20 && room_of(64 << 20) < 60 << 20);
        assert!(room_of(own_mb(6_100, true, street) << 20) >= 30 * 5 / 4 << 20);
        // The street's table takes none of the structures' room.
        for trimmed in [true, false] {
            assert!((own_mb(8_100, trimmed, true) - own_mb(8_100, trimmed, false)) << 20 >= 2 * 4_456_448);
        }
    }

    #[test]
    fn the_rays_start_when_what_is_near_is_there() {
        let lack = |m: f32, count: usize| Lack { nearest: m, old: m, count, which: None };
        let s = Stand::default();
        // The first tree seen in play: one thing of 146.
        assert!(!s.next(1, &lack(0.5, 145)).on);
        assert!(!s.next(0, &Lack::NONE).on, "nothing about: no tree");
        let on = s.next(90, &lack(4.7, 300));
        assert_eq!(on, Stand { on: true, whole: 4.5, less: 0 });
        let full = on.next(400, &Lack::NONE);
        assert_eq!((full.on, full.whole), (true, REACH));
        // Something new comes near: the reach waits for it a while, then shrinks to it.
        let mut now = full;
        for _ in 0..GRACE {
            now = now.next(400, &lack(6.0, 3));
            assert_eq!((now.on, now.whole), (true, REACH));
        }
        assert_eq!(now.next(403, &Lack::NONE), full);
        now = now.next(400, &lack(6.0, 3));
        assert_eq!((now.on, now.whole), (true, 6.0));
        // Another place: off at once, and on again as at first.
        let gone = full.next(3, &lack(0.0, 170));
        assert!(!gone.on && !gone.next(60, &lack(3.9, 100)).on && gone.next(60, &lack(4.0, 100)).on);
        assert!(!full.next(0, &Lack::NONE).on);
        // A street that never comes to rest: always something missing far out, and now and then close by.
        let mut street = Stand::default();
        let mut off = 0;
        for i in 0..1000 {
            street = street.next(200, &lack(if i % 7 == 3 { 0.0 } else { 9.0 + (i % 5) as f32 }, 1 + i % 20));
            off += u32::from(!street.on);
        }
        assert_eq!(off, 0);
    }

    /// Always something new close by, and another each time: the rays start all the same after a while, go as far as the rest is
    /// whole, and stay. What is missing and not new still holds them back, and so does a place most of which is new.
    #[test]
    fn what_is_always_new_does_not_hold_the_rays_back() {
        let always = |old: f32| Lack { nearest: 1.0, old, count: 2, which: None };
        let after = |mut s: Stand, n: u32, have: usize, lack: Lack| {
            (0..n).for_each(|_| s = s.next(have, &lack));
            s
        };
        assert!(!after(Stand::default(), PATIENCE, 200, always(7.0)).on);
        let on = after(Stand::default(), PATIENCE + 1, 200, always(7.0));
        assert_eq!((on.on, on.whole), (true, 7.0));
        let on = after(on, 1000, 200, always(f32::INFINITY));
        assert_eq!((on.on, on.whole), (true, REACH), "the rest came");
        let near = after(on, GRACE + 1, 200, always(3.0));
        assert_eq!((near.on, near.whole), (true, 3.0), "one that is not new");
        assert!(!after(Stand::default(), 1000, 200, always(3.9)).on);
        assert!(!after(Stand::default(), 1000, 7, always(REACH)).on);
    }

    /// A first stop waits for nothing, those soon after it longer and longer; when the rays have stood a while it is forgotten.
    /// All of that at a drive's pace: at a walk no wait is longer than [`CALM`], and a cut's stop waits for nothing.
    #[test]
    fn rays_that_stop_often_wait_to_start_again() {
        let (off, on) = (Stand::default(), Stand { on: true, whole: 9.0, less: 0 });
        let mut t = Turns::default();
        // The rounds without rays between a stop and the next start, where they could start in every one.
        let pause = |t: &mut Turns, ran: u32, stop: Pace, pace: Pace| {
            let mut now = t.held(off, on, pace);
            assert!(now.on);
            (0..ran).for_each(|_| now = t.held(now, on, pace));
            now = t.held(now, off, stop);
            let mut n = 0;
            loop {
                let before = *t;
                now = t.held(now, on, pace);
                if now.on {
                    // (The next pause starts them.)
                    *t = before;
                    return n;
                }
                n += 1;
            }
        };
        let fast = |t: &mut Turns, ran| pause(t, ran, Pace::Fast, Pace::Fast);
        assert_eq!([10, 10, 10, 10, 10, 10].map(|ran| fast(&mut t, ran)), [0, 60, 120, 240, 480, 480]);
        assert_eq!([STEADY, 10].map(|ran| fast(&mut t, ran)), [0, 60]);
        assert_eq!((t.starts, t.stops), (8, 8));
        // Standing or walking, however long before the stop: never at once, and never longer than [`CALM`].
        let mut t = Turns::default();
        let calm: Vec<u32> = (0..6).map(|_| pause(&mut t, 300, Pace::Calm, Pace::Calm)).collect();
        assert_eq!(calm, [0, 60, 119, 119, 119, 119]);
        // Out of the car after a drive of many stops, turning about now and then: seconds, not half a minute.
        let mut t = Turns { row: 9, ..Turns::default() };
        let mut now = t.held(on, off, Pace::Fast);
        let waited = (1..).find(|n| {
            now = t.held(now, on, if n % 10 == 0 { Pace::Fast } else { Pace::Calm });
            now.on
        });
        assert!(waited.is_some_and(|n| (CALM..CALM * 2).contains(&n)), "{waited:?}");
        // Shot after shot of a cutscene: each stops them and has them at once; one more stop in the same shot counts as ever.
        let mut t = Turns { row: 9, ..Turns::default() };
        assert_eq!([0; 5].map(|_| pause(&mut t, 80, Pace::Cut, Pace::Calm)), [0; 5]);
        assert_eq!((t.row, pause(&mut t, 10, Pace::Calm, Pace::Calm)), (9, CALM - 1));
        // A cut ends the wait there is.
        let mut now = t.held(on, off, Pace::Fast);
        assert!(t.wait > 0);
        now = t.held(now, on, Pace::Cut);
        assert!(now.on && t.wait == 0);
    }

    /// A cutscene in the jail as a run had it: a shot in a room that stands brings 104 new things to the 412 there, the second stop in a
    /// row. By the title's light the rays go on; a cut to another place stops them, and they start in the first round they can.
    #[test]
    fn a_shot_with_new_things_does_not_take_the_titles_light() {
        let lack = |nearest: f32, old: f32, count: usize| Lack { nearest, old, count, which: None };
        let full = Stand { on: true, whole: 24.0, less: 0 };
        let shot = lack(0.0, 24.0, 104);
        assert!(!full.next(412, &shot).on, "as it was");
        let mut s = full;
        for _ in 0..GRACE * 3 {
            s = s.next_titles(412, &shot);
            assert!(s.on && s.whole == 24.0, "{s:?}");
        }
        // What is missing for long and close by does stop them.
        for _ in 0..GRACE * 3 {
            s = s.next_titles(412, &lack(0.0, 0.0, 104));
        }
        assert!(!s.on);
        let mut t = Turns { row: 3, titles: true, ..Turns::default() };
        assert!(t.after(full, 412, &shot, Pace::Calm).on);
        assert!(!Turns { titles: false, ..t }.after(full, 412, &shot, Pace::Calm).on, "our own light, also where the title's program is refused: as ever");
        // Another place with as much in the tree as is missing, its walls perhaps: not that, nor in the rounds after the cut.
        let other = lack(0.0, 24.0, 300);
        let off = t.after(full, 412, &other, Pace::Cut);
        assert!(!off.on && t.wait == 0);
        let on = t.after(off, 173, &lack(5.0, 5.0, 284), Pace::Calm);
        assert!(on.on, "what is near is there");
        let off = t.after(on, 412, &other, Pace::Calm);
        assert!(!off.on);
        assert!(t.after(off, 205, &lack(8.0, 8.0, 226), Pace::Calm).on, "at once after any stop");
        (0..CUTS).for_each(|_| _ = t.after(full, 412, &Lack::NONE, Pace::Calm));
        assert!(t.after(full, 412, &shot, Pace::Calm).on);
    }

    #[test]
    fn a_cut_is_told_from_a_drive() {
        // 100 and 200 km/h over a round, and over a second that hung; a walk; round the player; another shot; another house.
        assert_eq!([(1.4, 0.05), (2.8, 0.05), (56.0, 1.0)].map(|(m, s)| Pace::of(m, s)), [Pace::Fast; 3]);
        assert_eq!([(0.0, 0.05), (0.2, 0.033), (0.3, 0.05)].map(|(m, s)| Pace::of(m, s)), [Pace::Calm; 3]);
        assert_eq!(Pace::of(1.5, 0.05), Pace::Fast);
        assert_eq!([(15.0, 0.05), (900.0, 1.0)].map(|(m, s)| Pace::of(m, s)), [Pace::Cut; 2]);
    }

    /// The title's instances and materials in memory of ours: the panes of the structures asked for are told once.
    #[test]
    fn panes_are_told_by_the_titles_materials() {
        let record = |first: u32| -> [u32; 29] { std::array::from_fn(|k| if k == 0 { first } else { 0xFFFF_FFFF }) };
        // Nothing (first of all, as where the update before phase 78 has nothing to show); a wall and a pane; a curtain; a wall with
        // both faces.
        let mut table: Vec<[u32; 29]> = [NO_MATERIAL, 5 << 22, 5 << 22 | 1 << 14, 1 << 16 | 1 << 14, 1 << 8].map(record).to_vec();
        let instance = |first: u32, name: u64| -> [u32; 16] {
            let mut d = [0u32; 16];
            d[0] = 1f32.to_bits();
            (d[12], d[13], d[14], d[15]) = (0x5800_0000, 0x0300_0000 | first, name as u32, (name >> 32) as u32);
            d
        };
        let names = [0x9_6000_0100u64, 0x9_6000_0200, 0x9_6000_0300, 0x9_6000_0400];
        let array = [instance(1, names[0]), instance(1, names[0]), instance(3, names[1]), instance(4, names[2]), instance(1, 77)];
        let arrays = [(array.as_ptr() as u64, array.len() as u32)];
        let mut asked = Asked::default();
        // (The third would go past the records' end; the fourth stands nowhere.)
        for (n, count) in names.into_iter().zip([2, 2, 2, 1]) {
            asked.of.insert(n, ([n, 0], count));
        }
        asked.new = true;
        let at = table.as_ptr() as u64;
        let count = table.len() as u16;
        let place = [&raw const at as usize, &raw const count as usize];
        let mut told = Vec::new();
        let now = Instant::now();
        asked.scan(&arrays, place, now, &mut told);
        let found: Vec<(u64, Vec<bool>)> = told.drain(..).map(|t| if let Told::Panes(n, p) = t { (n, p) } else { panic!("another word") }).collect();
        assert_eq!(found, vec![(names[0], vec![false, true]), (names[1], vec![false, false])]);
        assert_eq!(asked.of.len(), 2);
        // Not before its time, and not from what are no records.
        asked.of.insert(names[0], ([names[0], 0], 2));
        asked.new = false;
        asked.scan(&arrays, place, now + EVERY / 2, &mut told);
        assert!(told.is_empty());
        table[0][0] = 0;
        asked.scan(&arrays, place, now + EVERY * 10, &mut told);
        assert!(told.is_empty());
        table[0][0] = NO_MATERIAL;
        asked.scan(&arrays, place, now + EVERY * 20, &mut told);
        assert_eq!(told.len(), 1);
    }

    /// The records as the title writes them: the update before phase 78 takes up to three for itself, and only then comes the record
    /// of nothing. With each number of them the panes are found; without that record in its place nothing is believed.
    #[test]
    fn panes_are_told_behind_the_records_of_the_update() {
        for own in 0..=4usize {
            let mut table: Vec<[u32; 29]> = Vec::new();
            table.extend((0..own).map(|k| [(0x47 + k as u32) << 22; 29]));
            table.push([NO_MATERIAL; 29]);
            let first = table.len() as u32;
            table.extend([[5 << 22; 29], [5 << 22 | 1 << 14; 29]]);
            let name = 0x9_6000_0100u64;
            let mut d = [0u32; 16];
            d[0] = 1f32.to_bits();
            (d[12], d[13], d[14], d[15]) = (0x5800_0000, 0x0300_0000 | first, name as u32, (name >> 32) as u32);
            let mut asked = Asked { new: true, ..Asked::default() };
            asked.of.insert(name, ([name, 0], 2));
            let (at, count) = (table.as_ptr() as u64, table.len() as u16);
            let mut told = Vec::new();
            asked.scan(&[(d.as_ptr() as u64, 1)], [&raw const at as usize, &raw const count as usize], Instant::now(), &mut told);
            let found = matches!(&told[..], [Told::Panes(n, p)] if *n == name && *p == [false, true]);
            assert_eq!(found, own < 4, "{own} records before");
        }
    }

    /// Of more instances than are looked at in a frame the next frames take the rest, each once, whatever the arrays' lengths.
    #[test]
    fn a_look_for_panes_is_spread_over_frames() {
        let table = [[NO_MATERIAL; 29], [1 << 14; 29]];
        let (at, count) = (table.as_ptr() as u64, 2u16);
        let place = [&raw const at as usize, &raw const count as usize];
        let name = |k: usize| 0x9_6000_0000 + 0x100 * k as u64;
        for lengths in [vec![3 * LOOKS + 5], vec![10, LOOKS - 10, 7], vec![LOOKS + 1, 1, LOOKS], vec![5, 0, 6]] {
            let all: usize = lengths.iter().sum();
            let mut k = 0;
            let arrays: Vec<Vec<[u32; 16]>> = lengths
                .iter()
                .map(|&n| {
                    (0..n)
                        .map(|_| {
                            k += 1;
                            let mut d = [0u32; 16];
                            d[0] = 1f32.to_bits();
                            (d[13], d[14], d[15]) = (1, name(k) as u32, (name(k) >> 32) as u32);
                            d
                        })
                        .collect()
                })
                .collect();
            let places: Vec<(u64, u32)> = arrays.iter().map(|a| (a.as_ptr() as u64, a.len() as u32)).collect();
            let mut asked = Asked { new: true, ..Asked::default() };
            asked.of.extend((1..=all).map(|k| (name(k), ([name(k), 0], 1))));
            // (One that stands nowhere keeps the look going.)
            asked.of.insert(1, ([1, 0], 1));
            let now = Instant::now();
            let mut found = Vec::new();
            for _ in 0..all.div_ceil(LOOKS) {
                let mut told = Vec::new();
                asked.scan(&places, place, now, &mut told);
                assert!(told.len() <= LOOKS);
                found.extend(told.iter().map(|t| if let Told::Panes(n, _) = t { *n } else { 0 }));
            }
            assert_eq!(found, (1..=all).map(name).collect::<Vec<_>>(), "{lengths:?}");
            assert_eq!((asked.at, asked.of.len()), (0, 1));
        }
    }

    /// Much that is new, with word of its panes or without: the rays do not stop for it, and what waits for the word is built soon.
    #[test]
    fn new_things_do_not_stop_the_rays() {
        let _alone = lock(&ALONE);
        for word in [true, false] {
            let mut w = with_a_wall();
            assert!(w.stand.on);
            let names: Vec<u64> = (1..9).map(|k| FIRST + 0x100 * k).collect();
            for (&n, k) in names.iter().zip(1..) {
                tell(&mut w, n, 0.05 * k as f32);
                if word {
                    w.told(Told::Panes(n, vec![false]));
                }
            }
            let without = (0..60).take_while(|_| {
                round(&mut w, &names);
                !w.stand.on
            });
            assert_eq!(without.count(), 0, "the wall is there; the rest stands as gaps or is built");
            (0..3).for_each(|_| drop(round(&mut w, &names)));
            assert_eq!((w.boxes.len(), w.in_tree.len()), (0, 8), "{word}");
        }
    }

    /// Of more boxes than there is room for the nearest stay, and the tree is whole no farther than the nearest of the others.
    #[test]
    fn a_gap_left_out_ends_what_is_known() {
        let of = |n: usize| -> Vec<Gap> { (0..n).rev().map(|k| (Box3 { lo: [1.0 + 0.01 * k as f32, -1.0, -1.0], hi: [30.0, 1.0, 1.0] }, false, tree::EVERY)).collect() };
        let (mut all, mut more) = (of(GAPS_MOST), of(GAPS_MOST + 1));
        assert_eq!((nearest_only(&mut all), all.len()), (f32::INFINITY, GAPS_MOST));
        let left = nearest_only(&mut more);
        assert!((left - (1.0 + 0.01 * GAPS_MOST as f32)).abs() < 1e-3 && more.len() == GAPS_MOST && more[0].0.lo[0] == 1.0, "{left}");
        assert!(Stand::with_gaps(1, left).whole <= left);
    }

    /// A thing built as a wall, told to be all of panes and then a wall again: it is a wall again.
    #[test]
    fn a_wall_all_of_panes_and_back() {
        let _alone = lock(&ALONE);
        let mut w = with_a_wall();
        w.told(Told::Panes(FIRST, vec![true]));
        assert_eq!(round(&mut w, &[FIRST]), 0, "nothing of it stops a ray");
        assert!(w.boxes.is_empty(), "and it is no gap");
        w.told(Told::Panes(FIRST, vec![false]));
        assert_eq!(round(&mut w, &[FIRST]), 1);
    }

    /// Of many listings of a structure only the last is looked at; what stands between keeps its order.
    #[test]
    fn the_last_listing_counts() {
        let listed = |n: u64| Told::Listed([n, 0], Raw::copied(0, false));
        let told = vec![listed(1), listed(2), Told::Gone(1, 2), listed(1), listed(3), Told::Panes(2, vec![true]), listed(2), listed(1)];
        let left: Vec<String> = the_last(told)
            .iter()
            .map(|t| match t {
                Told::Listed(n, _) => format!("listed {}", n[0]),
                Told::Gone(a, _) => format!("gone {a}"),
                Told::Panes(n, _) => format!("panes {n}"),
                _ => "?".into(),
            })
            .collect();
        assert_eq!(left, ["gone 1", "listed 3", "panes 2", "listed 2", "listed 1"]);
    }

    /// Memory given back between two scenes takes its names with it, before anything of the next is told.
    #[test]
    fn what_was_given_back_is_told_first() {
        let _alone = lock(&ALONE);
        let mut title = Title { heard: [0x100, 0x200, 0x300].map(|n| (n, Heard::default())).into(), ..Title::default() };
        title.asked.of.insert(0x200, ([0x200, 0], 1));
        LISTENS.store(true, Relaxed);
        gone(0x200, 0x100);
        gone(0x900, 0x100);
        LISTENS.store(false, Relaxed);
        gone(0x100, 0x100);
        let mut told = Vec::new();
        title.given_back(&mut told);
        assert!(matches!(told[..], [Told::Gone(0x200, 0x300)]), "only where a name was");
        assert_eq!((title.heard.keys().copied().collect::<Vec<_>>(), title.asked.of.len()), (vec![0x100, 0x300], 0));
    }

    /// A new place: a thousand structures listed in one frame, and in the next ones again from other places in memory. The title's
    /// thread only copies their inputs, and ours takes them for what they were.
    #[test]
    fn a_place_listed_again_and_again_is_known() {
        use crate::pieces::source_tests::{place, range};
        let memory = vec![0x11u8; 256];
        let at = range() + (1 << 20);
        place(at, 0, &memory);
        let mut w = Work::new();
        w.round = 1;
        let mut longest = Duration::ZERO;
        for turn in 0..40u64 {
            let descs: Vec<[u32; 14]> = (0..1200).map(|_| [0, 0, 0, 0, 0, 6, 0, 3, 0, 0, at as u32, (at >> 32) as u32, 12, 0]).collect();
            let inputs: Vec<[u64; 3]> = descs.iter().map(|d| [1, 1, d.as_ptr() as u64]).collect();
            let start = Instant::now();
            let told: Vec<Told> = inputs.iter().zip(1..).map(|(i, n)| Told::Listed([0x9_6000_0000 + n * 0x100, 0], Raw::copied(i.as_ptr() as u64, false))).collect();
            longest = longest.max(start.elapsed());
            for t in the_last(told) {
                w.told(t);
            }
            w.round += 1 + turn % 2;
        }
        eprintln!("1200 structures copied in {longest:?} at most");
        assert_eq!((w.known.iter().flatten().count(), w.kept), (1200, 39 * 1200));
        assert!(w.known.iter().flatten().all(|k| k.came == 1 && k.from == 0), "none rests, none is new again");
        assert!(w.times.values().all(|t| t.all == 1));
        // Its buffer is another's by the time it is looked at, made since: it is not taken for that one's.
        let desc: [u32; 14] = [0, 0, 0, 0, 0, 6, 0, 3, 0, 0, at as u32, (at >> 32) as u32, 12, 0];
        let inputs = [1, 1, (&raw const desc) as u64];
        let raw = Raw::copied((&raw const inputs) as u64, false);
        place(at, u64::MAX, &memory);
        w.told(Told::Listed([0x9_6000_0100, 0], raw));
        assert!(!w.by_name.contains_key(&0x9_6000_0100) && w.refused.contains_key(&0x9_6000_0100));
    }

    /// What is not read yet is not taken for built, and a structure whose panes are told after it was built is built again.
    #[test]
    fn what_is_unknown_is_missing_and_late_panes_are_built_again() {
        let vb: Vec<f32> = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]].concat();
        let at = vb.as_ptr() as u64;
        let desc: [u32; 14] = [0, 0, 0, 0, 0, 6, 0, 3, 0, 0, at as u32, (at >> 32) as u32, 12, 0];
        let d = (&raw const desc) as u64;
        let inputs = [1u32, 0, 1, 0, d as u32, (d >> 32) as u32];
        let shape = || shape::shape((&raw const inputs) as u64, false).unwrap_or_else(|e| panic!("{e:?}"));
        let mut w = Work::new();
        let names = [0x9_6000_0100u64, 0x9_6000_0200];
        for n in names {
            w.told(Told::Structure(Named { names: [n, 0], shape: shape() }));
        }
        let instance = |x: f32, scale: f32, name: u64| -> [u32; 16] {
            let mut d = [0u32; 16];
            for (k, v) in [(0, scale), (5, scale), (10, scale), (3, x)] {
                d[k] = v.to_bits();
            }
            (d[12], d[14], d[15]) = (0x5800_0000, name as u32, (name >> 32) as u32);
            d
        };
        let array = [instance(10.0, 1.0, names[0]), instance(2.0, 3.0, names[1]), instance(100.0, 1.0, names[0])];
        let tops = Tops { arrays: vec![(array.as_ptr() as u64, 3)], held: None, cameras: [[0.0; 3]; 2], rooms: None };
        w.round = 1;
        // No time left to read: nothing is near as far as is known, so nothing is whole.
        let (near, unknown) = w.near(&tops, Instant::now() - SPELL);
        assert_eq!((near.len(), unknown.nearest, unknown.old, unknown.count), (0, 0.0, f32::INFINITY, 3));
        let (near, unknown) = w.near(&tops, Instant::now());
        assert_eq!((near.iter().map(|n| n.distance).collect::<Vec<_>>(), unknown), (vec![2.0, 10.0], Lack::NONE));
        assert!((near[0].scale() - 3.0).abs() < 1e-6 && w.fresh.len() == 2, "read once, kept for building");
        let i = near[0].of;
        assert!(w.triangles(i).is_some() && w.fresh.len() == 1);
        // Built as a wall, then told.
        let built = (8, (1 << 20, 256), 1);
        w.lay(i, built);
        w.in_tree.insert(built.1.0);
        w.told(Told::Panes(names[1], vec![false]));
        assert!(w.known[i].as_ref().is_some_and(|k| k.made == Some(built)) && w.limbo.is_empty());
        w.told(Told::Panes(names[1], vec![true]));
        assert!(w.known[i].as_ref().is_some_and(|k| k.made == Some(built) && k.redo), "it stands until it is built again");
        w.lay(i, (8, (1 << 21, 256), 1));
        assert!(w.known[i].as_ref().is_some_and(|k| !k.redo && !k.lacks(1)));
        assert_eq!((w.limbo.clone(), w.in_tree.len()), (vec![built.1], 0), "its place is free after the next tree");
    }

    /// A structure told anew in every round, with other inputs each time: it rests as what moves does, and holds nothing back; once
    /// it is left alone it is taken again. One told a few times while the world loads does not wait.
    #[test]
    fn one_told_in_every_round_is_left_out_until_it_rests() {
        // (One triangle.)
        let vb = [[0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let at = (&raw const vb) as u64;
        let desc: [u32; 14] = [0, 0, 0, 0, 0, 6, 0, 3, 0, 0, at as u32, (at >> 32) as u32, 12, 0];
        let d = (&raw const desc) as u64;
        let inputs = [1u32, 0, 1, 0, d as u32, (d >> 32) as u32];
        let shape = || shape::shape((&raw const inputs) as u64, false).unwrap_or_else(|e| panic!("{e:?}"));
        let mut w = Work::new();
        let tell = |w: &mut Work, round: u64| {
            w.round = round;
            w.told(Told::Structure(Named { names: [0x9_6000_0100, 0], shape: shape() }));
            let i = w.by_name[&0x9_6000_0100];
            w.known[i].as_ref().map(|k| (k.from, k.came)).expect("known")
        };
        for _ in 0..20 {
            assert_eq!(tell(&mut w, 0), (0, 0), "before the first round");
        }
        assert_eq!([1, 2].map(|r| tell(&mut w, r)), [(0, 1), (0, 2)]);
        let from: Vec<u64> = (3..9).map(|r| tell(&mut w, r).0 - r).collect();
        assert_eq!(from, [40, 80, 160, 320, 320, 320]);
        let i = w.by_name[&0x9_6000_0100];
        let k = w.known[i].as_ref().expect("known");
        assert!(!k.lacks(8 + 319) && k.lacks(8 + 320) && k.came == 8 + 320);
        assert_eq!(w.times[&0x9_6000_0100].all, 28);
        // Much later it is one like any other.
        assert_eq!(tell(&mut w, 1000), (0, 1000));
        let mut lack = Lack::NONE;
        lack.add(i, 1.5, true);
        let said = w.missing(&lack);
        assert!(said.contains("1.5 m off (0x960000100,") && said.contains("told 29 times"), "{said}");
    }

    /// A wall told anew in every round from another place in memory keeps the tree it has, and is never left out; one whose triangles
    /// are others by then loses it and rests, and so does what may move.
    #[test]
    fn a_wall_told_anew_as_it_was_keeps_its_tree() {
        let name = 0x9_6000_0100;
        // (Its vertices are the title's; the leak keeps each telling's memory apart.)
        let shape = |x: f32, flags: u32| {
            let vb: &[[f32; 3]; 3] = Box::leak(Box::new([[x, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]));
            let at = vb.as_ptr() as u64;
            let desc: &[u32; 14] = Box::leak(Box::new([0, 0, 0, 0, 0, 6, 0, 3, 0, 0, at as u32, (at >> 32) as u32, 12, 0]));
            let d = desc.as_ptr() as u64;
            let inputs = [1u32, flags, 1, 0, d as u32, (d >> 32) as u32];
            shape::shape((&raw const inputs) as u64, false).unwrap_or_else(|e| panic!("{e:?}"))
        };
        let built = (8, (1 << 20, 256), 1);
        let start = || {
            let mut w = Work::new();
            w.round = 1;
            w.told(Told::Structure(Named { names: [name, 0], shape: shape(0.0, 0) }));
            let i = w.by_name[&name];
            let read = w.triangles(i).expect("read");
            let k = w.known[i].as_mut().expect("known");
            (k.print, k.panes) = (read.print(), Some(vec![true]));
            w.lay(i, built);
            w.in_tree.insert(built.1.0);
            (w, i)
        };
        let (mut w, i) = start();
        for round in 2..60 {
            w.round = round;
            w.told(Told::Structure(Named { names: [name, 0], shape: shape(0.0, 0) }));
            w.told(Told::Panes(name, vec![true]));
            let k = w.known[w.by_name[&name]].as_ref().expect("known");
            assert!(k.made == Some(built) && !k.rests(round) && k.came == 1, "round {round}");
        }
        assert!(w.limbo.is_empty() && w.in_tree.contains(&built.1.0) && w.kept == 58);
        assert_eq!(w.held, w.known[i].as_ref().and_then(|k| k.held.as_ref()).map_or(0, |h| h.bytes()), "held once");
        // Other panes are news.
        w.told(Told::Panes(name, vec![false]));
        assert!(w.known[i].as_ref().is_some_and(|k| k.redo));
        // Another triangle under the name: it has the old tree no more, and being told so often it rests.
        let (mut w, _) = start();
        for round in 2..5 {
            w.round = round;
            w.told(Told::Structure(Named { names: [name, 0], shape: shape(0.0, 0) }));
        }
        w.round = 5;
        w.told(Told::Structure(Named { names: [name, 0], shape: shape(0.5, 0) }));
        let k = w.known[w.by_name[&name]].as_ref().expect("known");
        assert!(k.made.is_none() && k.rests(5) && w.laid[&built.1.0].users == 0);
        // What may be moved by its vertices is not taken for a wall.
        let (mut w, _) = start();
        w.told(Told::Structure(Named { names: [name, 0], shape: shape(0.0, 1) }));
        assert!(w.known[w.by_name[&name]].as_ref().is_some_and(|k| k.made.is_none()));
    }

    /// One triangle in memory of its own, as a build's inputs name it.
    fn wall(x: f32) -> (Shape, &'static mut [[f32; 3]; 3]) {
        let vb = Box::leak(Box::new([[x, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]));
        let at = vb.as_ptr() as u64;
        let desc: &[u32; 14] = Box::leak(Box::new([0, 0, 0, 0, 0, 6, 0, 3, 0, 0, at as u32, (at >> 32) as u32, 12, 0]));
        let d = desc.as_ptr() as u64;
        let inputs = [1u32, 0, 1, 0, d as u32, (d >> 32) as u32];
        (shape::shape((&raw const inputs) as u64, false).unwrap_or_else(|e| panic!("{e:?}")), vb)
    }
    fn tell(w: &mut Work, name: u64, x: f32) {
        w.told(Told::Structure(Named { names: [name, 0], shape: wall(x).0 }));
    }
    /// A round with an instance of each of `names`, two metres off and apart; how many instances the tree handed over last names.
    fn round(w: &mut Work, names: &[u64]) -> usize {
        let array: Vec<[u32; 16]> = names
            .iter()
            .zip(1..)
            .map(|(&name, k)| {
                let mut d = [0u32; 16];
                for (k, v) in [(0, 1.0f32), (5, 1.0), (10, 1.0), (3, 2.0 * k as f32)] {
                    d[k] = v.to_bits();
                }
                (d[12], d[14], d[15]) = (0x5800_0000, name as u32, (name >> 32) as u32);
                d
            })
            .collect();
        *lock(&EYE) = Some(([0.0; 3], Instant::now()));
        w.open = Some((Chunk(None), 0, Vec::new()));
        w.compared = Duration::ZERO;
        // (Begun in time to come, so that no round is over early on a busy PC.)
        w.scene(&Tops { arrays: vec![(array.as_ptr() as u64, array.len() as u32)], held: None, cameras: [[0.0; 3]; 2], rooms: None }, Instant::now() + Duration::from_secs(60));
        lock(&PACKETS).clear();
        // (The room of all trees, what is free and what waits for the next tree is the whole buffer, none of it twice.)
        let taken: u64 = w.laid.values().map(|t| t.made.1.1).chain(w.limbo.iter().map(|r| r.1)).sum();
        assert_eq!(taken + w.free.0.values().sum::<u64>(), pool_bytes() - TOP_BYTES - kept_bytes());
        assert!(w.in_tree.iter().all(|at| w.laid.contains_key(at)), "what the tree names lies there");
        w.in_tree.len()
    }
    const FIRST: u64 = 0x9_6000_0100;
    fn with_a_wall() -> Work {
        let mut w = Work::new();
        w.round = 1;
        tell(&mut w, FIRST, 0.0);
        w.told(Told::Panes(FIRST, vec![false]));
        assert_eq!((round(&mut w, &[FIRST]), w.laid.len()), (1, 1));
        w.built = 0;
        w
    }

    /// The same wall under another name in each round, the old name given back before, after or some rounds later, and one given
    /// back and told again: built once, and never missing where it stands.
    #[test]
    fn a_wall_under_another_name_keeps_its_tree() {
        let _alone = lock(&ALONE);
        let mut w = with_a_wall();
        let mut name = FIRST;
        for n in 0..90u64 {
            let next = FIRST + 0x100 * (n + 1);
            let gone = Told::Gone(name, name + 1);
            if n % 3 == 0 {
                w.told(gone);
                tell(&mut w, next, 0.0);
            } else {
                tell(&mut w, next, 0.0);
                if n % 3 == 1 {
                    w.told(gone);
                } else {
                    assert_eq!(round(&mut w, &[name, next]), 1, "both with one tree");
                    w.told(gone);
                }
            }
            name = next;
            assert_eq!((round(&mut w, &[name]), w.built, w.stand.on, w.laid.len()), (1, 0, true, 1), "telling {n}");
        }
        assert_eq!((w.found, w.known.iter().flatten().count()), (90, 1));
        // Given back, some rounds without it, and told again under its name.
        for n in 0..20 {
            w.told(Told::Gone(name, name + 1));
            assert_eq!(round(&mut w, &[name]), 0, "gone is gone, also where the title's list names it still");
            (0..n).for_each(|_| assert_eq!(round(&mut w, &[]), 0));
            tell(&mut w, name, 0.0);
            assert_eq!((round(&mut w, &[name]), w.built), (1, 0));
        }
    }

    /// Another shape under a new name is built, and has nothing of the old; what is not told again goes from the shelf.
    #[test]
    fn a_wall_that_is_gone_stays_gone() {
        let _alone = lock(&ALONE);
        let mut w = with_a_wall();
        w.told(Told::Gone(FIRST, FIRST + 1));
        let other = FIRST + 0x100;
        tell(&mut w, other, 0.5);
        w.told(Told::Panes(other, vec![false]));
        assert_eq!((w.found, round(&mut w, &[other]), w.built, w.laid.len()), (0, 1, 1, 2));
        let left = w.round;
        while w.round + 1 < left + SHELF - 1 {
            assert_eq!((round(&mut w, &[other]), w.laid.len()), (1, 2));
        }
        (0..2).for_each(|_| assert_eq!(round(&mut w, &[other]), 1));
        assert_eq!((w.laid.len(), w.built, w.limbo.len()), (1, 1, 0));
        // Too late: built anew.
        tell(&mut w, FIRST, 0.0);
        w.told(Told::Panes(FIRST, vec![false]));
        assert_eq!((round(&mut w, &[other, FIRST]), w.built, w.found), (2, 2, 0));
    }

    /// The shelf makes room before anything else does, but for what the tree on the card still names; and no tree goes that another
    /// structure has.
    #[test]
    fn the_shelf_makes_room_first() {
        let _alone = lock(&ALONE);
        let mut w = with_a_wall();
        let [second, third] = [1, 2].map(|k| FIRST + 0x100 * k);
        for (n, x) in [(second, 0.5), (third, 0.6)] {
            tell(&mut w, n, x);
            w.told(Told::Panes(n, vec![false]));
        }
        assert_eq!(round(&mut w, &[FIRST, second, third]), 3);
        // The first is unwanted, the longest of all; the second is given back; the third stands.
        assert_eq!(round(&mut w, &[second, third]), 2);
        let made = |w: &Work, n: u64| w.by_name.get(&n).and_then(|&i| w.known[i].as_ref()).and_then(|k| k.made);
        let shelved = made(&w, second).expect("built").1;
        w.told(Told::Gone(second, second + 1));
        w.free = Ranges(BTreeMap::new());
        w.round += 1;
        let first = made(&w, FIRST).expect("built").1;
        assert_eq!(w.room(256), Some(first), "the second is named by the tree on the card");
        w.in_tree.remove(&shelved.0);
        tell(&mut w, FIRST + 0x300, 0.6);
        w.free.give(first);
        assert_eq!([w.room(256), w.room(256)], [Some(first), Some(shelved)]);
        assert!(w.room(256).is_none() && made(&w, third).is_some() && made(&w, FIRST + 0x300) == made(&w, third));
        // Two have the third's: with one of them it stays, for the other.
        w.in_tree.clear();
        w.told(Told::Gone(third, third + 1));
        assert!(w.laid.len() == 1 && w.limbo.is_empty() && made(&w, FIRST + 0x300).is_some());
        assert!(w.room(256).is_none(), "told in this round");
        w.round += 1;
        assert!(w.room(256).is_some() && w.laid.is_empty(), "wanted by nobody now");
    }

    /// The same triangles with other panes are built apart, and the first keeps what it has. So is one whose memory held the other's
    /// triangles only until its own came.
    #[test]
    fn one_that_turns_out_another_is_built_apart() {
        let _alone = lock(&ALONE);
        let mut w = with_a_wall();
        let [second, third] = [1, 2].map(|k| FIRST + 0x100 * k);
        tell(&mut w, second, 0.0);
        assert_eq!((round(&mut w, &[FIRST, second]), w.found), (1, 1));
        w.told(Told::Panes(second, vec![true]));
        assert_eq!((round(&mut w, &[FIRST, second]), w.built, w.laid.len()), (1, 0, 1));
        assert!(w.known[w.by_name[&second]].as_ref().is_some_and(|k| k.clear) && w.known[w.by_name[&FIRST]].as_ref().is_some_and(|k| k.made.is_some()));
        let (shape, vb) = wall(0.0);
        w.told(Told::Structure(Named { names: [third, 0], shape }));
        let i = w.by_name[&third];
        let k = w.known[i].as_mut().expect("known");
        // (As one in streamed memory, which is not copied when it is told.)
        w.held -= k.held.take().map_or(0, |h| h.bytes());
        k.look = Some(w.round + 2);
        vb[0][0] = 0.5;
        assert_eq!((round(&mut w, &[FIRST, third]), round(&mut w, &[FIRST, third])), (1, 2));
        assert!(w.built == 1 && w.known[i].as_ref().is_some_and(|k| k.look.is_none() && k.bounds.is_some_and(|b| b.lo[0] == 0.0)));
    }

    /// A thing the title moves by its vertices is told once, however often it is listed, and once more with another model; one whose
    /// model cannot be read is tried three times and then named as left out.
    #[test]
    fn a_thing_at_rest_is_told_once() {
        let model = [[0f32, 0.0, 1.0], [1.0, 0.0, 1.0], [0.0, 1.0, 1.0]];
        let mut layout = vec![0u32; 80];
        (layout[52], layout[78]) = (12, 3 << 10);
        let mut buffer = [0u64, 0, 0, model.as_ptr() as u64, 0, 0, 0, 0, layout.as_ptr() as u64];
        let mut entry = [0u64; 9];
        entry[0] = buffer.as_ptr() as u64;
        let mut record = [0u64; 15];
        record[11] = entry.as_ptr() as u64;
        let mut title = Title::default();
        // (The moved vertices lie in one of two places, in turn.)
        let list_as = |title: &mut Title, record: &[u64; 15], moved: u64, kind: u32| {
            let desc = [0u64, 0, 6 << 32, 3 << 32, 0, moved, 12];
            let w = [1 | 1 << 32, 1, desc.as_ptr() as u64];
            let mut told = Vec::new();
            title.at_rest(record.as_ptr() as u64, kind, [0x9_7000_0000, 0], w.as_ptr() as u64, &w, &desc, &mut told);
            told
        };
        let list = |title: &mut Title, record: &[u64; 15], moved: u64| list_as(title, record, moved, 0);
        let mut w = Work::new();
        let told = list(&mut title, &record, 0x1_0000);
        assert!(matches!(told[..], [Told::Listed(..), Told::Mover(_, Mover { out: None, .. })]));
        told.into_iter().for_each(|t| w.told(t));
        let k = w.known.iter().flatten().next().expect("taken");
        assert!(!k.shape.may_move && k.from == 0 && k.shape.read().is_ok_and(|r| r.triangles == [model]));
        assert!((0..9u64).all(|i| list(&mut title, &record, 0x1_0000 + (i & 1) * 0x1000).is_empty()));
        // Somebody instead: a plain shape, whose panes nobody waits for.
        let mut people = Title::default();
        let told = list_as(&mut people, &record, 0x1_0000, 6);
        assert!(people.asked.of.is_empty() && told.len() == 3);
        told.into_iter().for_each(|t| w.told(t));
        let k = w.known.iter().flatten().find(|k| k.shape.figure).expect("taken");
        assert!(k.panes.as_ref().is_some_and(Vec::is_empty));
        let takes = |m: Moving| (0..12).filter(|&k| m.takes(k)).collect::<Vec<u32>>();
        assert_eq!(takes(Moving { cloth: true, ..Moving::default() }), [0, 1]);
        assert_eq!(takes(Moving { cloth: true, cars: true, people: true, trees: false }), [0, 1, 2, 6, 7]);
        let other = model;
        buffer[3] = other.as_ptr() as u64;
        std::hint::black_box(&mut buffer);
        assert_eq!(list(&mut title, &record, 0x1_0000).len(), 2, "another model");
        record[11] = 0;
        let tries: Vec<usize> = (0..6).map(|_| list(&mut title, &record, 0x1_0000).len()).collect();
        assert_eq!(tries, [0, 0, 2, 0, 0, 0]);
    }

    /// A door that turns is told once for each few centimetres, with where it was; its still neighbour of the same make never, nor
    /// what is only read in; what jumps is two places.
    #[test]
    fn what_moved_is_told_with_where_it_was() {
        let at = |x: f32| Box3 { lo: [x, 0.0, 0.0], hi: [x + 1.0, 1.0, 2.0] };
        let mut was = Vec::new();
        assert!(moved_of(&mut was, &[at(0.0), at(5.0)]).is_empty(), "read in");
        assert!(moved_of(&mut was, &[at(5.0), at(0.03)]).is_empty(), "a hair");
        // (In small steps too: from where it was last told.)
        let m = moved_of(&mut was, &[at(5.0), at(0.06)]);
        assert_eq!(m.len(), 1);
        assert!((m[0][0] - 0.53).abs() < 1e-3 && (m[0][3] - (0.53f32.powi(2) + 0.25 + 1.0).sqrt()).abs() < 1e-3, "{m:?}");
        assert!(moved_of(&mut was, &[at(5.0), at(0.06)]).is_empty());
        assert_eq!(moved_of(&mut was, &[at(5.0), at(20.0)]).len(), 2, "a jump");
        assert!(moved_of(&mut was, &[at(5.0)]).is_empty() && was.len() == 1, "gone");
    }

    /// Without rays the log says why after ten seconds, then ever more seldom.
    #[test]
    fn the_log_says_why_there_are_no_rays() {
        let mut w = Work::new();
        let t = Instant::now();
        let said: Vec<u64> = (0..100).filter(|&s| w.without_for(t + Duration::from_secs(s)).is_some()).collect();
        assert_eq!(said, [10, 20, 40, 80]);
        w.without = None;
        assert!(w.without_for(t + Duration::from_secs(200)).is_none());
    }

    thread_local! {
        /// No upload memory is asked for: what is written goes nowhere else.
        pub(super) static DRY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// The tree's buffer as this test's thread wrote it.
        static BUFFER: std::cell::RefCell<Vec<u32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    /// The same, to look at.
    pub(super) fn written<T>(of: impl FnOnce(&[u32]) -> T) -> T {
        BUFFER.with_borrow(|b| of(b))
    }
    pub(super) fn wrote(to: u64, bytes: &[u8]) {
        BUFFER.with_borrow_mut(|b| {
            let at = to as usize / 4;
            b.resize(b.len().max(at + bytes.len() / 4), 0);
            for (w, v) in b[at..].iter_mut().zip(bytes.chunks_exact(4)) {
                *w = u32::from_le_bytes([v[0], v[1], v[2], v[3]]);
            }
        });
    }

    /// The title's side of a scene, in memory of ours: a build's inputs, the instances and the material records.
    struct Scene {
        w: Work,
        asked: Asked,
        /// The instances' masks, and the word on the second geometry.
        mask: u32,
        pane: u32,
        /// How far off the wall is.
        wall: f32,
    }
    impl Scene {
        /// A frame: `listed` structures come with their inputs, all of `there` stand in the array and have their records, behind two of
        /// the update's own and that of nothing. Then a round of ours. How far a ray along x goes in the tree handed over.
        fn frame(&mut self, listed: &[u64], there: &[u64], word: bool) -> Option<f32> {
            let mut told = Vec::new();
            for &n in listed {
                // (A square across the ray's way, the wall's and at 4 m the pane's; the descriptions lie elsewhere each time.)
                let square = |x: f32| Box::leak(Box::new([[x, -2.0, -2.0], [x, 2.0, -2.0], [x, 2.0, 2.0], [x, -2.0, -2.0], [x, 2.0, 2.0], [x, -2.0, 2.0f32]])).as_ptr() as u64;
                let of = |at: u64| -> [u32; 14] { [0, 0, 0, 0, 0, 6, 0, 6, 0, 0, at as u32, (at >> 32) as u32, 12, 0] };
                let descs: &[[u32; 14]; 2] = Box::leak(Box::new([of(square(self.wall)), of(square(4.0))]));
                let inputs = [1u64, 2, descs.as_ptr() as u64];
                self.asked.listed([n, 0], inputs.as_ptr() as u64, false, &mut told);
            }
            let mut table = vec![[0x47u32 << 22; 29], [0x48 << 22; 29], [NO_MATERIAL; 29]];
            let mut array = Vec::new();
            for &n in there {
                let mut d = [0u32; 16];
                for k in [0, 5, 10] {
                    d[k] = 1f32.to_bits();
                }
                (d[12], d[13], d[14], d[15]) = (self.mask << 24, 0x0300_0000 | table.len() as u32, n as u32, (n >> 32) as u32);
                array.push(d);
                table.extend([[5 << 22; 29], [self.pane; 29]]);
            }
            let arrays = vec![(array.as_ptr() as u64, array.len() as u32)];
            let (at, count) = (table.as_ptr() as u64, table.len() as u16);
            if word {
                self.asked.last = None;
                self.asked.scan(&arrays, [&raw const at as usize, &raw const count as usize], Instant::now(), &mut told);
            }
            *lock(&EYE) = Some(([0.0; 3], Instant::now()));
            self.w.open = Some((Chunk(None), 0, Vec::new()));
            self.w.compared = Duration::ZERO;
            for t in the_last(told) {
                self.w.told(t);
            }
            let tops = Tops { arrays, held: None, cameras: [[0.0; 3]; 2], rooms: None };
            self.w.scene(&tops, Instant::now() + Duration::from_secs(60));
            lock(&PACKETS).clear();
            BUFFER.with_borrow(|b| if b[2] == 0 { None } else { tree::tests::walk(b, b[0], [0.0, 0.1, 0.2], [1.0, 1e-4, 1e-4], REACH) })
        }
        fn new(mask: u32, pane: u32) -> Scene {
            BUFFER.with_borrow_mut(|b| b.clear());
            // (No line of the log in between: it starts the counts anew.)
            Scene { w: Work { said: Some(Instant::now()), ..Work::new() }, asked: Asked::default(), mask, pane, wall: 6.0 }
        }
        fn met(&self, n: u64) -> String {
            let mut d = [0u32; 16];
            for k in [0, 5, 10] {
                d[k] = 1f32.to_bits();
            }
            (d[12], d[14], d[15]) = (self.mask << 24, n as u32, (n >> 32) as u32);
            // (In the title's other large array too, which the tree is not made of.)
            let other = d;
            let at = (&raw const d) as u64;
            self.w.panes_met(&Tops { arrays: vec![((&raw const other) as u64, 1), (at, 1)], held: None, cameras: [[0.0; 3]; 2], rooms: None }, at)
        }
    }

    /// From the title's listing and its material record to the ray: a wall at 6 m with a pane before it at 4 m, in one structure.
    #[test]
    fn a_ray_goes_through_the_pane_of_a_structure_the_title_lists() {
        let _alone = lock(&ALONE);
        let about = |x: Option<f32>, to: f32| x.is_some_and(|x| (x - to).abs() < 1e-3);
        const GLASS: u32 = 5 << 22 | 1 << 14;
        let (a, b) = (FIRST, FIRST + 0x100);
        let mut t = Scene::new(0x60, GLASS);
        assert!(about(t.frame(&[a], &[a], true), 6.0));
        assert_eq!((t.w.through, t.w.built), (2, 1));
        assert!(t.met(a).contains("1 structures with panes in the title's arrays: 1 built without its panes; ") && t.met(a).contains("; 0 built that still wait"), "{}", t.met(a));
        // Kept: listed again from other places, before there is word of it and with it.
        for word in [false, true, false, true] {
            assert!(about(t.frame(&[a], &[a], word), 6.0));
        }
        assert_eq!((t.w.built, t.w.kept), (1, 4));
        // Given back and listed under another name, with no word of that one yet.
        t.w.told(Told::Gone(a, a + 1));
        assert!(about(t.frame(&[b], &[b], false), 6.0));
        assert!(about(t.frame(&[], &[b], true), 6.0));
        assert_eq!((t.w.built, t.w.found), (1, 1));

        // Built as a wall after the rounds of waiting: the word opens it, however late.
        let mut t = Scene::new(0x60, GLASS);
        let shut = (0..UNTOLD + 5).map(|k| t.frame(&[a][usize::from(k > 0)..], &[a], false)).last().flatten();
        assert!(about(shut, 4.0) && t.met(a).starts_with("0 structures"), "{}", t.met(a));
        assert!(t.met(a).ends_with("1 built that still wait for word of theirs, the nearest: 0x960000100 at 4.0 m, mask 0x60, 2 geometries"), "{}", t.met(a));
        assert!(about(t.frame(&[], &[a], true), 6.0));

        // Listed anew as another thing, and no word of that: a wall, and the line does not call it anything else.
        t.wall = 7.0;
        let shut = (0..UNTOLD + 5).map(|k| t.frame(&[a][usize::from(k > 0)..], &[a], false)).last().flatten();
        assert!(about(shut, 4.0) && t.met(a).starts_with("1 structures with panes in the title's arrays: 1 built as a wall, its word is missing; "), "{}", t.met(a));
        assert!(about(t.frame(&[], &[a], true), 7.0));

        // Cloth and plain things stop it.
        for stops in [5 << 22, GLASS | CLOTH] {
            assert!(about(Scene::new(0x60, stops).frame(&[a], &[a], true), 4.0));
        }
        // One the title's own probe rays never meet is in no tree: nothing of it stops a ray, and no pane is counted.
        let mut t = Scene::new(4, GLASS);
        assert_eq!((t.frame(&[a], &[a], true), t.w.through), (None, 0));
        assert!(t.met(a).contains("1 not in the rays' mask") && t.met(a).contains("mask 0x4, 1 of 2 geometries"), "{}", t.met(a));
    }

    #[test]
    fn glass_lets_rays_through_and_cloth_does_not() {
        assert!([1u32 << 14, 1 << 15, 1 << 17, 1 << 14 | 1 << 8].into_iter().all(lets_through));
        assert!([0u32, NO_MATERIAL, 1 << 8, 1 << 9, 1 << 16, 1 << 16 | 1 << 14].into_iter().all(|m| !lets_through(m)));
    }

    /// While the title's records are held the thread goes on with the last look's scene, whose memory may be another's by then, about the
    /// camera as it goes: the same tree, nothing built anew. A frame that is no look ends it, and one that came behind has no part in it.
    #[test]
    fn a_held_scene_stays_where_it_is_as_the_camera_goes() {
        let _alone = lock(&ALONE);
        let mut w = with_a_wall();
        let mut d = [0u32; 16];
        for (k, v) in [(0, 1.0f32), (5, 1.0), (10, 1.0), (3, 2.0)] {
            d[k] = v.to_bits();
        }
        (d[12], d[14], d[15]) = (0x5800_0000, FIRST as u32, (FIRST >> 32) as u32);
        let bytes: Vec<u8> = d.iter().flat_map(|v| v.to_le_bytes()).collect();
        let look = |x: f32| Tops { arrays: vec![(8, 1)], held: Some(vec![Arc::new(bytes.clone())]), cameras: [[0.0; 3], [x, 0.0, 0.0]], rooms: None };
        let mut held = Held::default();
        assert!(held.next(None, Some([[0.0; 3]; 2])).is_none(), "nothing to go on with");
        let mut trees = HashSet::new();
        for k in 0..100u16 {
            let x = 64.0 + f32::from(k) / 32.0;
            // (The look and the first held frame come together.)
            let tops = held.next((k == 0).then(|| look(64.0)), Some([[0.0; 3], [x, 0.0, 0.0]])).expect("a scene");
            *lock(&EYE) = Some(([x, 0.0, 0.0], Instant::now()));
            w.open = Some((Chunk(None), 0, Vec::new()));
            w.compared = Duration::ZERO;
            w.scene(&tops, Instant::now() + Duration::from_secs(60));
            lock(&PACKETS).clear();
            // (What it was made of, by its place in the world.)
            trees.insert(w.last);
            assert_eq!(w.in_tree.len(), 1);
            let near = w.near(&tops, Instant::now() + Duration::from_secs(60)).0;
            assert!((near[0].way[3] - (66.0 - x)).abs() < 1e-5);
        }
        assert_eq!((trees.len(), w.built), (1, 0));
        // Told in one: a held frame, then one with a walk; and the other way round.
        let whole = || Tops { held: None, ..look(70.0) };
        let news = |tops, still| News { told: Vec::new(), tops, still, n: 0 };
        let mut n = news(None, Some([[1.0; 3]; 2]));
        n.and(news(Some(whole()), None));
        let t = held.next(n.tops, n.still).expect("a scene");
        assert!(t.held.is_none() && t.cameras[1][0] == 70.0 && held.0.is_none());
        let mut n = news(Some(look(70.0)), None);
        n.and(news(None, Some([[0.0; 3], [71.0, 0.0, 0.0]])));
        assert_eq!(held.next(n.tops, n.still).map(|t| t.cameras[1][0]), Some(71.0));
        assert!(held.next(None, None).is_none());
        // (A place that is no number moves nothing.)
        let t = held.next(None, Some([[f32::NAN; 3]; 2])).expect("a scene");
        assert_eq!(t.held.as_ref().map(|h| h[0].as_slice()), Some(&bytes[..]));
    }

    /// What the streaming takes back counts by a structure's name and by where its vertices lie. What the title frees itself does not,
    /// nor its model's memory once it is gone: a look drops things, and their freeing two frames later is no reason for another.
    #[test]
    fn only_what_streams_out_under_a_record_is_counted() {
        let mut t = Title::default();
        for (n, places) in [(0x100, vec![0x2000, 0x3000]), (0x200, vec![0x3000]), (0x900, vec![0x8000]), (0xA00, vec![])] {
            t.heard.insert(n, Heard::default());
            t.lies([n, 0], places);
        }
        let mut told = Vec::new();
        for (from, to, streamed, out) in [
            // The title frees one it dropped; then its model streams out, but for the part another still has.
            (0x100, 0x101, false, 0),
            (0x2000, 0x2800, true, 0),
            (0x3000, 0x3800, true, 1),
            // (The other still stands: its model may have come back to the same place.)
            (0x3000, 0x3800, true, 1),
            // One made of streamed bytes, with those; and its vertices, which go with it.
            (0x800, 0x9000, true, 4),
            (0, 0x10_0000, false, 0),
            (0, 0x10_0000, true, 0),
        ] {
            t.gone(from, to, streamed, &mut told);
            assert_eq!(std::mem::take(&mut t.out), out, "{from:#x} {streamed}");
        }
        assert!(matches!(told[..], [Told::Gone(0x100, 0x101), Told::Gone(0x800, 0x9000), Told::Gone(0, 0x10_0000)]), "a name that is gone is told whoever freed it");
        assert!(t.vertices.is_empty() && t.lie.is_empty() && t.heard.is_empty());
        // Listed anew elsewhere.
        t.lies([0x100, 0x200], vec![0x2000]);
        t.lies([0x100, 0x200], vec![0x4000]);
        assert_eq!(t.lie, BTreeMap::from([(0x4000, vec![0x100, 0x200])]));
        // One streams out and another comes to its place before the first is freed: the other still counts.
        t.heard.insert(0x100, Heard::default());
        t.gone(0x4000, 0x4001, true, &mut told);
        t.lies([0x900, 0], vec![0x4000]);
        t.gone(0x100, 0x101, false, &mut told);
        t.out = 0;
        t.gone(0x4000, 0x4001, true, &mut told);
        assert_eq!(t.out, 1);
    }

    /// Something that could not be had: what waited goes, nothing more is taken, and the trace is told of no rays.
    #[test]
    fn once_ended_nothing_waits_and_nothing_runs() {
        let _alone = lock(&ALONE);
        let _ = news().send.send(News { told: vec![Told::Gone(1, 2)], ..News::default() });
        lock(&PACKETS).push_back(Packet { chunk: Chunk(None), copies: vec![(0, 0, 16)], top: Some(true) });
        *lock(&TITLE) = Some(Title { heard: BTreeMap::from([(1, Heard::default())]), ..Title::default() });
        LISTENS.store(true, Relaxed);
        end("a test");
        assert!(ended() && !LISTENS.load(Relaxed) && packet().is_none() && lock(&TITLE).is_none());
        let waits = || lock(&news().take).try_iter().map(|n| n.told.len()).sum::<usize>();
        assert_eq!(waits(), 0);
        gone(1, 1);
        assert!(waits() == 0 && lock(&given_back().take).try_recv().is_err());
        // The thread, wherever it waits for upload memory, stops: nothing is written any more.
        let mut w = Work::new();
        w.failed = true;
        w.put(0, &[0; 64], false);
        assert!(w.open.is_none());
        ENDED.store(false, Relaxed);
    }

    /// The tree's memory: only with 160 MB of the budget left beside it, where a card does not stall yet; a budget of 0 is no budget.
    #[test]
    fn a_full_card_has_no_room_for_the_tree() {
        const MB: u64 = 1 << 20;
        let card = |system: u64, budget: u64, used: u64| Some(crate::cardmem::Figures { system: system * MB, budget: budget * MB, used: used * MB });
        let room = |f, card: u64| has_room(f, card * MB, 48 * MB);
        assert!(room(card(7_008, 7_008, 6_800), 8_176) && !room(card(7_008, 7_008, 6_801), 8_176));
        assert!(room(card(4_000, 4_000, 3_792), 4_096) && !room(card(4_000, 4_000, 3_793), 4_096));
        // Over the budget, and a budget set lower at the launch.
        assert!(!room(card(5_300, 5_300, 5_800), 6_128) && !room(card(16_000, 6_000, 6_000), 16_384));
        // No budget told: by the card's memory; with that not known either, or no figures at all, nothing is refused.
        assert!(room(card(0, 0, 3_000), 8_176) && !room(card(0, 0, 8_000), 8_176));
        assert!(room(card(0, 0, 3_000), 0) && room(None, 8_176));
    }

    /// Asked once a second thirty times, then every ten seconds without end; room at any of them is taken.
    #[test]
    fn a_full_card_is_asked_again_ever_more_seldom() {
        let t = Instant::now();
        let at = |ms: u64| t + Duration::from_millis(ms);
        let mut a = Asking::default();
        assert_eq!(a.next(t, || false), Room::Wait);
        assert_eq!(a.next(at(900), || panic!("asked too soon")), Room::Wait);
        assert_eq!(a.next(at(1_000), || true), Room::Make);
        let mut a = Asking::default();
        let mut asked = Vec::new();
        for s in 0..100 {
            let r = a.next(at(s * 1_000), || {
                asked.push(s);
                false
            });
            assert_eq!(r, Room::Wait);
        }
        assert_eq!(asked, (0..30).chain((39..100).step_by(10)).collect::<Vec<u64>>());
        a.saw = [6_900 << 20, 7_000 << 20];
        assert_eq!(a.why(48 << 20), "the card has no room for the tree's 48 MB, refused 37 times (6900 MB in use of a budget of 7000)");
        assert_eq!(a.next(at(3_600_000), || true), Room::Make);
    }

    #[test]
    fn auto_leaves_small_cards_out() {
        assert_eq!([None, Some("0"), Some(" 1 "), Some("auto"), Some("on")].map(Switch::of), [Switch::No, Switch::No, Switch::Yes, Switch::Auto, Switch::No]);
        // 4, 6 and 8 GB, and a card whose memory is not known.
        assert_eq!([4_080, 6_100, 8_100, 0].map(|mb| Switch::Auto.on_card(mb)), [false, false, true, false]);
        assert!(Switch::Yes.on_card(6_100) && !Switch::No.on_card(32_000));
    }

    #[test]
    fn only_cards_with_waves_of_32_walk() {
        let card = |model, lanes| walks(&crate::caps::Caps { shader_model: model, wave_lanes: lanes, ..Default::default() });
        assert!(card(0x66, Some((32, 64))) && card(0x67, Some((32, 32))));
        assert!(!card(0x66, Some((64, 64))) && !card(0x65, Some((32, 64))) && !card(0x66, None));
    }

    #[test]
    fn a_script_turns_them_off_and_on() {
        live("off");
        assert!(off() && !sky());
        live("on");
        assert!(off(), "no such mode");
        live("away");
        assert!(away() && !off());
        live("cache");
        assert!(!off() && !sky() && !away());
        live("cache,share=8,noshadow,probes=640");
        // (With the title's light no more than there are records for; the device settles whether it is on.)
        crate::host::host();
        let most = if crate::swrttitle::on() { crate::swrttitle::MOST } else { u32::MAX };
        assert_eq!((fill(), budget()), (Fill { word: 8 | 1 << 18, probes: 640 }, most.min(640)));
        assert!(["cache,share=0", "cache,own", "cache,x", "cache,probes=1"].into_iter().all(|s| live_of(s).is_none()));
        (MODE.store(u64::MAX, Relaxed), FILL.store(u64::MAX, Relaxed));
        assert!(!off() && fill() == Fill::default());
    }

    #[test]
    fn ranges_join_again() {
        let mut r = Ranges(BTreeMap::from([(1024, 4096)]));
        let (a, b, c) = (r.take(1).expect("a"), r.take(300).expect("b"), r.take(256).expect("c"));
        assert_eq!((a, b, c), ((1024, 256), (1280, 512), (1792, 256)));
        assert!(r.take(4096).is_none());
        r.give(a);
        r.give(c);
        r.give(b);
        assert_eq!(r.0, BTreeMap::from([(1024, 4096)]));
    }

    #[test]
    fn the_comparison_counts_each_kind_once() {
        // Halves: 1.0, 2.0, 4.0; 0x7000 is far off.
        let w = |tree: u32, depth: u32| [tree | depth << 16, 0];
        let m = matched(&[w(0x3C00, 0x3C00), w(0x3C00, 0x4000), w(0x4400, 0x4000), w(0x4080, 0x4000), w(0, 0x4000), w(0x3C00, 0), w(0x3C00, 0x7000)]);
        assert_eq!(m, Match { points: 5, same: 1, nearer: 1, behind: 1, farther: 1, none: 1 });
        let p = picture(&[w(0x3C00, 0x3C00); 15], 5, 3);
        assert_eq!(p.len(), 54 + 32 * 3);
    }
}
