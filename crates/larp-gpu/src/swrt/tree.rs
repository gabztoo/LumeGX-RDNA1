//! The tree our own rays walk ([`super`], `swrt.hlsl`): built on the processor, two levels, four boxes a node.
//!
//! A word names a node: its place in units of 16 bytes above the low three bits, which are its kind (0 to 3: one to four
//! triangles; 4: two triangles that share an edge; 5: four boxes; 6: an instance); 0 names none (the header lies there). A node
//! of boxes is 64 bytes, a line of the card's memory ([`node_of`]): four words, the low corner of all four boxes, three steps, then each
//! box's low and high sides in those steps, a byte each; triangles are nine floats
//! each, one after the other; two with an edge in common are their four corners a, b, c, d, for (a, b, c) and (d, c, b);
//! where it is asked for (`LARP_SWRT_NUMBERS`), one word stands behind a leaf's corners (so at 36 bytes a triangle, 48 for two that
//! share an edge): a byte for each of its triangles, the lowest first, with its geometry's number in the title's build and one
//! more, 0 for one past 254;
//! an instance is the 3x4 way from the world into its structure, the structure's word and the instance's number. Without a structure (0)
//! it is a thing that is not built yet: the low corner of its box in the way's first row, the high one in its second.

/// The unit a word counts in.
pub(crate) const UNIT: u32 = 16;
const PAIR: u32 = 4;
const BOXES: u32 = 5;
const INSTANCE: u32 = 6;
/// A node of boxes, in words.
const NODE: usize = 16;
/// The most triangles of a leaf.
const LEAF: usize = 4;
/// Bins of a split along an axis, and the depth from which a split is by halves, whatever the areas (it bounds the walk's
/// stack).
const BINS: usize = 16;
const DEEP: u32 = 24;
/// Both sides of a split with so many items are built beside each other.
const APART: usize = 6000;

pub(crate) type V = [f32; 3];
pub(crate) type Triangle = [V; 3];
/// A 3x4 way, row by row.
pub(crate) type Way = [f32; 12];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Box3 {
    pub(crate) lo: V,
    pub(crate) hi: V,
}

impl Box3 {
    pub(crate) const NONE: Box3 = Box3 { lo: [f32::INFINITY; 3], hi: [f32::NEG_INFINITY; 3] };

    pub(crate) fn add(&mut self, p: V) {
        for k in 0..3 {
            // (Written out, which is one instruction each; what is no number is passed by, as by `min` and `max`.)
            self.lo[k] = if p[k] < self.lo[k] { p[k] } else { self.lo[k] };
            self.hi[k] = if p[k] > self.hi[k] { p[k] } else { self.hi[k] };
        }
    }
    fn join(&mut self, b: &Box3) {
        for k in 0..3 {
            self.lo[k] = if b.lo[k] < self.lo[k] { b.lo[k] } else { self.lo[k] };
            self.hi[k] = if b.hi[k] > self.hi[k] { b.hi[k] } else { self.hi[k] };
        }
    }
    fn area(&self) -> f32 {
        let d: V = std::array::from_fn(|k| (self.hi[k] - self.lo[k]).max(0.0));
        d[0] * d[1] + d[1] * d[2] + d[2] * d[0]
    }
    fn mid(&self, axis: usize) -> f32 {
        0.5 * (self.lo[axis] + self.hi[axis])
    }
    /// The box about this one carried by `way`.
    pub(crate) fn carried(&self, way: &Way) -> Box3 {
        let mut out = Box3::NONE;
        for c in 0..8 {
            out.add(carried(way, std::array::from_fn(|k| if c >> k & 1 == 0 { self.lo[k] } else { self.hi[k] })));
        }
        out
    }
    /// How far `p` is from it (0 inside).
    pub(crate) fn distance(&self, p: V) -> f32 {
        (0..3).map(|k| (self.lo[k] - p[k]).max(p[k] - self.hi[k]).max(0.0).powi(2)).sum::<f32>().sqrt()
    }
    /// Its longest side.
    pub(crate) fn longest(&self) -> f32 {
        (0..3).map(|k| self.hi[k] - self.lo[k]).fold(0.0, f32::max)
    }
}

pub(crate) fn carried(m: &Way, p: V) -> V {
    std::array::from_fn(|r| m[4 * r] * p[0] + m[4 * r + 1] * p[1] + m[4 * r + 2] * p[2] + m[4 * r + 3])
}

/// The way back; `None` where there is none.
pub(crate) fn inverse(m: &Way) -> Option<Way> {
    let m = m.map(f64::from);
    let c = |a: usize, b: usize, r: usize, s: usize| m[4 * r + a] * m[4 * s + b] - m[4 * r + b] * m[4 * s + a];
    let det = m[0] * c(1, 2, 1, 2) - m[1] * c(0, 2, 1, 2) + m[2] * c(0, 1, 1, 2);
    if !det.is_finite() || det.abs() < 1e-18 {
        return None;
    }
    let i = [
        [c(1, 2, 1, 2), -c(1, 2, 0, 2), c(1, 2, 0, 1)],
        [-c(0, 2, 1, 2), c(0, 2, 0, 2), -c(0, 2, 0, 1)],
        [c(0, 1, 1, 2), -c(0, 1, 0, 2), c(0, 1, 0, 1)],
    ]
    .map(|r| r.map(|v| v / det));
    let out: [f64; 12] = std::array::from_fn(|k| {
        let r = i[k / 4];
        if k % 4 < 3 { r[k % 4] } else { -(r[0] * m[3] + r[1] * m[7] + r[2] * m[11]) }
    });
    let out = out.map(|v| v as f32);
    out.iter().all(|v| v.is_finite()).then_some(out)
}

/// A node of the two-way tree: its box, and either its children or its run of the order.
struct Two {
    b: Box3,
    /// The children, or the run's start and length.
    a: u32,
    n: u32,
    leaf: bool,
}

struct Split<'a> {
    boxes: &'a [Box3],
    nodes: Vec<Two>,
    most: usize,
}

impl Split<'_> {
    /// The tree over `order` (items by number), which starts at `first` of the whole order.
    fn over(&mut self, order: &mut [u32], first: u32, depth: u32) -> u32 {
        let me = self.nodes.len() as u32;
        let mut b = Box3::NONE;
        let mut mids = Box3::NONE;
        for &i in order.iter() {
            let x = &self.boxes[i as usize];
            b.join(x);
            mids.add(std::array::from_fn(|k| x.mid(k)));
        }
        self.nodes.push(Two { b, a: first, n: order.len() as u32, leaf: true });
        if order.len() <= 1 {
            return me;
        }
        let bin = |x: &Box3, axis: usize| {
            let wide = mids.hi[axis] - mids.lo[axis];
            (((x.mid(axis) - mids.lo[axis]) / wide * BINS as f32) as usize).min(BINS - 1)
        };
        // The cheapest of the bins' borders: the areas by what they hold.
        let mut best: Option<(f32, usize, usize)> = None;
        if depth < DEEP {
            // (All three axes in one run over the items, which lie all over the memory. The bins that hold anything, a bit each: most nodes
            // have few items, and a border after an empty bin is the one before it.)
            let wide: [bool; 3] = std::array::from_fn(|k| mids.hi[k] > mids.lo[k]);
            let mut all_held = [[(Box3::NONE, 0u32); BINS]; 3];
            let mut all_used = [0u32; 3];
            for &i in order.iter() {
                let x = &self.boxes[i as usize];
                for axis in 0..3 {
                    if wide[axis] {
                        let k = bin(x, axis);
                        all_used[axis] |= 1 << k;
                        let h = &mut all_held[axis][k];
                        h.0.join(x);
                        h.1 += 1;
                    }
                }
            }
            for axis in (0..3).filter(|&k| wide[k]) {
                let (held, used) = (&all_held[axis], all_used[axis]);
                let mut right = [(0.0f32, 0u32); BINS];
                let (mut all, mut n) = (Box3::NONE, 0);
                let mut rest = used & (used - 1);
                while rest != 0 {
                    let k = rest.ilog2() as usize;
                    rest ^= 1 << k;
                    all.join(&held[k].0);
                    n += held[k].1;
                    right[k] = (all.area(), n);
                }
                (all, n) = (Box3::NONE, 0);
                rest = used;
                while rest & (rest - 1) != 0 {
                    let k = rest.trailing_zeros() as usize;
                    rest &= rest - 1;
                    all.join(&held[k].0);
                    n += held[k].1;
                    let next = right[rest.trailing_zeros() as usize];
                    let cost = all.area() * n as f32 + next.0 * next.1 as f32;
                    if best.is_none_or(|x| cost < x.0) {
                        best = Some((cost, axis, k));
                    }
                }
            }
        }
        // Few triangles close together stay one leaf: a node of boxes costs about as much as one of them.
        if order.len() <= self.most && best.is_none_or(|x| x.0 + b.area() >= b.area() * order.len() as f32) {
            return me;
        }
        let mut at = 0;
        if let Some((_, axis, border)) = best {
            for i in 0..order.len() {
                if bin(&self.boxes[order[i] as usize], axis) <= border {
                    order.swap(i, at);
                    at += 1;
                }
            }
        }
        if at == 0 || at == order.len() {
            // All in one place, or too deep: by halves of the longest side.
            at = order.len() / 2;
            let axis = (0..3).max_by(|&a, &c| (mids.hi[a] - mids.lo[a]).total_cmp(&(mids.hi[c] - mids.lo[c]))).unwrap_or(0);
            let boxes = self.boxes;
            order.select_nth_unstable_by(at, |&a, &c| boxes[a as usize].mid(axis).total_cmp(&boxes[c as usize].mid(axis)));
        }
        let (l, r) = order.split_at_mut(at);
        let (left, right) = if l.len().min(r.len()) >= APART && depth < 4 {
            // A large part goes to a thread of its own; the nodes then lie as if one had come after the other.
            let (boxes, most, second) = (self.boxes, self.most, first + at as u32);
            let part = |order: &mut [u32], first: u32| {
                let mut s = Split { boxes, nodes: Vec::with_capacity(order.len()), most };
                s.over(order, first, depth + 1);
                s.nodes
            };
            let (l, r) = std::thread::scope(|s| {
                let other = s.spawn(|| part(l, first));
                let r = part(r, second);
                (other.join().unwrap_or_else(|e| std::panic::resume_unwind(e)), r)
            });
            let mut put = |part: Vec<Two>| {
                let from = self.nodes.len() as u32;
                self.nodes.extend(part.into_iter().map(|t| if t.leaf { t } else { Two { a: t.a + from, n: t.n + from, ..t } }));
                from
            };
            (put(l), put(r))
        } else {
            (self.over(l, first, depth + 1), self.over(r, first + at as u32, depth + 1))
        };
        let node = &mut self.nodes[me as usize];
        (node.a, node.n, node.leaf) = (left, right, false);
        me
    }
}

/// A tree's bytes as words, their places counted from its own start; [`Words::placed`] makes them a place's.
pub(crate) struct Words {
    pub(crate) words: Vec<u32>,
    /// The words that name nodes of the tree itself.
    links: Vec<u32>,
    pub(crate) root: u32,
    pub(crate) bounds: Box3,
}

impl Words {
    /// The same for a tree that lies at byte `at` (on 16 bytes): the root's word.
    pub(crate) fn placed(&mut self, at: u64) -> u32 {
        let by = ((at / u64::from(UNIT)) as u32) << 3;
        for &l in &self.links {
            self.words[l as usize] += by;
        }
        self.root += by;
        self.root
    }
    /// The same behind a node of its own that holds this tree and `other`, whose places are where they lie: the words
    /// from `at` on, and that node's.
    pub(crate) fn beside(&mut self, other: Option<(u32, Box3)>, at: u64) -> (Vec<u32>, u32) {
        let mine = self.placed(at + NODE as u64 * 4);
        let mut out = node_of(&std::iter::once((mine, self.bounds)).chain(other).collect::<Vec<_>>()).to_vec();
        out.append(&mut self.words);
        (out, ((at / u64::from(UNIT)) as u32) << 3 | BOXES)
    }
}

/// A node of up to four boxes and their words: the words, the low corner of them all, the exponents of its three steps (a byte each, as a
/// float has them), then six words of a byte for each box: its low sides along x, y and z, its high ones. A box is never smaller than what it
/// holds, and a hair wider, as the walk's sums round; one that is not there is turned about, which no ray enters.
fn node_of(kids: &[(u32, Box3)]) -> [u32; NODE] {
    let wide = |b: &Box3| -> Box3 {
        let pad = |c: usize| 2e-6 * b.lo[c].abs().max(b.hi[c].abs()) + 1e-6;
        Box3 { lo: std::array::from_fn(|c| b.lo[c] - pad(c)), hi: std::array::from_fn(|c| b.hi[c] + pad(c)) }
    };
    let boxes: Vec<Box3> = kids.iter().map(|k| wide(&k.1)).collect();
    let mut all = Box3::NONE;
    boxes.iter().for_each(|b| all.join(b));
    let mut out = [0u32; NODE];
    for c in 0..3 {
        // (The least power of two of which 254 reach across: the last one is for the rounding.)
        let mut power = ((((all.hi[c] - all.lo[c]) / 254.0).max(1e-30).to_bits() >> 23) + 1).min(254);
        let mut step = f32::from_bits(power << 23);
        if (all.hi[c] - all.lo[c]) / (step * 0.5) <= 254.0 {
            power -= 1;
            step *= 0.5;
        }
        out[4 + c] = all.lo[c].to_bits();
        out[7] |= power << (8 * c);
        for k in 0..4 {
            let [lo, hi] = boxes.get(k).map_or([255, 0], |b| {
                let mut lo = ((b.lo[c] - all.lo[c]) / step).floor().clamp(0.0, 255.0);
                let mut hi = ((b.hi[c] - all.lo[c]) / step).ceil().clamp(0.0, 255.0);
                while lo > 0.0 && all.lo[c] + lo * step > b.lo[c] {
                    lo -= 1.0;
                }
                while hi < 255.0 && all.lo[c] + hi * step < b.hi[c] {
                    hi += 1.0;
                }
                [lo as u32, hi as u32]
            });
            out[8 + c] |= lo << (8 * k);
            out[11 + c] |= hi << (8 * k);
        }
    }
    for (w, k) in out.iter_mut().zip(kids) {
        *w = k.0;
    }
    out
}

/// Folds the two-way tree to four boxes a node; `leaf(out, first, n)` writes a run of the order and gives its word. The
/// root is always a node of boxes.
fn folded(nodes: &[Two], leaf: &mut dyn FnMut(&mut Vec<u32>, u32, u32) -> u32) -> (Vec<u32>, Vec<u32>, u32) {
    fn node(nodes: &[Two], me: u32, out: &mut Vec<u32>, links: &mut Vec<u32>, leaf: &mut dyn FnMut(&mut Vec<u32>, u32, u32) -> u32) -> u32 {
        let two = &nodes[me as usize];
        let mut kids: Vec<u32> = if two.leaf { vec![me] } else { vec![two.a, two.n] };
        while kids.len() < 4 {
            // The widest child that has children gives its place to them.
            let widest = (0..kids.len())
                .filter(|&k| !nodes[kids[k] as usize].leaf)
                .max_by(|&a, &c| nodes[kids[a] as usize].b.area().total_cmp(&nodes[kids[c] as usize].b.area()));
            let Some(k) = widest else { break };
            let x = &nodes[kids[k] as usize];
            kids[k] = x.a;
            kids.push(x.n);
        }
        let at = out.len();
        out.resize(at + NODE, 0);
        let mut all = [(0, Box3::NONE); 4];
        for (k, &kid) in kids.iter().enumerate() {
            let x = &nodes[kid as usize];
            all[k] = (if x.leaf { leaf(out, x.a, x.n) } else { node(nodes, kid, out, links, leaf) }, x.b);
            links.push((at + k) as u32);
        }
        out[at..at + NODE].copy_from_slice(&node_of(&all[..kids.len()]));
        ((at / 4) as u32) << 3 | BOXES
    }
    let (mut out, mut links) = (Vec::new(), Vec::new());
    let root = node(nodes, 0, &mut out, &mut links, leaf);
    (out, links, root)
}

fn sorted(boxes: &[Box3], most: usize) -> (Vec<u32>, Vec<Two>) {
    let mut order: Vec<u32> = (0..boxes.len() as u32).collect();
    let mut s = Split { boxes, nodes: Vec::with_capacity(boxes.len()), most };
    s.over(&mut order, 0, 0);
    (order, s.nodes)
}

/// Two triangles with an edge in common that face the same way, as four corners: (a, b, c) and (d, c, b). (A sheet modelled once for each
/// side has, beside a front, its neighbour's front and back with the same edge: as (d, c, b) the back would be read as a front.)
fn pair(t: &Triangle, u: &Triangle) -> Option<[V; 4]> {
    (0..3).find_map(|k| {
        let (a, b, c) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
        (0..3).find(|&j| u[j] == c && u[(j + 1) % 3] == b).map(|j| [a, b, c, u[(j + 2) % 3]])
    })
}

/// The tree of a structure's triangles; `None` without any. `pairs`: two of a leaf that share an edge lie there as four corners.
#[cfg(test)]
pub(crate) fn structure(triangles: &[Triangle], pairs: bool) -> Option<Words> {
    structure_of(triangles, &[], pairs)
}
/// The same with the byte of each triangle's geometry behind the corners of its leaf, unless `of` is empty; two of a leaf then are
/// four corners only where they are of one geometry.
pub(crate) fn structure_of(triangles: &[Triangle], of: &[u8], pairs: bool) -> Option<Words> {
    debug_assert!(of.is_empty() || of.len() == triangles.len());
    if triangles.is_empty() {
        return None;
    }
    let boxes: Vec<Box3> = triangles
        .iter()
        .map(|t| {
            let mut b = Box3::NONE;
            t.iter().for_each(|&p| b.add(p));
            b
        })
        .collect();
    let (order, nodes) = sorted(&boxes, LEAF);
    let (words, links, root) = folded(&nodes, &mut |out, first, n| {
        let at = out.len();
        let run = &order[first as usize..(first + n) as usize];
        let number = |i: u32| u32::from(of.get(i as usize).copied().unwrap_or(0));
        let numbers = (!of.is_empty()).then(|| run.iter().rev().fold(0, |w, &i| w << 8 | number(i)));
        if let (true, &[i, k]) = (pairs, run)
            && number(i) == number(k)
            && let Some(four) = pair(&triangles[i as usize], &triangles[k as usize])
        {
            out.extend(four.iter().flatten().map(|v| v.to_bits()));
            out.extend(numbers);
            out.resize(out.len().next_multiple_of(4), 0);
            return ((at / 4) as u32) << 3 | PAIR;
        }
        for &i in run {
            out.extend(triangles[i as usize].iter().flatten().map(|v| v.to_bits()));
        }
        out.extend(numbers);
        out.resize(out.len().next_multiple_of(4), 0);
        ((at / 4) as u32) << 3 | (n - 1)
    });
    Some(Words { words, links, root, bounds: nodes[0].b })
}

/// An instance of the top level: its box in the world, the way from the world into its structure, the structure's word.
pub(crate) struct Instance {
    pub(crate) bounds: Box3,
    pub(crate) into: Way,
    pub(crate) root: u32,
    /// The room it stands in, as the title numbers them (`swrt_title.hlsli`).
    pub(crate) room: u32,
    /// Where the colours of its geometries begin in the tree's buffer, in bytes; 0: not known (`colour`).
    pub(crate) run: u32,
    /// Which rays meet it, as the title's instances say it: those whose own mask has a bit of it.
    pub(crate) mask: u8,
    /// A person or an animal ([`PERSON`]).
    pub(crate) person: bool,
    /// A vehicle ([`CAR`]).
    pub(crate) car: bool,
}
impl Instance {
    /// Its number with what a ray looks at before it goes in: which rays meet it, and whether it is somebody or a vehicle.
    fn number(&self, nth: u32) -> u32 {
        nth & ((1 << MASK_AT) - 1) | u32::from(self.mask) << MASK_AT | if self.person { PERSON } else { 0 } | if self.car { CAR } else { 0 }
    }
}
/// The bit of an instance's number that says so: a ray that starts on somebody, or in the air about them, leaves out such an instance
/// about its start, as the shape is not where their skin is.
pub(crate) const PERSON: u32 = 1 << 31;
/// The same of a vehicle: a ray that starts on something that moves does not meet its shape from behind right at its start (`tree_least` in
/// `swrt.hlsl`), as that is coarser here than what is seen.
pub(crate) const CAR: u32 = 1 << 30;

/// The bits of an instance's number that are its mask (`tree_mask` in `swrt.hlsl`), and the mask that every ray meets.
pub(crate) const MASK_AT: u32 = 22;
pub(crate) const EVERY: u8 = 0xFF;

/// The tree over `instances`; `None` without any.
pub(crate) fn top(instances: &[Instance]) -> Option<Words> {
    over(instances, &[])
}
/// The same over `instances` and trees that lie somewhere already, `there`: each by its root's word and its box.
pub(crate) fn over(instances: &[Instance], there: &[(u32, Box3)]) -> Option<Words> {
    if instances.is_empty() && there.is_empty() {
        return None;
    }
    let boxes: Vec<Box3> = instances.iter().map(|i| i.bounds).chain(there.iter().map(|t| t.1)).collect();
    let (order, nodes) = sorted(&boxes, 1);
    // (A word of theirs is no place in this one: it is put in once all others are known.)
    const THERE: u32 = 7;
    let (mut words, mut links, root) = folded(&nodes, &mut |out, first, _| {
        let at = out.len();
        let nth = order[first as usize];
        let Some(i) = instances.get(nth as usize) else { return (nth - instances.len() as u32) << 3 | THERE };
        let b = &i.bounds;
        let box_alone = [b.lo[0], b.lo[1], b.lo[2], 0.0, b.hi[0], b.hi[1], b.hi[2], 0.0, 0.0, 0.0, 0.0, 0.0];
        out.extend(if i.root == 0 { &box_alone } else { &i.into }.iter().map(|v| v.to_bits()));
        out.extend([i.root, i.number(nth), i.room, i.run]);
        ((at / 4) as u32) << 3 | INSTANCE
    });
    links.retain(|&l| {
        let w = &mut words[l as usize];
        let theirs = *w & 7 == THERE;
        if theirs {
            *w = there[(*w >> 3) as usize].0;
        }
        !theirs
    });
    Some(Words { words, links, root, bounds: nodes[0].b })
}

/// The tree over a few `instances` that lie as they came, each four beside each other in one node: for what is made anew in every frame (somebody's
/// parts), where sorting costs more than it saves. Its words are placed at byte `at`, its instances' words first.
pub(crate) fn as_they_lie(instances: &[Instance], at: u64) -> (Vec<u32>, u32, Box3) {
    let mut words = Vec::with_capacity(instances.len() * 24);
    let place = |words: &Vec<u32>, kind: u32| (((at + words.len() as u64 * 4) / u64::from(UNIT)) as u32) << 3 | kind;
    let mut row: Vec<(u32, Box3)> = Vec::with_capacity(instances.len());
    for (nth, i) in instances.iter().enumerate() {
        row.push((place(&words, INSTANCE), i.bounds));
        words.extend(i.into.iter().map(|v| v.to_bits()));
        words.extend([i.root, i.number(nth as u32), i.room, i.run]);
    }
    loop {
        row = row
            .chunks(4)
            .map(|four| {
                let me = place(&words, BOXES);
                words.extend(node_of(four));
                (me, four.iter().fold(Box3::NONE, |mut b, k| (b.join(&k.1), b).1))
            })
            .collect();
        if row.len() <= 1 {
            break;
        }
    }
    let (root, bounds) = row.first().copied().unwrap_or((0, Box3::NONE));
    (words, root, bounds)
}

/// The tree's first bytes, which the shader reads for itself: root, triangles, instances, how far about the camera nothing is
/// missing ([`WHOLE`]; here all of the reach), the camera the places are about, the reach.
pub(crate) const HEADER: usize = 32;
/// Which of its words says how far the tree is whole, in metres.
pub(crate) const WHOLE: usize = 3;
pub(crate) fn header(root: u32, triangles: u32, instances: u32, about: V, reach: f32) -> [u32; HEADER / 4] {
    [root, triangles, instances, reach.to_bits(), about[0].to_bits(), about[1].to_bits(), about[2].to_bits(), reach.to_bits()]
}

#[cfg(test)]
mod bins;
#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn dot(a: V, b: V) -> f32 {
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }
    /// The ray against a triangle (Moeller and Trumbore), in doubles.
    pub(crate) fn meets(o: V, d: V, t: &Triangle) -> Option<f32> {
        let s = |a: [f64; 3], b: [f64; 3]| -> [f64; 3] { std::array::from_fn(|k| a[k] - b[k]) };
        let x = |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
        let m = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let (o, d, t) = (o.map(f64::from), d.map(f64::from), t.map(|p| p.map(f64::from)));
        let (e, f) = (s(t[1], t[0]), s(t[2], t[0]));
        let p = x(d, f);
        let det = m(e, p);
        if det.abs() < 1e-14 {
            return None;
        }
        let r = s(o, t[0]);
        let u = m(r, p) / det;
        let q = x(r, e);
        let (v, at) = (m(d, q) / det, m(f, q) / det);
        (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && at >= 0.0).then_some(at as f32)
    }

    /// The boxes of the node at the start of `n`.
    pub(crate) fn boxes_of(n: &[u32]) -> [Box3; 4] {
        let at = |c: usize, q: u32| f32::from_bits(n[4 + c]) + q as f32 * f32::from_bits((n[7] >> (8 * c) & 255) << 23);
        std::array::from_fn(|k| Box3 { lo: std::array::from_fn(|c| at(c, n[8 + c] >> (8 * k) & 255)), hi: std::array::from_fn(|c| at(c, n[11 + c] >> (8 * k) & 255)) })
    }
    /// The node at `at` with box `k` as given.
    pub(crate) fn rebox(all: &mut [u32], at: usize, k: usize, b: Box3) {
        let boxes = boxes_of(&all[at..]);
        let kids: Vec<(u32, Box3)> = (0..4).filter(|&i| all[at + i] != 0).map(|i| (all[at + i], if i == k { b } else { boxes[i] })).collect();
        all[at..at + NODE].copy_from_slice(&node_of(&kids));
    }
    /// A tree as captures of before the 64-byte nodes have it, with its nodes as they are now, each in its old place.
    pub(crate) fn renewed(bytes: &[u8]) -> Vec<u8> {
        let mut words: Vec<u32> = bytes.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        // (The steps' word has a high byte of nothing; there stood a box's side.)
        if words[(words[0] >> 3) as usize * 4 + 7] >> 24 == 0 {
            return bytes.to_vec();
        }
        let mut done = std::collections::HashSet::new();
        let mut left = vec![words[0]];
        while let Some(w) = left.pop() {
            let at = (w >> 3) as usize * 4;
            match w & 7 {
                BOXES if done.insert(w) => {
                    let kids: Vec<(u32, Box3)> = (0..4)
                        .filter(|&k| words[at + k] != 0)
                        .map(|k| {
                            let v = |i: usize| f32::from_bits(words[at + 4 + 6 * k + i]);
                            (words[at + k], Box3 { lo: [v(0), v(1), v(2)], hi: [v(3), v(4), v(5)] })
                        })
                        .collect();
                    left.extend(kids.iter().map(|k| k.0));
                    words[at..at + NODE].copy_from_slice(&node_of(&kids));
                }
                INSTANCE => {
                    left.push(words[at + 12]);
                    words[at + 13] |= u32::from(EVERY) << MASK_AT;
                }
                _ => {}
            }
        }
        words.into_iter().flat_map(u32::to_le_bytes).collect()
    }
    /// A node's boxes hold what they are made of, and are little larger: at most a step of 254 on each side.
    #[test]
    fn a_nodes_boxes_hold_theirs() {
        let mut c = Chance(41);
        for n in 0..20_000 {
            let (far, wide) = ([0.0, 3.0, 300.0, 9000.0][n % 4], [1e-3, 0.3, 20.0, 900.0][n / 4 % 4]);
            let kids: Vec<(u32, Box3)> = (0..1 + n % 4)
                .map(|k| {
                    let lo: V = std::array::from_fn(|_| far + c.next(-wide, wide));
                    (8 * (k as u32 + 1), Box3 { lo, hi: std::array::from_fn(|i| if n % 7 == 0 { lo[i] } else { lo[i] + c.next(0.0, wide) }) })
                })
                .collect();
            let node = node_of(&kids);
            let got = boxes_of(&node);
            let mut all = Box3::NONE;
            kids.iter().for_each(|k| all.join(&k.1));
            for (k, (word, b)) in kids.iter().enumerate() {
                assert_eq!(node[k], *word);
                for i in 0..3 {
                    let slack = (all.hi[i] - all.lo[i]) / 127.0 + 1e-5 * far.max(wide) + 1e-5;
                    assert!(got[k].lo[i] < b.lo[i] + f32::MIN_POSITIVE && got[k].hi[i] >= b.hi[i], "{n}: {:?} holds {b:?}", got[k]);
                    assert!(b.lo[i] - got[k].lo[i] <= slack && got[k].hi[i] - b.hi[i] <= slack, "{n}: {:?} for {b:?}", got[k]);
                }
            }
            for (k, b) in got.iter().enumerate().skip(kids.len()) {
                assert!(node[k] == 0 && (0..3).all(|i| b.lo[i] > b.hi[i]));
            }
        }
    }

    /// The walk on the processor, over the tree's bytes: the nearest hit.
    pub(crate) fn walk(all: &[u32], root: u32, o: V, d: V, most: f32) -> Option<f32> {
        walk_as(all, root, o, d, most, 0xFF)
    }
    /// The same of a ray that meets only what has a bit of `mask`.
    pub(crate) fn walk_as(all: &[u32], root: u32, o: V, d: V, most: f32, mask: u32) -> Option<f32> {
        let f = |i: usize| f32::from_bits(all[i]);
        let mut best = most;
        let mut found = false;
        let mut left = vec![(root, o, d)];
        while let Some((w, o, d)) = left.pop() {
            let at = (w >> 3) as usize * 4;
            match w & 7 {
                BOXES => {
                    let boxes = boxes_of(&all[at..]);
                    for k in (0..4).filter(|&k| all[at + k] != 0) {
                        let (mut enter, mut leave) = (0.0f32, best);
                        for c in 0..3 {
                            let (a, b) = ((boxes[k].lo[c] - o[c]) / d[c], (boxes[k].hi[c] - o[c]) / d[c]);
                            enter = enter.max(a.min(b));
                            leave = leave.min(a.max(b));
                        }
                        if enter <= leave {
                            left.push((all[at + k], o, d));
                        }
                    }
                }
                INSTANCE => {
                    let m: Way = std::array::from_fn(|k| f(at + k));
                    let mut turn = m;
                    for k in [3, 7, 11] {
                        turn[k] = 0.0;
                    }
                    if all[at + 12] != 0 && all[at + 13] >> MASK_AT & mask != 0 {
                        left.push((all[at + 12], carried(&m, o), carried(&turn, d)));
                    }
                }
                n => {
                    for i in 0..=(if n == PAIR { 1 } else { n as usize }) {
                        // (The second of a pair: the same corners from the other end.)
                        let corner = |c: usize| if n == PAIR && i == 1 { 3 - c } else { 3 * i + c };
                        let t: Triangle = std::array::from_fn(|c| std::array::from_fn(|k| f(at + 3 * corner(c) + k)));
                        if let Some(x) = meets(o, d, &t).filter(|&x| x < best) {
                            best = x;
                            found = true;
                        }
                    }
                }
            }
        }
        found.then_some(best)
    }

    pub(crate) struct Chance(pub(crate) u64);
    impl Chance {
        pub(crate) fn next(&mut self, lo: f32, hi: f32) -> f32 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            lo + (hi - lo) * ((self.0 >> 40) as f32 / 16777216.0)
        }
        pub(crate) fn way(&mut self) -> V {
            loop {
                let v: V = std::array::from_fn(|_| self.next(-1.0, 1.0));
                let l = dot(v, v).sqrt();
                if l > 0.1 && l < 1.0 {
                    return v.map(|x| x / l);
                }
            }
        }
    }

    /// A room with things in it: structures (its shell, a few heaps of triangles) and where they stand.
    pub(crate) struct Room {
        pub(crate) all: Vec<u32>,
        pub(crate) root: u32,
        /// Every triangle in the world.
        pub(crate) world: Vec<Triangle>,
        pub(crate) instances: usize,
    }

    pub(crate) fn room(seed: u64) -> Room {
        let mut c = Chance(seed);
        let mut shell = Vec::new();
        let (h, cells) = ([4.0f32, 5.0, 1.5], 12);
        for axis in 0..3 {
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            for side in [-1.0f32, 1.0] {
                for i in 0..cells {
                    for j in 0..cells {
                        let p = |a: i32, b: i32| {
                            let mut p = [0.0; 3];
                            p[axis] = side * h[axis];
                            p[u] = h[u] * (2.0 * a as f32 / cells as f32 - 1.0);
                            p[v] = h[v] * (2.0 * b as f32 / cells as f32 - 1.0);
                            p
                        };
                        shell.push([p(i, j), p(i + 1, j), p(i + 1, j + 1)]);
                        shell.push([p(i, j), p(i + 1, j + 1), p(i, j + 1)]);
                    }
                }
            }
        }
        let mut structures = vec![shell];
        for _ in 0..5 {
            let heap = (0..600)
                .map(|_| {
                    let at: V = std::array::from_fn(|_| c.next(-0.6, 0.6));
                    std::array::from_fn(|_| std::array::from_fn(|k| at[k] + c.next(-0.08, 0.08)))
                })
                .collect();
            structures.push(heap);
        }
        // The top level's place first, as in play.
        let mut all = vec![0u32; super::super::TOP_BYTES as usize / 4];
        let mut made = Vec::new();
        for s in &structures {
            let mut w = structure(s, true).expect("a tree");
            let root = w.placed(all.len() as u64 * 4);
            made.push((root, w.bounds));
            all.extend(w.words);
            all.resize(all.len().next_multiple_of(64), 0);
        }
        let mut world = Vec::new();
        let mut instances = Vec::new();
        for i in 0..40 {
            let s = if i == 0 { 0 } else { 1 + i % 5 };
            let (sin, cos) = if i == 0 { (0.0, 1.0) } else { c.next(0.0, 6.28).sin_cos() };
            let big = if i == 0 { 1.0 } else { c.next(0.5, 1.5) };
            let to = if i == 0 { [0.0; 3] } else { [c.next(-3.0, 3.0), c.next(-4.0, 4.0), c.next(-1.2, 0.8)] };
            let way: Way = [cos * big, -sin * big, 0.0, to[0], sin * big, cos * big, 0.0, to[1], 0.0, 0.0, big, to[2]];
            world.extend(structures[s].iter().map(|t| t.map(|p| carried(&way, p))));
            instances.push(Instance { bounds: made[s].1.carried(&way), into: inverse(&way).expect("a way back"), root: made[s].0, room: 100 + i as u32, run: 0, mask: EVERY, person: i % 2 == 1, car: false });
        }
        let mut t = top(&instances).expect("a top level");
        let root = t.placed(super::super::TOP_AT);
        all[super::super::TOP_AT as usize / 4..][..t.words.len()].copy_from_slice(&t.words);
        Room { all, root, world, instances: instances.len() }
    }

    #[test]
    fn a_way_and_its_way_back_are_one() {
        let m: Way = [0.0, -2.0, 0.0, 10.0, 2.0, 0.0, 0.0, -3.0, 0.0, 0.0, 2.0, 7.0];
        let i = inverse(&m).expect("a way back");
        let p = [1.0, 2.0, 3.0];
        let q = carried(&i, carried(&m, p));
        assert!((0..3).all(|k| (p[k] - q[k]).abs() < 1e-5), "{q:?}");
        assert!(inverse(&[0.0; 12]).is_none());
    }

    /// The tree finds what every triangle asked one by one gives.
    #[test]
    fn the_tree_finds_the_nearest_triangle() {
        let r = room(7);
        let mut c = Chance(99);
        let mut hits = 0;
        for _ in 0..1500 {
            let o = [c.next(-3.5, 3.5), c.next(-4.5, 4.5), c.next(-1.3, 1.3)];
            let d = c.way();
            let every = r.world.iter().filter_map(|t| meets(o, d, t)).fold(f32::INFINITY, f32::min);
            let tree = walk(&r.all, r.root, o, d, 1e9).unwrap_or(f32::INFINITY);
            assert!((every - tree).abs() < 1e-3 || every == tree, "{every} {tree} from {o:?} along {d:?}");
            hits += u32::from(tree.is_finite());
        }
        assert!(hits > 1490, "{hits}");
    }

    /// Many triangles in one place make a tree all the same, no deeper than the walk's stack.
    #[test]
    fn triangles_in_one_place_are_split_by_halves() {
        let t = vec![[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]; 3000];
        let w = structure(&t, true).expect("a tree");
        assert!(walk(&w.words, w.root, [1.0, 1.0, 1.0], [-0.577, -0.577, -0.577], 1e9).is_some());
        assert!(structure(&[], true).is_none() && top(&[]).is_none());
    }

    /// Every leaf says of which geometry its triangles are, two of different ones are no pair, and the walk is the same.
    #[test]
    fn a_leaf_names_the_geometries_of_its_triangles() {
        let mut c = Chance(5);
        let t: Vec<Triangle> = (0..500)
            .flat_map(|_| {
                let [a, b, d] = [(); 3].map(|()| [c.next(-5.0, 5.0), c.next(-5.0, 5.0), c.next(-5.0, 5.0)]);
                [[a, b, d], [b, a, [d[0] + 0.5, d[1], d[2]]]]
            })
            .collect();
        let of: Vec<u8> = (0..t.len()).map(|i| (i / 3 % 256) as u8).collect();
        let (w, bare) = (structure_of(&t, &of, true).expect("a tree"), structure(&t, true).expect("a tree"));
        let mut met = vec![0; t.len()];
        let mut pairs = 0;
        let mut left = vec![w.root];
        while let Some(n) = left.pop() {
            let (at, kind) = ((n >> 3) as usize * 4, n & 7);
            if kind == BOXES {
                left.extend(w.words[at..at + 4].iter().filter(|&&k| k != 0));
                continue;
            }
            let (many, behind) = if kind == PAIR { (2, 12) } else { (kind as usize + 1, 9 * (kind as usize + 1)) };
            pairs += usize::from(kind == PAIR);
            for i in 0..many {
                let corner = |k: usize| if kind == PAIR && i == 1 { 3 - k } else { 3 * i + k };
                let mut p: Triangle = std::array::from_fn(|k| std::array::from_fn(|x| f32::from_bits(w.words[at + 3 * corner(k) + x])));
                p.sort_by(|a, b| a.partial_cmp(b).expect("numbers"));
                let same = |u: &Triangle| {
                    let mut u = *u;
                    u.sort_by(|a, b| a.partial_cmp(b).expect("numbers"));
                    u == p
                };
                let k = t.iter().position(same).expect("one of them");
                met[k] += 1;
                assert_eq!(w.words[at + behind] >> (8 * i) & 0xFF, u32::from(of[k]));
            }
        }
        assert!(met.iter().all(|&n| n == 1) && pairs > 50, "{pairs}");
        for _ in 0..300 {
            let (o, d) = (c.way(), c.way());
            assert_eq!(walk(&w.words, w.root, o, d, 1e9), walk(&bare.words, bare.root, o, d, 1e9));
        }
    }

    /// Two triangles of a leaf with an edge in common that face the same way take 48 bytes, not 80, and are met as before, whichever corner
    /// is the first; one that faces the other way stays by itself.
    #[test]
    fn two_triangles_with_an_edge_in_common_are_four_corners() {
        let (a, b, c, d) = ([0.0f32; 3], [1.0, 0.0, 0.1], [0.0, 1.0, 0.2], [1.0, 1.0, 0.0]);
        let mut r = Chance(3);
        for (t, u, bytes) in [([a, b, c], [d, c, b], 48), ([b, c, a], [c, b, d], 48), ([c, b, a], [b, c, d], 48), ([a, b, c], [a, c, b], 48), ([a, b, c], [c, d, b], 80)] {
            let (four, plain) = (structure(&[t, u], true).expect("a tree"), structure(&[t, u], false).expect("a tree"));
            assert_eq!(four.words.len() * 4, NODE * 4 + bytes, "a node, and four corners or six");
            assert_eq!(plain.words.len() * 4, NODE * 4 + 80);
            for _ in 0..500 {
                let o = [r.next(-0.5, 1.5), r.next(-0.5, 1.5), r.next(1.0, 2.0)];
                let way = [r.next(-0.3, 0.3), r.next(-0.3, 0.3), -1.0];
                let (p, q) = (walk(&four.words, four.root, o, way, 1e9), walk(&plain.words, plain.root, o, way, 1e9));
                assert!(p == q || p.zip(q).is_some_and(|(p, q)| (p - q).abs() < 1e-5), "{p:?} {q:?}");
            }
        }
        assert!(pair(&[a, b, c], &[d, c, [2.0; 3]]).is_none(), "one corner in common");
        assert!(pair(&[a, b, c], &[b, c, d]).is_none() && pair(&[a, b, c], &[a, b, c]).is_none(), "one faces the other way, or is the same again");
    }

    /// A sheet modelled once for each side: every triangle stands in the tree facing the way it did, however they lie in the leaves.
    #[test]
    fn a_sheet_of_two_sides_keeps_both() {
        let p = |i: u32, k: u32| -> V { [i as f32 * 0.5, k as f32 * 0.5, ((i * 7 + k * 3) % 5) as f32 * 0.01] };
        let mut t: Vec<Triangle> = Vec::new();
        let mut other = 0;
        for (i, k) in (0..12).flat_map(|i| (0..12).map(move |k| (i, k))) {
            for [a, b, c] in [[p(i, k), p(i + 1, k), p(i, k + 1)], [p(i + 1, k + 1), p(i, k + 1), p(i + 1, k)]] {
                t.extend([[a, b, c], [c, b, a]]);
            }
            let n = t.len() - 4;
            // (A front with its neighbour's front, and with its neighbour's back.)
            assert!(pair(&t[n], &t[n + 2]).is_some() && pair(&t[n + 1], &t[n + 3]).is_some());
            other += usize::from(pair(&t[n], &t[n + 3]).is_none()) + usize::from(pair(&t[n + 1], &t[n + 2]).is_none());
        }
        assert_eq!(other, 288);
        // (The same triangle whichever of its corners is the first.)
        let turned = |t: Triangle| -> [[u32; 3]; 3] { (0..3).map(|k| [t[k], t[(k + 1) % 3], t[(k + 2) % 3]].map(|p| p.map(f32::to_bits))).min().expect("three") };
        let w = structure(&t, true).expect("a tree");
        let (mut stands, mut pairs, mut left) = (Vec::new(), 0, vec![w.root]);
        while let Some(n) = left.pop() {
            let (at, kind) = ((n >> 3) as usize * 4, n & 7);
            if kind == BOXES {
                left.extend(w.words[at..at + 4].iter().filter(|&&k| k != 0));
                continue;
            }
            pairs += usize::from(kind == PAIR);
            for i in 0..=(if kind == PAIR { 1 } else { kind as usize }) {
                let corner = |k: usize| if kind == PAIR && i == 1 { 3 - k } else { 3 * i + k };
                stands.push(turned(std::array::from_fn(|k| std::array::from_fn(|x| f32::from_bits(w.words[at + 3 * corner(k) + x])))));
            }
        }
        let mut was: Vec<_> = t.iter().map(|&t| turned(t)).collect();
        (stands.sort_unstable(), was.sort_unstable());
        assert!(stands == was, "{pairs} pairs of {} triangles", t.len());
    }
}
