//! What stands still farther off than the tree reaches ([`super`]), coarse: a ring from there to `LARP_SWRT_RING` metres about the
//! camera, for the rays that light the title's world probes and its cache and go on where the tree ends (`tree_beyond` in `swrt.hlsl`).
//! Large things first, by their size over their distance; each once, its corners drawn to a grid of a metre, in a part of the tree's
//! buffer of their own, with a top level of their own. Read and made on threads of their own below normal priority, so that no round waits;
//! but in the first frame after a cut, which waits for the tree, on all hands in what is left of its time.

use super::*;

/// The bytes of it: what is made, and before that its top level with the colours it names.
const BYTES: u64 = 8 << 20;
/// What the tree itself has at the least: in a smaller buffer there is no ring.
const NEAR: u64 = 16 << 20;
const TOP: u64 = 128 << 10;
/// Where the shader finds it: root, instances, how far it goes, the camera its places are about, as the tree's own header.
pub(super) const HEADER_AT: u64 = MOVES_AT - 64;
/// The grid (metres, in the world), and the least size of a thing, of its distance.
pub(super) const CELL: f32 = 1.0;
const LEAST: f32 = 0.1;
/// The most places: a top level of so many has room in half of [`TOP`], however it is parted (an instance and a node of boxes each).
const MOST: usize = 340;
/// Headers read for a box in one round, but for a cut's.
const COLD: usize = 32;
/// Farther off by its origin nothing is looked at whose box is not known.
const FARTHEST: f32 = 150.0;
/// How far it reaches where nothing else is asked for: what lights a street by night stands within it, and by day the sky gives the rest.
const REACHES: f32 = 32.0;
/// What lies so far inside the tree's reach is of no use here.
const WITHIN: f32 = 6.0;
/// Rounds between two looks at what there is, the metres of the camera's way that bring one sooner, and those that make its top level anew.
const LOOKS: u64 = 10;
const MOVED: f32 = 2.0;
const ANEW: f32 = 4.0;
/// Things handed to a thread before the first is made.
const AHEAD: usize = 2;
/// The bytes a round sends up at most.
const SENDS: usize = 1 << 20;
/// Rounds a thing given back is kept for its next name, and until one that could not be read is tried again.
const KEPT: u64 = 600;
const AGAIN: u64 = 60;

/// How far it reaches: `LARP_SWRT_RING`, in metres to 96, and no farther than the tree itself for none (0); not asked for, [`REACHES`] where
/// every probe has rays of its own (`LARP_SWRT_EVERY`), as only their light asks this far.
pub(super) fn reach() -> f32 {
    static ASKED: OnceLock<f32> = OnceLock::new();
    *ASKED.get_or_init(|| {
        let asked = std::env::var("LARP_SWRT_RING").ok();
        let far = reach_of(asked.as_deref(), crate::swrtevery::wanted() != 0);
        if far > 0.0 {
            tracing::info!(metres = far, mb = BYTES >> 20, "software rays: what stands still farther off than the tree is there too, coarse (LARP_SWRT_RING)");
        }
        far
    })
}
fn reach_of(asked: Option<&str>, every: bool) -> f32 {
    match asked.and_then(|v| v.trim().parse::<f32>().ok()) {
        Some(v) if v > REACH => v.min(96.0),
        Some(_) => 0.0,
        None if every => REACHES,
        None => 0.0,
    }
}
/// Whether it, the top level and what the tree needs have room in a buffer whose own part ends at `end`.
fn fits(end: u64) -> bool {
    end >= TOP_BYTES + BYTES + NEAR
}

/// A thing made coarse: its tree, what it was made of, whose it is (none: given back), and the round it was last wanted in.
struct Piece {
    made: (u32, (u64, u64), u32),
    print: u64,
    panes: Option<Vec<bool>>,
    scale: f32,
    of: Option<usize>,
    last: u64,
}
/// A thing to be made: its number, and that of the asking; how large it stands.
struct Job {
    of: usize,
    asked: u64,
    shape: Arc<Shape>,
    held: Option<Arc<Read>>,
    panes: Option<Vec<bool>>,
    scale: f32,
}
/// What came of it: what it was made of, its triangles, their tree. None: it cannot be read, or nothing of it stops a ray.
struct Made {
    of: usize,
    asked: u64,
    panes: Option<Vec<bool>>,
    scale: f32,
    what: Option<(u64, u32, tree::Words)>,
}
/// The threads: they end with the one that asks.
struct Hands {
    ask: std::sync::mpsc::Sender<Job>,
    take: std::sync::mpsc::Receiver<Made>,
    many: usize,
}
impl Hands {
    fn new() -> Hands {
        let ((ask, jobs), (give, take)) = (std::sync::mpsc::channel::<Job>(), std::sync::mpsc::channel());
        let jobs = Arc::new(Mutex::new(jobs));
        let many = (1..=(atonce::hands(true) / 2).clamp(1, 3))
            .filter(|_| {
                let (jobs, give) = (jobs.clone(), give.clone());
                let work = move || {
                    loop {
                        let Ok(j) = lock(&jobs).recv() else { return };
                        let what = coarse(&j, true);
                        if give.send(Made { of: j.of, asked: j.asked, panes: j.panes, scale: j.scale, what }).is_err() {
                            return;
                        }
                    }
                };
                std::thread::Builder::new().name("software rays, farther off".into()).spawn(work).is_ok()
            })
            .count();
        Hands { ask, take, many }
    }
}
/// Where one stands in the world.
struct Place {
    stood: Stood,
    bounds: Box3,
    rank: f32,
}

#[derive(Default)]
pub(super) struct Ring {
    pub(super) reach: f32,
    at: u64,
    free: Ranges,
    /// Freed, but named by the top level on the card.
    limbo: Vec<(u64, u64)>,
    pieces: HashMap<u64, Piece>,
    by_of: Few<usize, u64>,
    /// The instances of the last look with their distance, until they are gone through; its round and camera.
    seen: Option<Vec<(f32, usize, Way, u32)>>,
    looked: Option<(u64, V)>,
    /// Some headers were left for the next round.
    more: bool,
    places: Vec<Place>,
    /// What is to be made yet, the last first.
    todo: Vec<usize>,
    /// What the threads have, by the number of the asking (another's by now if it is not that), and all askings so far.
    hands: Option<Hands>,
    asked: Few<usize, u64>,
    asks: u64,
    out: usize,
    bad: Few<usize, u64>,
    /// The top level on the card: what it is of, the trees it names, its camera, its colours; `stale`: there is more by now.
    top: Vec<Stood>,
    named: Set<u64>,
    about: V,
    painted: Vec<u32>,
    sent: u64,
    stale: bool,
    full: bool,
    /// Made since the log's last line, in how many ms.
    built: (u32, f32),
}

impl Ring {
    /// One that reaches so far, in the buffer's bytes up to `end`; without a reach it takes none.
    pub(super) fn new(reach: f32, end: u64) -> Ring {
        if reach <= 0.0 {
            return Ring::default();
        }
        if !fits(end) {
            tracing::warn!(mb = end >> 20, "software rays: no ring of what stands farther off: the tree's memory is too small for both");
            return Ring::default();
        }
        // (The threads are there before the first cut asks for them.)
        let at = end - BYTES;
        Ring { reach, at, free: Ranges(BTreeMap::from([(at + TOP, BYTES - TOP)])), hands: Some(Hands::new()), ..Ring::default() }
    }
    pub(super) fn bytes(&self) -> u64 {
        if self.reach > 0.0 { BYTES } else { 0 }
    }
    /// Whether the instances are to be handed to [`Ring::see`] in this round.
    pub(super) fn looks(&self, round: u64, camera: V) -> bool {
        self.reach > 0.0 && self.looked.is_none_or(|(at, from)| self.more || round >= at + LOOKS || off(camera, from) > MOVED)
    }
    pub(super) fn see(&mut self, round: u64, camera: V, seen: Vec<(f32, usize, Way, u32)>) {
        (self.looked, self.seen) = (Some((round, camera)), Some(seen));
    }
    /// Structure `of` is no more, or another.
    pub(super) fn gone(&mut self, of: usize) {
        self.bad.remove(&of);
        self.asked.remove(&of);
        if let Some(p) = self.by_of.remove(&of).and_then(|at| self.pieces.get_mut(&at)) {
            p.of = None;
        }
    }
    fn drop(&mut self, at: u64) {
        let Some(p) = self.pieces.remove(&at) else { return };
        if let Some(of) = p.of {
            self.by_of.remove(&of);
        }
        if self.named.contains(&at) {
            self.limbo.push(p.made.1);
            self.stale = true;
        } else {
            self.free.give(p.made.1);
        }
    }
    /// Room, if need be that of what was not wanted at the last look, the longest first.
    fn room(&mut self, len: u64) -> Option<(u64, u64)> {
        loop {
            if let Some(r) = self.free.take(len) {
                return Some(r);
            }
            // (Enough has given way: it is free after the next top level.)
            if self.limbo.iter().map(|r| r.1).sum::<u64>() >= len {
                return None;
            }
            let last = self.looked?.0;
            let oldest = self.pieces.iter().filter(|p| p.1.last < last).min_by_key(|p| (p.1.last, *p.0)).map(|p| *p.0)?;
            self.drop(oldest);
        }
    }
    pub(super) fn whole(&self) -> bool {
        self.seen.is_none() && !self.more && self.todo.is_empty() && self.out == 0 && !self.stale
    }
    /// For the log: its pieces, their triangles and bytes, those that wait.
    pub(super) fn figures(&self) -> (usize, u32, u64, usize) {
        let own = || self.pieces.values().filter(|p| p.of.is_some());
        (own().count(), own().map(|p| p.made.2).sum(), own().map(|p| p.made.1.1).sum(), self.todo.len() + self.asked.len())
    }
}
fn off(a: V, b: V) -> f32 {
    (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>().sqrt()
}

impl Work {
    /// In the first frame after a cut, with the tree whole: all of it on all hands, until `spare` is over; the rest comes as ever.
    pub(super) fn ring_at_once(&mut self, spare: Duration) {
        let (began, Some((camera, _))) = (Instant::now(), self.camera) else { return };
        if self.ring.reach <= 0.0 || self.failed || !self.stand.on {
            return;
        }
        if let Some(seen) = self.ring.seen.take() {
            self.ring_places(seen, true);
        }
        let hands = atonce::hands(true);
        while !self.ring.todo.is_empty() && began.elapsed() < spare {
            let left = self.ring.todo.len().saturating_sub(2 * hands);
            let some = self.ring.todo.split_off(left);
            let mut jobs: Vec<Job> = some.into_iter().rev().filter_map(|of| self.ring_job(of)).collect();
            jobs.sort_by_key(|j| std::cmp::Reverse(j.shape.triangles));
            let made = atonce::beside(&jobs, hands, |j| coarse(j, false));
            for (j, what) in jobs.into_iter().zip(made) {
                self.ring_laid(Made { of: j.of, asked: j.asked, panes: j.panes, scale: j.scale, what });
            }
        }
        self.ring_top(camera, true);
        self.ring.built.1 += began.elapsed().as_secs_f32() * 1e3;
        self.send(None);
    }

    /// Thing `of` as it is to be made, unless it is being made.
    fn ring_job(&mut self, of: usize) -> Option<Job> {
        let r = &mut self.ring;
        let k = self.known[of].as_ref().filter(|_| !r.asked.contains_key(&of))?;
        let scale = r.places.iter().filter(|p| p.stood.of == of).map(|p| large(&p.stood.way)).fold(0.0, f32::max);
        r.asks += 1;
        r.asked.insert(of, r.asks);
        Some(Job { of, asked: r.asks, shape: k.shape.clone(), held: k.held.clone(), panes: k.panes.clone(), scale })
    }

    /// What has been made is laid down, if it is still asked for: its bytes.
    fn ring_laid(&mut self, m: Made) -> usize {
        let (r, round) = (&mut self.ring, self.round);
        if r.asked.get(&m.of) != Some(&m.asked) {
            return 0;
        }
        r.asked.remove(&m.of);
        let Some((print, count, mut words)) = m.what else {
            r.bad.insert(m.of, round);
            return 0;
        };
        if let Some(old) = r.by_of.get(&m.of).copied() {
            r.drop(old);
        }
        let bytes = (words.words.len() as u64 * 4).next_multiple_of(256);
        // (Without room for it, or until what gave way is named no more: a later look asks again.)
        let Some(range) = r.room(bytes) else {
            r.full = true;
            r.todo.clear();
            return 0;
        };
        let root = words.placed(range.0);
        r.by_of.insert(m.of, range.0);
        r.pieces.insert(range.0, Piece { made: (root, range, count), print, panes: m.panes, scale: m.scale, of: Some(m.of), last: round });
        r.stale = true;
        r.built.0 += 1;
        self.put(range.0, as_bytes(&words.words), false);
        bytes as usize
    }

    /// After a round, with the frame that waited for it gone on: a little more of the ring.
    pub(super) fn ring(&mut self) {
        if self.ring.reach <= 0.0 || self.failed || !self.stand.on {
            return;
        }
        let Some((camera, _)) = self.camera else { return };
        let began = Instant::now();
        if let Some(seen) = self.ring.seen.take() {
            self.ring_places(seen, false);
        }
        // What the threads have made is laid down; those who can have more get it.
        let mut sent = 0;
        while sent < SENDS
            && let Some(m) = self.ring.hands.as_ref().and_then(|h| h.take.try_recv().ok())
        {
            self.ring.out -= 1;
            sent += self.ring_laid(m);
        }
        while self.ring.hands.as_ref().is_some_and(|h| self.ring.out < AHEAD * h.many)
            && let Some(of) = self.ring.todo.pop()
        {
            let Some(job) = self.ring_job(of) else { continue };
            if self.ring.hands.as_ref().is_some_and(|h| h.ask.send(job).is_ok()) {
                self.ring.out += 1;
            }
        }
        self.ring_top(camera, false);
        self.ring.built.1 += began.elapsed().as_secs_f32() * 1e3;
        // (What was written goes up without waiting for the next round's.)
        self.send(None);
    }

    /// What of `seen` belongs to it and where, and what of that is to be made.
    /// `all`: whatever has to be read for it, or no more than [`COLD`] headers.
    fn ring_places(&mut self, seen: Vec<(f32, usize, Way, u32)>, all: bool) {
        let Some((round, camera)) = self.ring.looked else { return };
        // The headers of what has no box yet, the nearest by their origins first; of the rest nothing is known before a later round.
        let mut each = Set::default();
        let mut cold: Vec<(f32, usize)> = seen
            .iter()
            .filter(|s| s.0 <= FARTHEST && self.known[s.1].as_ref().is_some_and(|k| k.bounds.is_none() && k.about.is_none() && !k.shape.body() && round >= k.from) && each.insert(s.1))
            .map(|s| (s.0, s.1))
            .collect();
        self.ring.more = !all && cold.len() > COLD;
        if self.ring.more {
            cold.select_nth_unstable_by(COLD, |a, b| a.0.total_cmp(&b.0));
            cold.truncate(COLD);
        }
        let read = {
            let known = &self.known;
            atonce::beside(&cold, if all { atonce::hands(true) } else { 1 }, |c| known[c.1].as_ref().and_then(|k| k.shape.about()))
        };
        for (c, about) in cold.iter().zip(read) {
            if let Some(k) = self.known[c.1].as_mut() {
                k.about = Some(about);
            }
        }
        let mut places = Vec::new();
        for (_, of, way, room) in seen {
            let Some(k) = self.known[of].as_ref().filter(|k| !k.shape.body() && !k.clear && round >= k.from) else { continue };
            let Some(b) = k.bounds.or(k.about.flatten()) else { continue };
            let bounds = b.carried(&way);
            let (near, long) = (bounds.distance([0.0; 3]), bounds.longest());
            let far = (0..3).map(|k| bounds.lo[k].abs().max(bounds.hi[k].abs()).powi(2)).sum::<f32>().sqrt();
            if near > self.ring.reach || far < REACH - WITHIN || !(long > LEAST * near.max(REACH)) {
                continue;
            }
            let world = |v: f32, k: usize| f64::from(v) + f64::from(camera[k]);
            let stood = Stood {
                of,
                is: [0, room, 0],
                way: std::array::from_fn(|k| if k % 4 == 3 { world(way[k], k / 4) } else { f64::from(way[k]) }),
                lo: std::array::from_fn(|k| world(bounds.lo[k], k)),
            };
            places.push(Place { stood, bounds: b, rank: long / near.max(8.0) });
        }
        places.sort_by(|a, b| b.rank.total_cmp(&a.rank));
        places.truncate(MOST);
        let r = &mut self.ring;
        r.full = false;
        r.bad.retain(|_, at| round < *at + AGAIN);
        let mut each = Set::default();
        let mut todo = Vec::new();
        for p in &places {
            let of = p.stood.of;
            if !each.insert(of) {
                continue;
            }
            let Some(k) = self.known[of].as_ref() else { continue };
            // (One given back and told again under another name has its tree yet: by what the near tree knows it was made of.)
            if !r.by_of.contains_key(&of)
                && k.print != 0
                && let Some((&at, piece)) = r.pieces.iter_mut().find(|p| p.1.of.is_none() && p.1.print == k.print)
            {
                piece.of = Some(of);
                r.by_of.insert(of, at);
            }
            match r.by_of.get(&of).and_then(|at| r.pieces.get_mut(at)) {
                Some(piece) => {
                    piece.last = round;
                    if (piece.panes != k.panes && k.panes.is_some()) || large(&p.stood.way) > 1.5 * piece.scale {
                        todo.push(of);
                    }
                }
                None if !r.bad.contains_key(&of) => todo.push(of),
                None => {}
            }
        }
        todo.reverse();
        let old: Vec<u64> = r.pieces.iter().filter(|p| p.1.of.is_none() && p.1.last + KEPT < round).map(|p| *p.0).collect();
        old.into_iter().for_each(|at| r.drop(at));
        (r.places, r.todo) = (places, todo);
    }

    /// Its top level, where another is due.
    /// `at_once`: whatever is still to be made.
    fn ring_top(&mut self, camera: V, at_once: bool) {
        let round = self.round;
        let r = &self.ring;
        let has = |p: &&Place| r.by_of.get(&p.stood.of).and_then(|at| r.pieces.get(at)).is_some();
        let mut order: Vec<usize> = (0..r.places.len()).filter(|&i| has(&&r.places[i])).collect();
        order.sort_by_key(|&i| r.places[i].stood.of);
        // The colours, as the tree's own.
        let mut runs = colour::Runs::at(self.ring.at + TOP / 2, TOP / 2);
        if let Some(at) = PAINT.get() {
            let (day, mut looks) = (colour::day_now(at), colour::LOOKS / 4);
            for &i in &order {
                let of = self.ring.places[i].stood.of;
                let Some(Known { run: Some(run), shape, .. }) = self.known[of].as_mut() else { continue };
                if !runs.has(of) {
                    run.step(at, &mut self.kinds, shape, day, &mut looks);
                    runs.put(of, run.words());
                }
            }
        }
        let r = &mut self.ring;
        let now: Vec<Stood> = order
            .iter()
            .filter_map(|&i| {
                let s = &r.places[i].stood;
                let made = r.pieces.get(r.by_of.get(&s.of)?)?.made;
                Some(Stood { of: s.of, is: [made.0, s.is[1], runs.of(s.of)], way: s.way, lo: s.lo })
            })
            .collect();
        let same = stands_as(&mut r.top, &now);
        // (While more is made, not after each.)
        let waits = !at_once && !(r.todo.is_empty() && r.out == 0) && round < r.sent + LOOKS / 2 && r.limbo.is_empty();
        let painted = runs.words != r.painted;
        if waits || (same && !painted && r.limbo.is_empty() && off(camera, r.about) <= ANEW) {
            r.stale &= !same;
            return;
        }
        let (mut instances, mut triangles) = (Vec::with_capacity(now.len()), 0u32);
        for (s, &i) in now.iter().zip(&order) {
            let way: Way = std::array::from_fn(|k| (s.way[k] - if k % 4 == 3 { f64::from(camera[k / 4]) } else { 0.0 }) as f32);
            let Some(into) = tree::inverse(&way) else { continue };
            let b = r.places[i].bounds.carried(&way);
            // (Its corners were drawn to the middle of a cell.)
            instances.push(tree::Instance { bounds: b, into, root: s.is[0], room: s.is[1], run: s.is[2], mask: tree::EVERY, person: false, car: false });
            triangles = triangles.saturating_add(r.by_of.get(&s.of).and_then(|at| r.pieces.get(at)).map_or(0, |p| p.made.2));
        }
        let (mut words, mut root) = (Vec::new(), 0);
        if let Some(mut t) = aside(|| tree::top(&instances)) {
            root = t.placed(r.at);
            words = t.words;
        }
        debug_assert!(words.len() as u64 * 4 <= TOP / 2);
        let mut head = [0u32; 16];
        head[..tree::HEADER / 4].copy_from_slice(&tree::header(root, triangles, instances.len() as u32, camera, r.reach));
        (r.top, r.about, r.sent, r.stale) = (now, camera, round, false);
        r.named = r.by_of.values().copied().collect();
        let (at, runs_at) = (r.at, r.at + TOP / 2);
        r.painted = runs.words;
        let painted = std::mem::take(&mut r.painted);
        // (All in one chunk, as the tree's.)
        if self.open.as_ref().is_some_and(|o| CHUNK - o.1 < TOP as usize + 128) {
            self.send(None);
        }
        for (at, words) in [(at, &words[..]), (runs_at, &painted), (HEADER_AT, &head)] {
            if !words.is_empty() {
                self.put(at, as_bytes(words), true);
            }
        }
        let r = &mut self.ring;
        r.painted = painted;
        for range in std::mem::take(&mut r.limbo) {
            r.free.give(range);
        }
    }

    /// For the log, with the tree's own line.
    pub(super) fn say_ring(&mut self) {
        if self.ring.reach <= 0.0 {
            return;
        }
        let ((pieces, triangles, bytes, waiting), (built, ms)) = (self.ring.figures(), std::mem::take(&mut self.ring.built));
        tracing::info!(
            "software rays: the ring to {} m: {} instances of {pieces} structures, {triangles} triangles, {:.1} of {} MB; {built} made since the last line, {ms:.1} ms of our thread; {waiting} waiting, {} not readable{}",
            self.ring.reach,
            self.ring.top.len(),
            bytes as f32 / 1048576.0,
            BYTES >> 20,
            self.ring.bad.len(),
            if self.ring.full { ", no room for the rest" } else { "" },
        );
    }
}

/// How large a way makes a thing, along its longest axis.
fn large(way: &[f64; 12]) -> f32 {
    (0..3).map(|k| (0..3).map(|r| way[4 * r + k].powi(2)).sum::<f64>()).fold(0.0, f64::max).sqrt() as f32
}
/// Read and made coarse. `low`: below normal priority.
fn coarse(j: &Job, low: bool) -> Option<(u64, u32, tree::Words)> {
    let make = || {
        let read = match &j.held {
            Some(t) => t.clone(),
            None => Arc::new(j.shape.read().ok()?),
        };
        let panes = j.panes.as_deref().unwrap_or(&[]);
        let numbers = if numbered() { read.numbers(panes) } else { Vec::new() };
        let (t, numbers) = trim::drawn(read.without(panes), numbers, CELL / j.scale.max(1e-3));
        Some((read.print(), t.len() as u32, tree::structure_of(&t, &numbers, !plain("pairs"))?))
    };
    if low { aside(make) } else { make() }
}

#[cfg(test)]
impl Ring {
    /// What it holds, frees and names fits together: no byte twice, and nothing named that is not there.
    pub(super) fn is_sound(&self) {
        let taken: u64 = self.pieces.values().map(|p| p.made.1.1).chain(self.limbo.iter().map(|r| r.1)).sum();
        assert_eq!(taken + self.free.0.values().sum::<u64>(), BYTES - TOP);
        assert!(self.named.iter().all(|at| self.pieces.contains_key(at) || self.limbo.iter().any(|r| r.0 == *at)));
        assert!(self.by_of.iter().all(|(of, at)| self.pieces.get(at).is_some_and(|p| p.of == Some(*of))));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The most places have room, of boxes that part as badly as they can.
    #[test]
    fn the_most_places_have_room() {
        assert!(MOST as u64 * (64 + 128) <= TOP / 2);
        let all: Vec<tree::Instance> = (0..MOST)
            .map(|i| {
                let x = 1.5f32.powi(i as i32 % 60) + i as f32;
                tree::Instance { bounds: Box3 { lo: [x, 0.0, 0.0], hi: [x + 0.1, 1.0, 1.0] }, into: [0.0; 12], root: 0, room: 0, run: 0, mask: tree::EVERY, person: false, car: false }
            })
            .collect();
        assert!(tree::top(&all).is_some_and(|t| t.words.len() as u64 * 4 <= TOP / 2));
    }

    /// Not in a buffer that is too small for it, where nothing of the tree's changes for it; asked for in metres.
    #[test]
    fn there_is_one_where_it_fits() {
        let street = 4_456_448;
        for mb in 16..=33u64 {
            let end = (mb << 20) - KEPT_BYTES - street;
            let r = Ring::new(32.0, end);
            assert_eq!((r.bytes(), r.reach, r.free.0.len(), r.hands.is_none()), (0, 0.0, 0, true), "{mb} MB");
        }
        for (mb, street) in [(64u64, street), (48, 0)] {
            let end = (mb << 20) - KEPT_BYTES - street;
            let r = Ring::new(32.0, end);
            assert_eq!((r.bytes(), r.reach, r.at), (BYTES, 32.0, end - BYTES));
            assert!(r.at >= TOP_BYTES + NEAR && r.hands.as_ref().is_some_and(|h| h.many > 0));
        }
        assert_eq!([None, Some("0"), Some("1"), Some("48"), Some("500"), Some("x")].map(|v| reach_of(v, true)), [32.0, 0.0, 0.0, 48.0, 96.0, 32.0]);
        assert_eq!([None, Some("32")].map(|v| reach_of(v, false)), [0.0, 32.0]);
    }
}
