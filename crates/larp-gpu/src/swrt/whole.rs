//! The whole of the title's ray-tracing scene in our own tree ([`super`]; `LARP_SWRT_WHOLE`, on; 0: what is near alone, as before): both
//! of its arrays, the near one and the far one, with no end of ours to them, each instance met by the rays its own mask names.
//!
//! The title walks the near array first and, where a ray meets nothing in it, the far one from where the ray leaves a ball about the camera
//! ([`BALL`]); so do ours (`tree_beyond` in `swrt.hlsl`), so each array has a top level of its own. What is near is read and built in the
//! round that first needs it, as before; all else on threads of their own below normal priority, what counts most for the light first.
//! Where the buffer is too small, what is smallest and farthest has no place; what is near always has one.
//!
//! A top level is made of parts: what stands still in a square of the ground ([`CELL`]) is a small tree of its own, made anew only
//! when something in that square is another; what is large stands beside those; what moves is over both, as before. All of it lies about a
//! place in the world that stays until the camera is [`DRIFTS`] from it.

use super::*;

/// The array by its place in the title's list: what stands near, what stands far.
const ARRAYS: usize = 2;
/// How far a ray goes, in metres: the title's own.
pub(super) const FAR: f32 = 10_000.0;
/// Where a ray goes on in the far array, from the camera. (The title's own is a constant of its programs, +0x7C8. The far array has next to nothing
/// nearer than 128 m, and the near one goes on past 200.)
const BALL: f32 = 96.0;
/// The squares, by array, in metres; the least size of what stands beside them, and how many of those there may be.
const CELL: [f32; ARRAYS] = [32.0, 128.0];
const LARGE: [f32; ARRAYS] = [40.0, 160.0];
const LARGE_MOST: [usize; ARRAYS] = [1200, 700];
/// (No square's border lies where the title lines its things up.)
const ASKEW: f64 = 5.371;
const DRIFTS: f32 = 64.0;
/// Where the two trees over the squares lie, and where what moves begins.
const OVER_AT: [u64; ARRAYS + 1] = [TOP_AT, TOP_AT + (400 << 10), MOVES_AT - 64];
/// The bytes of the squares' trees and of the structures' colours, all of them twice: what is on the card stays until the next is.
const PARTS: u64 = 2 << 20;
/// Bytes sent up in a round of what was made on the other threads, and things handed to each before the first is made.
const SENDS: usize = 2 << 20;
const AHEAD: usize = 3;
/// Where all of it does not fit, what stands no nearer than this is drawn together to a grid so many times as wide; and it stays so until all would
/// fit as it is.
const COARSE_FROM: f32 = 96.0;
const COARSE: f32 = 3.0;
/// Farther off than this somebody is a plain shape.
const PARTS_TO: f32 = 32.0;
/// What a ray of any kind may meet: the masks of the title's programs together (probes DA; world probes and cache 58; the cache's shadows 40;
/// what lets light through 48).
const MET: u32 = 0xDA | 0x58 | 0x40 | 0x48;

/// Whether it is asked for.
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on_or("LARP_SWRT_WHOLE", true))
}
/// The buffer's megabytes where nothing is asked for, by the card's: all of it, what is kept of the light with it.
pub(super) fn own_mb(card: u64) -> u64 {
    if card >= 10_000 { 128 } else { 96 }
}
/// The most there may be.
pub(super) const MOST_MB: u64 = 128;

/// Why instances of the title's are in no tree of ours, for the log.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Out {
    Empty,
    Unmet,
    Untold,
    Refused,
    Moves,
    Rests,
    Unread,
    Panes,
    Small,
    Bodies,
    Waits,
    NoRoom,
    Broken,
}
const OUTS: [(Out, &str); 13] = [
    (Out::Empty, "empty (scale 0, another is in its place)"),
    (Out::Unmet, "met by none of these rays (mask)"),
    (Out::Untold, "never told"),
    (Out::Refused, "no triangles, too many, or a format not known"),
    (Out::Moves, "on people, or moved by the card"),
    (Out::Rests, "moved by the card, and to rest first"),
    (Out::Unread, "not readable"),
    (Out::Panes, "all glass"),
    (Out::Small, "under 0.3 m"),
    (Out::Bodies, "vehicles and people past the nearest"),
    (Out::Waits, "not made yet"),
    (Out::NoRoom, "no room"),
    (Out::Broken, "broken"),
];
/// The title's instances of a round, by array: all, those in our tree, those that are not, by why; and the triangles of ours.
#[derive(Clone, Default)]
pub(super) struct Counts {
    pub(super) all: [u32; ARRAYS],
    pub(super) ours: [u32; ARRAYS],
    pub(super) out: [[u32; OUTS.len()]; ARRAYS],
    pub(super) triangles: [u64; ARRAYS],
    /// How far off the nearest is that has no room.
    pub(super) no_room_at: f32,
}
impl Counts {
    fn out(&mut self, far: bool, why: Out) {
        self.out[usize::from(far)][why as usize] += 1;
    }
    #[cfg(test)]
    pub(super) fn of(&self, why: Out) -> u32 {
        self.out.iter().map(|o| o[why as usize]).sum()
    }
}
impl std::fmt::Display for Counts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (a, name) in ["near", "far"].iter().enumerate() {
            let left: Vec<String> = OUTS.iter().map(|(o, why)| (self.out[a][*o as usize], why)).filter(|o| o.0 != 0).map(|(n, why)| format!("{n} {why}")).collect();
            write!(f, "{}the {name} array has {} instances, {} of them in our tree ({} triangles); not in it: {}", if a == 0 { "" } else { "; " }, self.all[a], self.ours[a], self.triangles[a], if left.is_empty() { "none".into() } else { left.join(", ") })?;
        }
        Ok(())
    }
}

/// An instance of the title's that ours may have.
struct At {
    of: usize,
    far: bool,
    mask: u8,
    room: u32,
    body: bool,
    way: Way,
    bounds: Box3,
    distance: f32,
}

/// A structure to be read and built by another thread, and what came of it. (The number is that of the asking.)
struct Job {
    of: usize,
    asked: u64,
    shape: Arc<Shape>,
    held: Option<Arc<Read>>,
    panes: Option<Vec<bool>>,
    scale: f32,
}
struct Made {
    of: usize,
    asked: u64,
    panes: Option<Vec<bool>>,
    scale: f32,
    got: Got,
    print: u64,
    through: usize,
    count: u32,
    words: Option<tree::Words>,
}
fn made(j: Job) -> Made {
    let Job { of, asked, shape, held, panes, scale } = j;
    let got: Got = held.map_or_else(|| shape.read().map(Arc::new), Ok).and_then(|t| if t.triangles.is_empty() { Err("no triangle in it") } else { Ok(t) }).map(|t| {
        let b = box_of(&t);
        (t, b)
    });
    let mut m = Made { of, asked, panes, scale, got, print: 0, through: 0, count: 0, words: None };
    if let Ok((read, _)) = &m.got {
        (m.print, m.through, m.count, m.words) = tree_of(read, &shape, m.panes.as_deref().unwrap_or(&[]), scale);
    }
    m
}
/// The threads: they end with the one that asks.
struct Hands {
    ask: Sender<Job>,
    take: Receiver<Made>,
    many: usize,
}
impl Hands {
    fn new() -> Hands {
        let ((ask, jobs), (give, take)) = (channel::<Job>(), channel());
        let jobs = Arc::new(Mutex::new(jobs));
        let many = (1..=(atonce::hands(true) / 2).clamp(1, 3))
            .filter(|_| {
                let (jobs, give) = (jobs.clone(), give.clone());
                let work = move || {
                    loop {
                        let Ok(j) = lock(&jobs).recv() else { return };
                        if give.send(aside(|| made(j))).is_err() {
                            return;
                        }
                    }
                };
                std::thread::Builder::new().name("software rays, the rest".into()).spawn(work).is_ok()
            })
            .count();
        Hands { ask, take, many }
    }
}

/// A part of a top level on the card: what it is made of, its root and box, where it lies.
struct Part {
    of: Vec<Stood>,
    made: Option<(u32, Box3)>,
    range: Option<(u64, u64)>,
    seen: u64,
}
/// The colours of a structure's geometries on the card: where, and as they are there.
struct Paint {
    range: (u64, u64),
    words: Vec<u32>,
    seen: u64,
}

pub(super) struct Whole {
    parts: Few<u64, Part>,
    paints: Few<usize, Paint>,
    /// The parts' own bytes, and those the tree on the card may name yet.
    free: Ranges,
    limbo: Vec<(u64, u64)>,
    /// The place all of it is about; none: nothing stands yet.
    about: Option<V>,
    /// The tree over each array's parts, and whether it is to go up again.
    over: [Option<(u32, Box3)>; ARRAYS],
    /// Not all of it fits as it is ([`COARSE`]).
    tight: bool,
    /// What moves was hashed to this.
    last: u64,
    /// A cube of a metre about its middle, for the parts of people: its root, and where it lies.
    cube: Option<(u32, (u64, u64))>,
    /// People by their parts, and as plain shapes, in the last round.
    people: [u32; 2],
    hands: Option<Hands>,
    asked: Few<usize, u64>,
    asks: u64,
    out: usize,
    pub(super) counts: Counts,
    /// For the log: rounds, parts and trees over them made since the last line; the time of our thread in ms, all and the longest round.
    rounds: u32,
    parts_made: u32,
    overs_made: u32,
    ms: f32,
    longest: f32,
    built: u32,
}
impl Whole {
    /// With its parts at `at` ([`PARTS`] bytes).
    pub(super) fn new(at: u64) -> Whole {
        Whole {
            parts: Few::default(),
            paints: Few::default(),
            free: Ranges(BTreeMap::from([(at, PARTS)])),
            limbo: Vec::new(),
            about: None,
            over: [None; ARRAYS],
            tight: false,
            last: 0,
            cube: None,
            people: [0; 2],
            hands: Some(Hands::new()),
            asked: Few::default(),
            asks: 0,
            out: 0,
            counts: Counts::default(),
            rounds: 0,
            parts_made: 0,
            overs_made: 0,
            ms: 0.0,
            longest: 0.0,
            built: 0,
        }
    }
    pub(super) fn bytes() -> u64 {
        PARTS
    }
    /// Structure `of` is no more, or another: what is being made of it is not wanted, and its colours are not its own.
    pub(super) fn gone(&mut self, of: usize) {
        self.asked.remove(&of);
        if let Some(p) = self.paints.remove(&of) {
            self.limbo.push(p.range);
        }
    }
    /// What is being made of structure `of` is not wanted.
    pub(super) fn asks_no_more(&mut self, of: usize) {
        self.asked.remove(&of);
    }
    /// The tree on the card is one of nothing: all its parts' room is free.
    pub(super) fn clear(&mut self) {
        let parts = self.parts.drain().filter_map(|p| p.1.range).chain(self.cube.take().map(|c| c.1));
        for r in parts.chain(self.paints.drain().map(|p| p.1.range)).chain(self.limbo.drain(..)) {
            self.free.give(r);
        }
        (self.about, self.over, self.last) = (None, [None; ARRAYS], 0);
    }
    /// The colours of structure `of` as `words` say them: where they begin, and what is to be written there.
    fn painted(&mut self, of: usize, words: &[u32], round: u64) -> (u32, bool) {
        if words.is_empty() {
            return (0, false);
        }
        if let Some(p) = self.paints.get_mut(&of)
            && p.words.len() == words.len()
        {
            p.seen = round;
            let news = p.words != words;
            if news {
                p.words.copy_from_slice(words);
            }
            return (p.range.0 as u32, news);
        }
        if let Some(p) = self.paints.remove(&of) {
            self.limbo.push(p.range);
        }
        let Some(range) = self.free.take(words.len() as u64 * 4) else { return (0, false) };
        self.paints.insert(of, Paint { range, words: words.to_vec(), seen: round });
        (range.0 as u32, true)
    }
    #[cfg(test)]
    pub(super) fn is_sound(&self) {
        let taken: u64 = self.parts.values().filter_map(|p| p.range).chain(self.paints.values().map(|p| p.range)).chain(self.limbo.iter().copied()).chain(self.cube.map(|c| c.1)).map(|r| r.1).sum();
        assert_eq!(taken + self.free.0.values().sum::<u64>(), PARTS);
    }
}

/// The box about `b` carried by `way`: its middle, and its half sizes by the way's own absolute values.
fn carried(b: &Box3, way: &Way) -> Box3 {
    let (mid, half): (V, V) = (std::array::from_fn(|k| 0.5 * (b.lo[k] + b.hi[k])), std::array::from_fn(|k| 0.5 * (b.hi[k] - b.lo[k])));
    let mut out = Box3::NONE;
    for r in 0..3 {
        let w = &way[4 * r..4 * r + 4];
        let (m, h) = (w[0] * mid[0] + w[1] * mid[1] + w[2] * mid[2] + w[3], w[0].abs() * half[0] + w[1].abs() * half[1] + w[2].abs() * half[2]);
        // (A sum rounds: a hair on both sides.)
        let h = h + 1e-6 * (m.abs() + h);
        (out.lo[r], out.hi[r]) = (m - h, m + h);
    }
    out
}
fn off(a: V, b: V) -> f32 {
    (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>().sqrt()
}
/// How large a way makes a thing, along its longest axis.
fn large(way: &Way) -> f32 {
    (0..3).map(|k| (0..3).map(|r| way[4 * r + k].powi(2)).sum::<f32>()).fold(0.0, f32::max).sqrt()
}

/// The ways of somebody's parts into the world of `way`, a cube of a metre each, and the box about them all; none where they do not fit together as
/// somebody's would.
fn posed(k: &Known, way: &Way) -> Option<Vec<Way>> {
    if k.parts.is_empty() || k.parts.len() != k.posed_parts.len() {
        return None;
    }
    let mut all = Box3::NONE;
    let mut rest = Box3::NONE;
    let ways: Vec<Way> = k
        .parts
        .iter()
        .zip(&k.posed_parts)
        .map(|(p, bone)| {
            let b = carried(&p.b, bone);
            (all.add(b.lo), all.add(b.hi), rest.add(p.b.lo), rest.add(p.b.hi));
            // (A hair smaller than its box, whose corners nobody fills.)
            let (mid, size): (V, V) = (std::array::from_fn(|a| 0.5 * (p.b.lo[a] + p.b.hi[a])), std::array::from_fn(|a| (0.9 * (p.b.hi[a] - p.b.lo[a])).max(0.02)));
            let one: Way = std::array::from_fn(|i| { let (r, c) = (i / 4, i % 4); if c == 3 { bone[4 * r] * mid[0] + bone[4 * r + 1] * mid[1] + bone[4 * r + 2] * mid[2] + bone[4 * r + 3] } else { bone[4 * r + c] * size[c] } });
            std::array::from_fn(|i| { let (r, c) = (i / 4, i % 4); (0..3).map(|j| way[4 * r + j] * one[4 * j + c]).sum::<f32>() + if c == 3 { way[4 * r + 3] } else { 0.0 } })
        })
        .collect();
    let (size, own) = (all.longest(), rest.longest());
    let apart = (0..3).map(|a| (all.lo[a] + all.hi[a] - rest.lo[a] - rest.hi[a]).powi(2)).sum::<f32>().sqrt() * 0.5;
    (size > 0.35 * own && size < 1.6 * own && apart < 1.2 * own).then_some(ways)
}

/// A thing as it is put in, by its place in the world; none where it has no tree.
fn stood(known: &[Option<Known>], a: &At, camera: V, runs: &Few<usize, u32>) -> Option<Stood> {
    let (root, _, _) = known[a.of].as_ref()?.made?;
    Some(Stood {
        of: a.of,
        is: [root, a.room | u32::from(a.mask) << 16, runs.get(&a.of).copied().unwrap_or(0)],
        way: std::array::from_fn(|k| f64::from(a.way[k]) + if k % 4 == 3 { f64::from(camera[k / 4]) } else { 0.0 }),
        lo: std::array::from_fn(|k| f64::from(a.bounds.lo[k]) + f64::from(camera[k])),
    })
}

impl Work {
    /// What the title's arrays name, sorted out: what may be in our tree and is known by its box; what has none yet, by how near it can be;
    /// and all that is left out, by why.
    fn whole_seen(&mut self, tops: &Tops, c: &mut Counts) -> (Vec<At>, Vec<(f32, At)>) {
        let (mut all, mut cold) = (Vec::with_capacity(5000), Vec::new());
        let mut copy = std::mem::take(&mut self.copy);
        if self.asked_for.is_empty() {
            self.asked_for.resize(1 << 13, (0, 0));
        }
        let round = self.round;
        for a in 0..ARRAYS.min(tops.arrays.len()) {
            if tops.held.is_none() && tops.arrays[a].1 == 0 {
                continue;
            }
            let Some(b) = tops.array_in(a, &mut copy) else { continue };
            seen_at(4, b.len() / INSTANCE);
            if self.line_due() {
                self.strangers(tops.arrays[a].0, b);
                self.movers_met(tops.cameras[1], b);
            }
            let far = a == 1;
            for d in b.chunks_exact(INSTANCE) {
                let word = |k: usize| u32::from_le_bytes([d[4 * k], d[4 * k + 1], d[4 * k + 2], d[4 * k + 3]]);
                let name = u64::from(word(14)) | u64::from(word(15)) << 32;
                c.all[a] += 1;
                if name == 0 || (0..12).all(|k| k % 4 == 3 || word(k) & 0x7FFF_FFFF == 0) {
                    c.out(far, Out::Empty);
                    continue;
                }
                let mask = word(12) >> 24;
                if mask & MET == 0 {
                    c.out(far, Out::Unmet);
                    continue;
                }
                let way: Way = std::array::from_fn(|k| f32::from_bits(word(k)));
                if !way.iter().all(|v| v.is_finite()) {
                    c.out(far, Out::Broken);
                    continue;
                }
                let kept = &mut self.asked_for[(name.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 51) as usize];
                if kept.0 != name {
                    *kept = (name, self.by_name.get(&name).map_or(u32::MAX, |&of| of as u32));
                }
                let of = kept.1 as usize;
                let Some(k) = self.known.get_mut(of).and_then(Option::as_mut) else {
                    c.out(
                        far,
                        match self.refused.get(&name) {
                            Some((Not::Moves, _)) => Out::Moves,
                            Some(_) => Out::Refused,
                            None => Out::Untold,
                        },
                    );
                    continue;
                };
                if round < k.from {
                    c.out(far, Out::Rests);
                    continue;
                }
                let room = room_number(tops.rooms.as_deref(), word(12) >> 10 & 0x1FFF);
                let body = k.shape.body();
                let mut at = At { of, far, mask: mask as u8, room, body, way, bounds: Box3::NONE, distance: 0.0 };
                if let Some(b) = &k.bounds {
                    at.bounds = carried(b, &at.way);
                    at.distance = at.bounds.distance([0.0; 3]);
                    if at.bounds.longest() < SMALL {
                        c.out(far, Out::Small);
                    } else {
                        all.push(at);
                    }
                    continue;
                }
                // (By its origin where it is far off; by its header, once, where it may be near.)
                let away = (way[3] * way[3] + way[7] * way[7] + way[11] * way[11]).sqrt();
                let least = if far || away > 150.0 {
                    away
                } else {
                    k.about.get_or_insert_with(|| k.shape.about()).map_or((away - 12.0).max(0.0), |b| {
                        at.bounds = carried(&b, &at.way);
                        at.bounds.distance([0.0; 3])
                    })
                };
                if k.rests(round) {
                    c.out(far, Out::Unread);
                    // (One that is near and not to be had yet is a gap with a box, if its header has one.)
                    if !far && least <= REACH && at.bounds != Box3::NONE && k.tries < TRIES {
                        self.boxes.push((at.bounds, body, mask as u8));
                    }
                    continue;
                }
                at.distance = least;
                cold.push((least, at));
            }
        }
        self.copy = copy;
        (all, cold)
    }

    /// A round over all of the title's scene: whether nothing near is missing that can be had.
    pub(super) fn scene_whole(&mut self, tops: &Tops, began: Instant, camera: V, (pace, speed): (Pace, f32)) -> bool {
        let Some(mut w) = self.whole.take() else { return false };
        let whole = self.scene_whole_with(&mut w, tops, began, camera, (pace, speed));
        let ms = began.elapsed().as_secs_f32() * 1e3;
        (w.rounds, w.ms, w.longest) = (w.rounds + 1, w.ms + ms, w.longest.max(ms));
        self.whole = Some(w);
        whole
    }
    fn scene_whole_with(&mut self, w: &mut Whole, tops: &Tops, began: Instant, camera: V, (pace, speed): (Pace, f32)) -> bool {
        let (round, hurry) = (self.round, self.hurry);
        self.boxes.clear();
        let mut c = Counts { no_room_at: f32::INFINITY, ..Counts::default() };
        let (mut all, mut cold) = self.whole_seen(tops, &mut c);
        let mut lack = Lack::NONE;

        // What may be near and was never read is read now, the nearest first, in half of the round's time.
        cold.sort_by(|a, b| a.0.total_cmp(&b.0));
        let near_cold = cold.partition_point(|c| c.0 <= REACH);
        let mut each = Set::default();
        let ask: Vec<usize> = cold[..near_cold].iter().filter(|c| !c.1.far).map(|c| c.1.of).filter(|&of| each.insert(of)).collect();
        let hands = atonce::hands(hurry || ask.len() > MANY);
        let mut fresh: usize = self.fresh.values().map(|t| t.bytes()).sum();
        for some in ask.chunks(if hands > 1 { 4 * hands } else { 1 }) {
            if fresh >= if hurry { FRESH_AT_ONCE } else { FRESH } || began.elapsed() >= self.spell() / 2 {
                break;
            }
            let got = {
                let known = &self.known;
                atonce::beside(some, hands, |&of| known[of].as_ref().and_then(|k| k.got(round)))
            };
            for (&of, got) in some.iter().zip(got) {
                if let Some(t) = got.and_then(|got| self.took(of, got)) {
                    fresh += t.bytes();
                    self.fresh.insert(of, t);
                    self.haste.read += u32::from(hurry);
                }
            }
        }
        // (What has its box now stands among the others; the rest waits for its turn on the other threads.)
        let mut unread = Vec::new();
        for (least, mut at) in cold {
            let Some(k) = self.known[at.of].as_ref() else { continue };
            if let Some(b) = &k.bounds {
                at.bounds = carried(b, &at.way);
                at.distance = at.bounds.distance([0.0; 3]);
                if at.bounds.longest() < SMALL { c.out(at.far, Out::Small) } else { all.push(at) }
            } else if k.rests(round) {
                c.out(at.far, Out::Unread);
            } else {
                if !at.far && least <= REACH {
                    lack.add(at.of, least, round < k.came + YOUNG);
                    if at.bounds != Box3::NONE {
                        self.boxes.push((at.bounds, k.shape.body(), at.mask));
                    }
                }
                unread.push((8.0 / least.max(1.0), at.of, at.way, least, at.far));
            }
        }
        // Vehicles and people: the nearest.
        let mut bodies: Vec<(f32, usize)> = all.iter().enumerate().filter(|a| a.1.body).map(|(i, a)| (a.distance, i)).collect();
        bodies.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut n = [0; 2];
        let mut past = Set::default();
        for (_, i) in bodies {
            let car = self.known[all[i].of].as_ref().is_some_and(|k| k.shape.car);
            n[usize::from(car)] += 1;
            if n[usize::from(car)] > if car { CARS_MOST } else { PEOPLE_MOST } {
                past.insert(i);
            }
        }
        if !past.is_empty() {
            let mut i = 0;
            all.retain(|a| {
                i += 1;
                let out = past.contains(&(i - 1));
                if out {
                    c.out(a.far, Out::Bodies);
                }
                !out
            });
        }
        self.bodies = n[0].min(PEOPLE_MOST) + n[1].min(CARS_MOST);

        // How much each structure counts, by the best of its instances, and how large it stands; what there is room for, that first.
        let (mut ranks, mut scales): (Few<usize, f32>, Few<usize, f32>) = Default::default();
        let mut close = Set::default();
        let tight = w.tight;
        let stands = |way: &Way, distance: f32| large(way) / if tight && distance > COARSE_FROM { COARSE } else { 1.0 };
        for a in &all {
            let made = self.known[a.of].as_ref().is_some_and(|k| k.made.is_some());
            // (In the far array nothing is near.)
            let r = rank(a.bounds.longest(), if a.far { a.distance.max(REACH + 1.0) } else { a.distance }, made);
            let of = ranks.entry(a.of).or_insert(r);
            *of = of.max(r);
            let of = scales.entry(a.of).or_insert(0.0);
            *of = of.max(stands(&a.way, a.distance));
            if !a.far && a.distance <= REACH {
                close.insert(a.of);
            }
        }
        for &(r, of, ref way, least, _) in &unread {
            let scale = stands(way, least);
            let e = ranks.entry(of).or_insert(r);
            *e = e.max(r);
            let e = scales.entry(of).or_insert(0.0);
            *e = e.max(scale);
        }
        let mut first: Vec<usize> = ranks.keys().copied().collect();
        first.sort_unstable_by(|a, b| ranks[b].total_cmp(&ranks[a]).then(a.cmp(b)));
        let size = |&of: &usize| self.known[of].as_ref().map_or(0, |k: &Known| if k.size != 0 { k.size } else { bytes_of(k.shape.triangles, !plain("trim")) });
        let room = room_of(pool_bytes() - PARTS);
        let wants: u64 = first.iter().map(size).sum();
        // (By what each would take as it is, not by what it takes drawn together: else it would go to and fro. From the next round on what is far
        // is made again, a few at a time.)
        let as_it_is = |of: &usize| size(of).max(self.known[*of].as_ref().map_or(0, |k| bytes_of(k.shape.triangles, true)));
        w.tight = wants > room || (w.tight && first.iter().map(as_it_is).sum::<u64>() > room);
        let fits = fitting(first.iter().map(size), room);
        let mut full = 0;
        for (&of, fits) in first.iter().zip(fits) {
            match self.known[of].as_mut() {
                Some(k) if fits => k.wanted = round,
                _ => full += 1,
            }
        }
        for (&of, &s) in &scales {
            // (What was built for a smaller place than it stands at now is too coarse there. It stands until it is built again.)
            // (And what was built as it is, where not all fits.)
            if let Some(k) = self.known[of].as_mut().filter(|k| k.made.is_some() && (s > 1.25 * k.scale || (tight && k.scale > 2.0 * s))) {
                k.redo = true;
            }
        }

        // What is to be built: here and now what is near, on the other threads the rest.
        let bare = atonce::on() && self.laid.is_empty();
        let (mut waiting, mut queue, mut rest) = (0, Vec::new(), Vec::new());
        for &of in &first {
            if began.elapsed() < self.spell() / 2 {
                self.looked_at_again(of);
            }
            let Some(k) = self.known[of].as_mut().filter(|k| k.wanted == round) else { continue };
            if k.short.1 != 0 && round >= k.short.1 && k.made.is_some() {
                k.short.1 = 0;
                (k.redo, k.stale) = (true, true);
                self.again += 1;
            }
            let again = k.redo && k.made.is_some() && round >= k.redo_from;
            if !k.lacks(round) && !again {
                continue;
            }
            let since = *k.wants.get_or_insert(round);
            if k.panes.is_none() && round < since + untold(hurry || bare) {
                waiting += 1;
            } else if close.contains(&of) {
                queue.push(of);
            } else if !w.asked.contains_key(&of) && round >= k.redo_from {
                // (One that found no room asks again a while later.)
                rest.push(of);
            }
        }
        queue.sort_by_key(|&of| self.known[of].as_ref().is_some_and(|k| k.made.is_some()));
        let mut left_out = HashSet::new();
        self.build_these(&queue, (&ranks, &scales), began, (&mut waiting, &mut full, &mut left_out));
        waiting += rest.len() + w.asked.len();
        self.whole_rest(w, rest, (&ranks, &scales));
        self.short = if left_out.is_empty() { 0 } else { self.short + 1 };

        for &(_, of, _, least, far) in &unread {
            let waits = self.known[of].as_ref().is_some_and(|k| k.wanted == round && round >= k.redo_from);
            c.out(far, if waits { Out::Waits } else { Out::NoRoom });
            if !waits {
                c.no_room_at = c.no_room_at.min(least);
            }
        }
        // How far nothing is missing.
        let mut have = 0;
        for a in &all {
            let Some(k) = self.known[a.of].as_ref() else { continue };
            if k.wanted != round {
                c.out(a.far, Out::NoRoom);
                c.no_room_at = c.no_room_at.min(a.distance);
            } else if k.made.is_some() {
                have += 1;
            } else if k.clear {
                c.out(a.far, Out::Panes);
            } else {
                c.out(a.far, if k.rests(round) { Out::Unread } else if left_out.contains(&a.of) || round < k.redo_from { Out::NoRoom } else { Out::Waits });
                if !a.far && a.distance <= REACH && k.lacks(round) {
                    self.boxes.push((a.bounds, a.body, a.mask));
                    if !left_out.contains(&a.of) {
                        lack.add(a.of, a.distance, round < k.came + YOUNG);
                    }
                }
            }
        }
        self.fresh.retain(|&i, _| self.known[i].as_ref().is_some_and(|k| k.wanted == round && k.lacks(round)));
        nearest_only(&mut self.boxes);
        if !gaps() {
            self.boxes.clear();
        }
        self.with_gaps += u32::from(!self.boxes.is_empty());
        self.most_gaps = self.most_gaps.max(self.boxes.len() as u32);
        self.turns.titles = crate::screenprobes::title::able();
        let was = self.stand;
        self.stand = self.turns.held_not(was, Stand { on: have > 0, whole: REACH, less: 0 });
        self.speeds.saw(speed, pace);
        if was.on != self.stand.on {
            tracing::info!("software rays: {}: {have} instances in the whole tree, {} missing near{}", if self.stand.on { "they start" } else { "they stop" }, lack.count, self.missing(&lack));
        }
        if self.stand.on {
            self.without = None;
        } else if let Some(s) = self.without_for(began) {
            tracing::info!("software rays: none for {s:.0} s now: nothing of the title's scene is in our tree yet, {} missing near{}", lack.count, self.missing(&lack));
        }
        self.whole_top(w, &all, camera, &mut c, (waiting, full));
        w.counts = c;
        if crate::rthold::asked() {
            crate::rthold::settled(self.stand.on && lack.count == 0 && waiting == 0);
        }
        self.whole_line(w);
        if hurry {
            self.haste.rounds += 1;
            self.haste.ms += began.elapsed().as_secs_f32() * 1e3;
        }
        lack.count == 0
    }

    /// Takes what the other threads have made, and gives them more of `rest`, what counts most first.
    fn whole_rest(&mut self, w: &mut Whole, rest: Vec<usize>, (ranks, scales): (&Few<usize, f32>, &Few<usize, f32>)) {
        let round = self.round;
        let mut sent = 0;
        while sent < SENDS
            && let Some(m) = w.hands.as_ref().and_then(|h| h.take.try_recv().ok())
        {
            w.out -= 1;
            if w.asked.get(&m.of) != Some(&m.asked) {
                continue;
            }
            w.asked.remove(&m.of);
            if self.took(m.of, m.got).is_none() {
                continue;
            }
            let Some(k) = self.known[m.of].as_mut() else { continue };
            // (Word of its panes came meanwhile: another thing.)
            if m.panes.is_some() && m.panes != k.panes || m.panes.is_none() && k.panes.as_ref().is_some_and(|p| p.contains(&true)) {
                continue;
            }
            self.through += m.through;
            let Some(mut words) = m.words else {
                self.unmade(m.of);
                if let Some(k) = self.known[m.of].as_mut() {
                    (k.scale, k.print, k.clear) = (m.scale, m.print, true);
                }
                continue;
            };
            let bytes = (words.words.len() as u64 * 4).next_multiple_of(256);
            if k.made.is_none() {
                k.size = bytes;
            }
            let Some(range) = self.room_before(bytes, ranks.get(&m.of).copied().unwrap_or(0.0), ranks) else {
                if let Some(k) = self.known[m.of].as_mut() {
                    k.redo_from = round + AGAIN;
                }
                continue;
            };
            if let Some(k) = self.known[m.of].as_mut() {
                (k.scale, k.print, k.size) = (m.scale, m.print, bytes);
            }
            let root = words.placed(range.0);
            self.put(range.0, as_bytes(&words.words), false);
            self.lay(m.of, (root, range, m.count));
            self.now_laid.insert(range.0);
            self.built += 1;
            w.built += 1;
            sent += bytes as usize;
        }
        for of in rest {
            let Some(h) = w.hands.as_ref().filter(|h| w.out < AHEAD * h.many) else { break };
            let Some(k) = self.known[of].as_ref() else { continue };
            w.asks += 1;
            let job = Job { of, asked: w.asks, shape: k.shape.clone(), held: k.held.clone().or_else(|| self.fresh.get(&of).cloned()), panes: k.panes.clone(), scale: scales.get(&of).copied().unwrap_or(1.0) };
            if h.ask.send(job).is_ok() {
                w.asked.insert(of, w.asks);
                w.out += 1;
            }
        }
    }

    /// The top level over what is made of `all`, each part of it unless it stands on the card as it is.
    fn whole_top(&mut self, w: &mut Whole, all: &[At], camera: V, c: &mut Counts, (waiting, full): (usize, usize)) {
        let start = Instant::now();
        let round = self.round;
        if w.about.is_none_or(|about| off(about, camera) > DRIFTS) {
            // (All places are about another one from here on. What is on the card stays there until the new one is.)
            w.limbo.extend(w.parts.drain().filter_map(|p| p.1.range));
            (w.about, w.over, w.last) = (Some(camera), [None; ARRAYS], 0);
        }
        let about = w.about.unwrap_or(camera);
        let by: V = std::array::from_fn(|k| camera[k] - about[k]);
        let shifted = |b: &Box3| Box3 { lo: std::array::from_fn(|k| b.lo[k] + by[k]), hi: std::array::from_fn(|k| b.hi[k] + by[k]) };
        let moved = |way: &Way| -> Way { std::array::from_fn(|k| way[k] + if k % 4 == 3 { by[k / 4] } else { 0.0 }) };

        // The colours, each structure's once.
        let mut runs: Few<usize, u32> = Few::default();
        let mut in_tree = Set::default();
        let paint = PAINT.get().map(|at| (at, colour::day_now(at)));
        let mut looks = colour::LOOKS;
        for a in all {
            if runs.contains_key(&a.of) {
                continue;
            }
            let Some(k) = self.known[a.of].as_mut().filter(|k| k.wanted == round) else { continue };
            let Some((_, range, _)) = k.made else { continue };
            in_tree.insert(range.0);
            let mut run = 0;
            if let (Some((at, day)), Known { run: Some(r), shape, .. }) = (paint, k) {
                r.step(at, &mut self.kinds, shape, day, &mut looks);
                let (at, news) = w.painted(a.of, r.words(), round);
                run = at;
                if news && at != 0 {
                    let words = w.paints[&a.of].words.clone();
                    self.put(u64::from(at), as_bytes(&words), true);
                }
            }
            runs.insert(a.of, run);
        }

        // What stands still, by the part it is in; what is large, in a part of its array's own that is none.
        let mut still: Vec<(u64, u32, u32)> = Vec::with_capacity(all.len());
        let mut moves = Vec::new();
        let mut n = [0; ARRAYS];
        for (i, a) in all.iter().enumerate() {
            let Some(k) = self.known[a.of].as_ref().filter(|k| k.wanted == round) else { continue };
            let Some((_, _, count)) = k.made else { continue };
            let f = usize::from(a.far);
            c.ours[f] += 1;
            c.triangles[f] += u64::from(count);
            if a.body {
                moves.push(a);
                continue;
            }
            let large = a.bounds.longest() >= LARGE[f] && n[f] < LARGE_MOST[f];
            n[f] += usize::from(large);
            let square = |k: usize| ((f64::from(0.5 * (a.bounds.lo[k] + a.bounds.hi[k])) + f64::from(camera[k]) + ASKEW) / f64::from(CELL[f])).floor() as i64 as u64 & 0xFF_FFFF;
            let key = (f as u64) << 63 | if large { 1 << 62 } else { square(0) << 24 | square(1) };
            still.push((key, a.of as u32, i as u32));
        }
        still.sort_unstable();
        let instance = |a: &At, s: &Stood| -> Option<tree::Instance> {
            Some(tree::Instance { bounds: shifted(&a.bounds), into: tree::inverse(&moved(&a.way))?, root: s.is[0], room: a.room, run: s.is[2], mask: a.mask, person: false, car: false })
        };
        let mut anew: Vec<(u64, Vec<Stood>, Vec<tree::Instance>)> = Vec::new();
        for group in still.chunk_by(|a, b| a.0 == b.0) {
            let key = group[0].0;
            let now: Vec<Stood> = group.iter().filter_map(|g| stood(&self.known, &all[g.2 as usize], camera, &runs)).collect();
            if let Some(p) = w.parts.get_mut(&key)
                && stands_as(&mut p.of, &now)
            {
                p.seen = round;
                continue;
            }
            let instances = group.iter().zip(&now).filter_map(|(g, s)| instance(&all[g.2 as usize], s)).collect();
            anew.push((key, now, instances));
        }
        let mut over = [false; ARRAYS];
        // (What has nobody in it any more.)
        w.parts.retain(|key, p| {
            let stays = p.seen == round || anew.iter().any(|a| a.0 == *key);
            if !stays {
                over[(key >> 63) as usize] = true;
                w.limbo.extend(p.range);
            }
            stays
        });
        w.paints.retain(|_, p| {
            // (Kept a while: what is given back is told again.)
            let stays = p.seen + SHELF > round;
            if !stays {
                w.limbo.push(p.range);
            }
            stays
        });
        let trees = {
            let hands = if anew.len() > 24 { atonce::hands(true) } else { 1 };
            // (What is large lies in the tree over all, not in one of its own.)
            aside(|| atonce::beside(&anew, hands, |a| if a.0 >> 62 & 1 == 0 { tree::top(&a.2) } else { None }))
        };
        w.parts_made += anew.len() as u32;
        let mut large: [Option<Vec<tree::Instance>>; ARRAYS] = [None, None];
        for ((key, of, instances), t) in anew.into_iter().zip(trees) {
            let f = (key >> 63) as usize;
            over[f] = true;
            w.limbo.extend(w.parts.remove(&key).and_then(|p| p.range));
            let mut part = Part { of, made: None, range: None, seen: round };
            if key >> 62 & 1 != 0 {
                large[f] = Some(instances);
            } else if let Some(mut t) = t {
                let Some(range) = w.free.take(t.words.len() as u64 * 4) else {
                    // (Nothing of it stands then, and it is tried again with the next round.)
                    static SAID: std::sync::Once = std::sync::Once::new();
                    SAID.call_once(|| tracing::warn!("software rays: no room for a part of the tree's top level (said once)"));
                    continue;
                };
                part.made = Some((t.placed(range.0), t.bounds));
                part.range = Some(range);
                self.put(range.0, as_bytes(&t.words), true);
            }
            w.parts.insert(key, part);
        }
        // The trees over the parts.
        let mut words: [Vec<u32>; ARRAYS] = Default::default();
        for f in 0..ARRAYS {
            if !over[f] {
                continue;
            }
            w.overs_made += 1;
            let there: Vec<(u32, Box3)> = w.parts.iter().filter(|p| (p.0 >> 63) as usize == f).filter_map(|p| p.1.made).collect();
            // (Those that stand as they did are not made anew above: they are asked for once more.)
            let large = large[f].take().unwrap_or_else(|| {
                let key = (f as u64) << 63 | 1 << 62;
                still.iter().filter(|s| s.0 == key).filter_map(|s| instance(&all[s.2 as usize], &stood(&self.known, &all[s.2 as usize], camera, &runs)?)).collect()
            });
            w.over[f] = aside(|| tree::over(&large, &there)).map(|mut t| {
                let root = t.placed(OVER_AT[f]);
                words[f] = t.words;
                (root, t.bounds)
            });
            assert!(OVER_AT[f] + words[f].len() as u64 * 4 <= OVER_AT[f + 1], "a tree over the parts has its place");
        }

        // What moves, and what is near and not built yet, over the near array's.
        let mut hash = 0xcbf29ce484222325u64;
        let mut mix = |v: u64| hash = (hash ^ v).wrapping_mul(0x100000001b3).rotate_left(23);
        let mut instances = Vec::with_capacity(moves.len() + self.boxes.len() + 256);
        // (Somebody by their parts is a small tree of their own, all of them before what else moves.)
        let (mut people, mut theirs, mut own): (Vec<u32>, Vec<(u32, Box3)>, Vec<tree::Instance>) = Default::default();
        w.people = [0; 2];
        for a in moves {
            if let Some(ways) = self.known[a.of].as_ref().filter(|k| k.shape.figure && a.distance < PARTS_TO).and_then(|k| posed(k, &a.way))
                && let Some(root) = self.cube(w)
            {
                w.people[0] += 1;
                let run = runs.get(&a.of).copied().unwrap_or(0);
                own.clear();
                for way in ways {
                    let Some(into) = tree::inverse(&moved(&way)) else { continue };
                    let bounds = shifted(&carried(&Box3 { lo: [-0.5; 3], hi: [0.5; 3] }, &way));
                    own.push(tree::Instance { bounds, into, root, room: a.room, run, mask: a.mask, person: true, car: false });
                }
                let (words, root, bounds) = tree::as_they_lie(&own, MOVES_AT + people.len() as u64 * 4);
                people.extend(words);
                theirs.push((root, bounds));
                // (Bones are never still.)
                mix(round);
                continue;
            }
            w.people[1] += u32::from(self.known[a.of].as_ref().is_some_and(|k| k.shape.figure));
            let Some(s) = stood(&self.known, a, camera, &runs) else { continue };
            s.way.iter().for_each(|v| mix((v * 512.0).round() as i64 as u64));
            mix(u64::from(s.is[0]) ^ u64::from(s.is[1]) << 32);
            mix(u64::from(s.is[2]));
            let Some(mut i) = instance(a, &s) else { continue };
            (i.person, i.car) = self.known[a.of].as_ref().map_or((false, false), |k| (k.shape.figure, k.shape.car));
            instances.push(i);
        }
        for (b, body, mask) in &self.boxes {
            for (v, k) in b.lo.iter().chain(&b.hi).zip([0, 1, 2, 0, 1, 2]) {
                mix(((f64::from(*v) + f64::from(camera[k])) * 512.0).round() as i64 as u64);
            }
            mix(u64::from(*body) | u64::from(*mask) << 1);
            instances.push(tree::Instance { bounds: shifted(b), into: [0.0; 12], root: 0, room: 0, run: 0, mask: *mask, person: false, car: *body });
        }
        let on = self.stand.on;
        mix(u64::from(on));
        if tells_moved() {
            let near: Vec<Near> = all.iter().filter(|a| !a.far && a.distance <= REACH).map(|a| Near { of: a.of, room: a.room, way: a.way, bounds: a.bounds, distance: a.distance }).collect();
            self.tell_moved(&near, camera);
        }
        if hash == w.last && over == [false; ARRAYS] && self.limbo.is_empty() && w.limbo.is_empty() {
            self.send(None);
            return;
        }
        w.last = hash;
        let (above, root) = match aside(|| tree::over(&instances, &theirs)) {
            Some(mut t) => {
                let (more, root) = t.beside(w.over[0], MOVES_AT + people.len() as u64 * 4);
                people.extend(more);
                (people, root)
            }
            None => (Vec::new(), w.over[0].map_or(0, |r| r.0)),
        };
        assert!(MOVES_AT + above.len() as u64 * 4 <= TOP_BYTES, "what moves has its place");
        let count = c.ours[0] + self.boxes.len() as u32;
        let mut all_words = vec![0u32; TOP_AT as usize / 4];
        all_words[..tree::HEADER / 4].copy_from_slice(&tree::header(root, u32::try_from(c.triangles[0]).unwrap_or(u32::MAX), count, about, FAR));
        all_words[tree::WHOLE] = if on { FAR } else { 0.0 }.to_bits();
        let mut beyond = vec![0u32; 16];
        beyond[..tree::HEADER / 4].copy_from_slice(&tree::header(w.over[1].map_or(0, |r| r.0), u32::try_from(c.triangles[1]).unwrap_or(u32::MAX), c.ours[1], about, FAR));
        // (Where a ray goes on in it: from this far off the camera.)
        beyond[tree::WHOLE] = BALL.to_bits();
        // (All of it in one chunk, which one list copies: a header never stands over another's nodes.)
        let bytes = 4 * (all_words.len() + words[0].len() + words[1].len() + above.len() + beyond.len()) + 128;
        if self.open.as_ref().is_some_and(|o| CHUNK - o.1 < bytes) {
            self.send(None);
        }
        for (at, words) in [(OVER_AT[0], &words[0]), (OVER_AT[1], &words[1]), (MOVES_AT, &above), (ring::HEADER_AT, &beyond), (0, &all_words)] {
            if !words.is_empty() {
                self.put(at, as_bytes(words), true);
            }
        }
        self.send(Some(on));
        self.in_tree = in_tree;
        for r in std::mem::take(&mut self.limbo) {
            self.free.give(r);
        }
        for r in w.limbo.drain(..) {
            w.free.give(r);
        }
        let triangles = u32::try_from(c.triangles[0] + c.triangles[1]).unwrap_or(u32::MAX);
        self.say((c.ours[0] + c.ours[1]) as usize, triangles, start.elapsed().as_secs_f32() * 1e3, waiting, full);
    }

    /// The cube's root in the buffer, put there with the first who needs it.
    fn cube(&mut self, w: &mut Whole) -> Option<u32> {
        if w.cube.is_none() {
            let t = Raw::cube().shape().ok()?.read().ok()?.triangles;
            let numbers = if numbered() { vec![0; t.len()] } else { Vec::new() };
            let mut words = tree::structure_of(&t, &numbers, !plain("pairs"))?;
            let range = w.free.take(words.words.len() as u64 * 4)?;
            let root = words.placed(range.0);
            self.put(range.0, as_bytes(&words.words), true);
            w.cube = Some((root, range));
        }
        w.cube.map(|c| c.0)
    }

    /// Every ten seconds what the title's arrays have and what of it is in ours.
    fn whole_line(&mut self, w: &mut Whole) {
        if self.line_due() {
            let laid: u64 = self.laid.values().map(|t| t.made.1.1).sum();
            let parts = PARTS - w.free.0.values().sum::<u64>();
            let n = w.rounds.max(1) as f32;
            tracing::info!(
                "software rays: the whole scene: {}{}{}; {:.1} MB of structures, {:.2} MB of top level and colours; a round of our thread {:.2} ms, {:.1} at most; a round makes {:.1} parts of {} and {:.2} trees over them; {} built beside it since the last line, {} asked for; told anew and standing with their last shape {}, read again as their vertices were not all there {}; people by their bones {}, as plain shapes {}",
                w.counts,
                if w.counts.no_room_at.is_finite() { format!("; the nearest without room is {:.0} m off", w.counts.no_room_at) } else { String::new() },
                if w.tight { "; what is farther than 96 m is drawn together, as not all would fit" } else { "" },
                laid as f32 / 1048576.0,
                parts as f32 / 1048576.0,
                w.ms / n,
                w.longest,
                w.parts_made as f32 / n,
                w.parts.len(),
                w.overs_made as f32 / n,
                w.built,
                w.asked.len(),
                std::mem::take(&mut self.stale),
                std::mem::take(&mut self.again),
                w.people[0],
                w.people[1],
            );
            (w.rounds, w.parts_made, w.overs_made, w.ms, w.longest, w.built) = (0, 0, 0, 0.0, 0.0, 0);
        }
        self.way_here();
    }
}

#[cfg(test)]
mod tests;
