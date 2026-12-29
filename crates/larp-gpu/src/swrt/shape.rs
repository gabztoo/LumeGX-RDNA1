//! What the title's structures are made of: the build inputs of its records, and their triangles read on the processor
//! ([`super`]). The formats are those `crate::rt` gives the host's builder; here they are decoded in place.

use super::tree::{Box3, Triangle, Way, carried};
use crate::pieces::{Reader, Source};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};

/// Bytes the title named: a streamed buffer's (its system copy, asked again after the read whether it is still that
/// buffer's), or plain title memory.
enum Bytes {
    Piece(Source),
    Plain(u64),
}

impl Bytes {
    /// `latest`: the streamed buffer made last when the title named it ([`Raw::latest`]); one made since is another's.
    fn at(at: u64, latest: u64) -> Option<Bytes> {
        if crate::pieces::holds(at, 1) {
            // (One the card has written is no copy of what stands on the card: skinned.)
            crate::pieces::source(at, Reader::Header, true).filter(|s| s.by(latest)).map(Bytes::Piece)
        } else {
            (at != 0).then_some(Bytes::Plain(at))
        }
    }
    fn read(&self, len: usize) -> Option<Vec<u8>> {
        let mut b = vec![0u8; len];
        let whole = match self {
            Bytes::Piece(s) => s.read(&mut b),
            Bytes::Plain(at) => crate::host::read_title(*at as *const u8, &mut b),
        };
        whole.then_some(b)
    }
}

/// A record of the title's at `at`.
pub(super) fn read<T: Copy + Default>(at: u64) -> Option<T> {
    let mut v = [T::default()];
    read_all(at, &mut v).then(|| v[0])
}
/// Records of the title's from `at` on: read in place, with no lock and no call into the system. (On the title's thread hundreds
/// are read in a frame, and whoever held a lock of the usual way's could keep it waiting.) The usual way where that fails.
pub(super) fn read_all<T: Copy>(at: u64, into: &mut [T]) -> bool {
    if at < 0x1_0000 {
        return false;
    }
    // SAFETY: plain data of that many bytes.
    let bytes = unsafe { std::slice::from_raw_parts_mut(into.as_mut_ptr().cast::<u8>(), size_of_val(into)) };
    crate::safecopy::copy_known(at as *const u8, bytes.as_mut_ptr(), bytes.len()) || crate::host::read_into(at as *const u8, bytes)
}

/// The most geometries, vertices and triangles taken of one structure.
const GEOMETRIES: u32 = 1024;
const VERTICES: u32 = 1 << 20;
pub(super) const TRIANGLES: u32 = 300_000;
/// The most bytes read for the vertices, or the indices, of one geometry: a record that asks for more is no real one.
const BYTES: u64 = 64 << 20;
/// Bytes of vertex format 16's header, before its vertices.
const HEADER: u64 = 32;

/// Geometries left out of structures, by why: the vertex format, a size or index format, memory that is none of the streamed
/// buffers' or was written by the card.
pub(super) static DROPPED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Bytes a geometry has in the array a record of the title's names at [`ENTRIES`] of it (0x144EE02D0).
const ENTRY: u64 = 72;
pub(super) const ENTRIES: u64 = 88;
/// Where the header of quantised positions stands in a model's vertex buffer.
const HEADER_AT: u64 = 96;

/// The positions of a geometry's model, as the title's skinning finds them (0x1416EF290).
struct Model {
    at: u64,
    /// Where they begin in their buffer.
    first: u64,
    stride: u32,
    vertices: u32,
}
impl Model {
    fn read(entries: u64, i: u64) -> Option<Model> {
        let buffer = read::<u64>(entries + ENTRY * i)?;
        let (from, layout) = (read::<u64>(buffer.checked_add(24)?)?, read::<u64>(buffer + 64)?);
        let first = u64::from(read::<u32>(layout)?);
        let stride = match read::<u8>(layout.checked_add(208)?)? {
            0 => read::<u32>(buffer + 12)? & 0xFFF,
            s => u32::from(s),
        };
        let vertices = read::<u32>(layout + 312)? >> 10;
        (from != 0).then_some(Model { at: from.checked_add(first)?, first, stride, vertices })
    }
}
/// Where a geometry's vertices name their bones, as the title's record of it says (0x1416EF290): what [`Skin`] is made of.
#[derive(Clone, Copy)]
struct Bones {
    pose: usize,
    rigid: bool,
    buffer: u64,
    bones: [u32; 2],
    weights: [u32; 2],
    more: Option<[[u32; 2]; 2]>,
}
impl Bones {
    fn read(entries: u64, i: u64, pose: usize) -> Option<Bones> {
        let [buffer, skin] = read::<[u64; 2]>(entries + ENTRY * i)?;
        let (from, layout) = (read::<u64>(buffer.checked_add(24)?)?, read::<u64>(buffer + 64)?);
        // (By the flags of what stands at +8: one bone a vertex, or one for them all.)
        let [what, flags] = if skin == 0 { [0; 2] } else { read::<[u64; 2]>(skin)? };
        let one = if flags >> 63 != 0 { read::<u32>(read::<u64>(what.checked_add(24)?)?)? } else { 0 };
        let place = |at: u64, apart: u64| -> Option<[u32; 2]> { Some([read::<u32>(layout + at)?, u32::from(read::<u8>(layout + apart)?)]) };
        let bones = if one & 1 << 29 != 0 { [one >> 17 & 0xFFF, 0] } else { place(80, 228)? };
        let eight = read::<u8>(layout + 281)? != 0 && read::<u8>(layout + 277)? != 0;
        let more = if eight { Some([place(84, 229)?, place(68, 225)?]) } else { None };
        (from != 0).then_some(Bones { pose, rigid: flags >> 39 & 1 != 0, buffer: from, bones, weights: place(64, 224)?, more })
    }
    fn skin(&self, latest: u64) -> Option<Skin> {
        let at = |place: u32| Bytes::at(self.buffer + u64::from(place), latest);
        let [bones, apart] = self.bones;
        // (Weighted without weights: the title has them all 0. Left at rest.)
        if !self.rigid && (apart == 0 || self.weights[1] == 0) {
            return None;
        }
        let numbers = if apart == 0 { None } else { Some(at(bones)?) };
        let weights = if self.rigid { None } else { Some(at(self.weights[0])?) };
        let more = match self.more.filter(|m| !self.rigid && m[0][1] != 0 && m[1][1] != 0) {
            Some([b, w]) => Some([(at(b[0])?, b[1]), (at(w[0])?, w[1])]),
            None => None,
        };
        Some(Skin { pose: self.pose, rigid: self.rigid, bones: (numbers, bones, apart), weights, apart: self.weights[1], more, used: OnceLock::new() })
    }
}
/// What tells a model from another at the same place: the vertex buffer of its first geometry, and where that lies.
pub(super) fn model(entries: u64) -> [u64; 2] {
    let buffer = read::<u64>(entries).unwrap_or(0);
    [buffer, buffer.checked_add(24).and_then(read::<u64>).unwrap_or(0)]
}

/// Vertices looked at for a geometry's colours.
pub(super) const COLOURED: usize = 16;

struct Geometry {
    /// Its number among the build's, by which the title's materials are found.
    nth: u32,
    vertices: u32,
    /// Triangle corners.
    corners: u32,
    stride: usize,
    vertex_format: u32,
    index_format: u32,
    swap: bool,
    at: Bytes,
    /// Where the vertices begin, and the streamed buffer made last when they were named ([`Bytes::at`]).
    from: (u64, u64),
    header: Option<Bytes>,
    index: Option<Bytes>,
    way: Option<Way>,
    skin: Option<Skin>,
}

/// How a geometry's vertices follow the bones, as the title's skinning does it (`CSComputeSkinningRigid`, for the kind 0).
struct Skin {
    /// Which of the structure's poses.
    pose: usize,
    /// One bone a vertex, or four with a weight each: where the numbers are, and how far apart (0: the place is the number).
    rigid: bool,
    bones: (Option<Bytes>, u32, u32),
    weights: Option<Bytes>,
    apart: u32,
    /// Four more with their weights, where a vertex has eight.
    more: Option<[(Bytes, u32); 2]>,
    /// The bones its vertices name, and its box at rest, once it was read.
    used: OnceLock<(Vec<u16>, Box3)>,
}
/// The first bones' matrices of a structure's geometries in the title's table, as its thread copied them.
pub(super) type Pose = Arc<[Way]>;
/// So many are copied (a bed cover has 512); a geometry that names one behind them stays at rest.
const BONES: usize = 512;
/// A pose is another where it moves a corner of a geometry's box so far (metres).
const POSED_BY: f32 = 0.03;
/// Things that may move are kept as fine as they are up to so many triangles: a blind's slats drawn together have no gaps any more.
const FINE: u32 = 10_000;

/// The poses of a record's `count` geometries, one for each place in the title's table of bones at `table` that they name, and which
/// each of them has. (The table is the frame's: the title's thread alone may ask.)
pub(super) fn poses(entries: u64, count: u32, table: u64) -> (Vec<Pose>, Vec<Option<usize>>, Vec<u32>) {
    let (mut all, mut places, mut of, mut named) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut before = u32::MAX;
    for i in 0..u64::from(count.min(GEOMETRIES)) {
        let own = if table == 0 || entries == 0 { u32::MAX } else { read::<u32>(entries + ENTRY * i + 16).unwrap_or(u32::MAX) };
        // (Only a thing's first geometry names the place; the others say none and follow the same bones.)
        let first = if own == u32::MAX { before } else { own };
        before = first;
        let known = places.iter().position(|&p| p == first);
        of.push(if first >= 1 << 24 {
            None
        } else {
            known.or_else(|| {
                let mut rows = vec![[0f32; 12]; BONES];
                let at = table + 48 * u64::from(first);
                // (Near the table's end there are fewer: the rest then stays 0, which is no bone.)
                (read_all(at, &mut rows) || read_all(at, &mut rows[..BONES / 4])).then(|| {
                    places.push(first);
                    named.push(i as u32);
                    all.push(rows.into());
                    all.len() - 1
                })
            })
        });
    }
    (all, of, named)
}
/// A part of somebody: the geometry whose record names the bones, the bone it goes with, its box as the model stands at rest.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Part {
    pub(super) names: u32,
    pub(super) bone: u16,
    pub(super) b: Box3,
}
/// So many somebody has at the most.
pub(super) const PARTS: usize = 14;
/// The bones of `parts` as the title's table at `table` has them in this frame; none where one is no bone. (The title's thread alone may ask.)
pub(super) fn part_ways(entries: u64, table: u64, parts: &[Part]) -> Option<Vec<Way>> {
    let mut from = (u32::MAX, 0u32);
    parts
        .iter()
        .map(|p| {
            if from.0 != p.names {
                from = (p.names, read::<u32>(entries + ENTRY * u64::from(p.names) + 16)?);
            }
            (from.1 < 1 << 24).then(|| read::<Way>(table + 48 * (u64::from(from.1) + u64::from(p.bone)))).flatten().filter(is_bone)
        })
        .collect()
}
/// The boxes of all bones (with how many vertices each has), drawn together to [`PARTS`]: the least goes to the bone it lies nearest to.
fn parts_of(mut all: Vec<(Part, u32)>) -> Vec<Part> {
    let mid = |b: &Box3| -> [f32; 3] { std::array::from_fn(|k| 0.5 * (b.lo[k] + b.hi[k])) };
    let most: u32 = all.iter().map(|p| p.1).sum();
    all.retain(|p| p.1 >= (most / 2000).max(3));
    while all.len() > PARTS || (all.len() > 1 && all.iter().any(|p| p.0.b.longest() < 0.12)) {
        // (By size, so that hands take their fingers and a head its face.)
        let Some(i) = (0..all.len()).min_by(|&a, &b| all[a].0.b.longest().total_cmp(&all[b].0.b.longest())) else { break };
        let (p, n) = all.swap_remove(i);
        let at = mid(&p.b);
        let Some(to) = all.iter_mut().min_by(|a, b| a.0.b.distance(at).total_cmp(&b.0.b.distance(at))) else { break };
        (to.0.b.add(p.b.lo), to.0.b.add(p.b.hi));
        to.1 += n;
    }
    // (What lies near each other stands beside each other: `tree::as_they_lie` puts each four in one box.)
    let mut out: Vec<Part> = Vec::with_capacity(all.len());
    let mut left: Vec<Part> = all.into_iter().map(|p| p.0).collect();
    while !left.is_empty() {
        let first = (0..left.len()).max_by(|&a, &b| mid(&left[a].b)[2].total_cmp(&mid(&left[b].b)[2])).unwrap_or(0);
        let from = mid(&left[first].b);
        left.sort_by(|a, b| a.b.distance(from).total_cmp(&b.b.distance(from)));
        out.extend(left.drain(..left.len().min(4)));
    }
    out
}
/// Whether a matrix can be a bone's.
fn is_bone(m: &Way) -> bool {
    m.iter().all(|v| v.is_finite() && v.abs() < 1e4) && [0, 4, 8].iter().any(|&r| m[r..r + 3].iter().any(|v| v.abs() > 1e-3))
}

impl Skin {
    /// The points moved by the bones; `None` where a bone is missing or none.
    fn posed(&self, points: &[[f32; 3]], pose: &[Way]) -> Option<Vec<[f32; 3]>> {
        let n = points.len();
        let all = |b: &Bytes, apart: u32, size: usize| b.read((n - 1) * apart as usize + size);
        let (at, place, apart) = &self.bones;
        let four = |b: &[u8], v: usize, apart: u32| -> [u32; 4] {
            let b = &b[v * apart as usize..];
            std::array::from_fn(|k| match apart {
                16 => u32_at(b, 4 * k),
                8 => u32::from(u16_at(b, 2 * k)),
                _ => u32::from(b[k]),
            })
        };
        let size = |apart: u32| if matches!(apart, 8 | 16) { apart as usize } else { 4 };
        let shares = |b: &[u8], v: usize, apart: u32| -> [f32; 4] { std::array::from_fn(|k| f32::from(b[v * apart as usize + k]) / 255.0) };
        let numbers = match at {
            Some(b) => Some(all(b, *apart, if !self.rigid { size(*apart) } else if *apart == 2 { 2 } else { 1 })?),
            None => None,
        };
        let weights = match &self.weights {
            Some(w) => Some(all(w, self.apart, 4)?),
            None => None,
        };
        let more = match &self.more {
            Some([(b, i), (w, k)]) => Some((all(b, *i, size(*i))?, *i, all(w, *k, 4)?, *k)),
            None => None,
        };
        let (mut used, mut rest) = ([false; BONES], Box3::NONE);
        let mut out = Vec::with_capacity(n);
        for (v, &p) in points.iter().enumerate() {
            let mut sum = [0f32; 3];
            let mut add = |bone: u32, share: f32| -> Option<()> {
                if share != 0.0 {
                    let m = pose.get(bone as usize)?;
                    used[bone as usize] = true;
                    let q = carried(m, p);
                    (0..3).for_each(|k| sum[k] += share * q[k]);
                }
                Some(())
            };
            match (&numbers, &weights) {
                (None, _) => add(*place, 1.0)?,
                (Some(b), _) if self.rigid => add(if *apart == 2 { u32::from(u16_at(b, 2 * v)) } else { u32::from(b[v * *apart as usize]) }, 1.0)?,
                (Some(b), Some(w)) => {
                    for (bone, share) in four(b, v, *apart).into_iter().zip(shares(w, v, self.apart)) {
                        add(bone, share)?;
                    }
                }
                (Some(_), None) => return None,
            }
            if let Some((b, i, w, k)) = &more {
                for (bone, share) in four(b, v, *i).into_iter().zip(shares(w, v, *k)) {
                    add(bone, share)?;
                }
            }
            rest.add(p);
            out.push(sum);
        }
        let named: Vec<u16> = (0..BONES as u16).filter(|&k| used[usize::from(k)]).collect();
        if !named.iter().all(|&k| is_bone(&pose[usize::from(k)])) {
            return None;
        }
        let _ = self.used.set((named, rest));
        Some(out)
    }
    /// The boxes of the points `at` by the bone each follows the most, with how many it has; none where they cannot be read.
    fn parts(&self, points: &[[f32; 3]], names: u32) -> Option<Vec<(Part, u32)>> {
        let n = points.len();
        let (at, place, apart) = &self.bones;
        let size = if self.rigid { if *apart == 2 { 2 } else { 1 } } else if matches!(apart, 8 | 16) { *apart as usize } else { 4 };
        let numbers = match at {
            Some(b) => Some(b.read((n - 1) * *apart as usize + size)?),
            None => None,
        };
        let weights = match &self.weights {
            Some(w) if !self.rigid => Some(w.read((n - 1) * self.apart as usize + 4)?),
            _ => None,
        };
        let mut all: std::collections::BTreeMap<u16, (Box3, u32)> = Default::default();
        for (v, &p) in points.iter().enumerate() {
            let bone = match &numbers {
                None => *place,
                Some(b) => {
                    let b = &b[v * *apart as usize..];
                    let most = weights.as_ref().map_or(0, |w| (0..4).max_by_key(|&k| w[v * self.apart as usize + k]).unwrap_or(0));
                    match (self.rigid, *apart) {
                        (true, 2) => u32::from(u16_at(b, 0)),
                        (true, _) => u32::from(b[0]),
                        (_, 16) => u32_at(b, 4 * most),
                        (_, 8) => u32::from(u16_at(b, 2 * most)),
                        _ => u32::from(b[most]),
                    }
                }
            };
            if bone >= BONES as u32 || !p.iter().all(|v| v.abs() < 1e3) {
                continue;
            }
            let of = all.entry(bone as u16).or_insert((Box3::NONE, 0));
            of.0.add(p);
            of.1 += 1;
        }
        Some(all.into_iter().map(|(bone, (b, n))| (Part { names, bone, b }, n)).collect())
    }
    /// How far the pose `to` moves a corner of the box from where `from` had it, by the bones its vertices name; `None`: not read yet.
    fn off(&self, from: &[Way], to: &[Way]) -> Option<f32> {
        let (used, b) = self.used.get()?;
        let corner = |c: usize| -> [f32; 3] { std::array::from_fn(|k| if c >> k & 1 == 0 { b.lo[k] } else { b.hi[k] }) };
        let off = |a: [f32; 3], b: [f32; 3]| (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>().sqrt();
        let bones = used.iter().map(|&k| (&from[usize::from(k)], &to[usize::from(k)])).filter(|(_, to)| is_bone(to));
        Some(bones.flat_map(|(from, to)| (0..8).map(move |c| off(carried(from, corner(c)), carried(to, corner(c))))).fold(0.0, f32::max))
    }
}

/// A structure's inputs, as the title's record named them.
pub(super) struct Shape {
    geometries: Vec<Geometry>,
    /// The build's geometries, those left out with them.
    pub(super) count: u32,
    pub(super) triangles: u32,
    /// Its build allows updates: skinned, moved by its vertices, or at rest all the same.
    pub(super) may_move: bool,
    /// A person or an animal: read as a plain shape of its size.
    pub(super) figure: bool,
    /// A vehicle: drawn together more than what stands still.
    pub(super) car: bool,
    /// Its corners are not to be drawn together ([`FINE`]).
    pub(super) fine: bool,
    /// Two crossed cards of leaves ([`CROSSED`]).
    crossed: bool,
    poses: Vec<Pose>,
    /// Which geometry's record names the place of each of them.
    named: Vec<u32>,
}

/// The title's kind of a far tree of two crossed cards, whose corners it makes on the card once (`CSComputeCrossCardTree`): each cell of the
/// model's own cards is drawn together the more the less of the tree's picture is in it, to nothing where there is none.
pub(super) const CROSSED: u32 = 10;
/// What is left of a cell that lies at `x` across a card (-1 to 1) and `z` up it (0 to 1). The picture is the card's alone: this is the outline
/// of a crown on its stem, open as leaves are.
fn leaves(x: f32, z: f32) -> f32 {
    let crown = (x / 0.85).powi(2) + ((z - 0.62) / 0.4).powi(2);
    if z < 0.3 && x.abs() < 0.09 {
        1.0
    } else if crown < 1.0 {
        0.75 + 0.15 * (1.0 - crown)
    } else {
        ((1.35 - crown) / 0.35).clamp(0.0, 1.0) * 0.6
    }
}
/// The triangles `t` of a card, each drawn together to the one of its corners with the most leaves.
fn crossed(t: &mut Vec<Triangle>) {
    let b = t.iter().flatten().fold(Box3::NONE, |mut b, &p| (b.add(p), b).1);
    let (wide, high) = ([b.hi[0] - b.lo[0], b.hi[1] - b.lo[1]], b.hi[2] - b.lo[2]);
    let (axis, across) = if wide[0] >= wide[1] { (0, wide[0]) } else { (1, wide[1]) };
    if !(across > 0.0 && high > 0.0) {
        return;
    }
    let of = |p: &[f32; 3]| leaves((p[axis] - b.lo[axis]) / across * 2.0 - 1.0, (p[2] - b.lo[2]) / high);
    t.retain_mut(|t| {
        let all = [of(&t[0]), of(&t[1]), of(&t[2])];
        let most = (0..3).fold(0, |m, k| if all[k] > all[m] { k } else { m });
        let (to, by) = (t[most], all[most]);
        for p in t.iter_mut() {
            *p = std::array::from_fn(|k| to[k] + (p[k] - to[k]) * by);
        }
        by > 0.05
    });
}

/// Why a structure of the title's is not one of ours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Not {
    /// It is built or updated again and again: skinned, or moved by its vertices.
    Moves,
    /// No triangles in it.
    Empty,
    /// A layout, format or size not taken, or memory not to be read.
    Other,
}

/// A build's inputs as the title's records had them, copied on its thread and looked at on ours: the look-up of the streamed buffers
/// takes a lock that every recording thread takes, and at a new place a thousand structures come in one frame.
pub(super) struct Raw {
    /// Type, flags, count and layout (D3D12's), and whether it is made from the title's prebuilt bytes, which no update follows.
    kind: [u32; 4],
    rebuilt: bool,
    /// A person or an animal, of which only the size is read ([`figure`]).
    figure: bool,
    pub(super) car: bool,
    /// One the title would have moved, taken from its model; one that sways, whose detail does not count; and one of crossed cards ([`CROSSED`]).
    model: bool,
    sways: bool,
    crossed: bool,
    /// The bones' poses, and by description how its vertices follow them.
    poses: Vec<Pose>,
    named: Vec<u32>,
    skins: Vec<Option<Bones>>,
    /// The descriptions; none where they could not be read or are none of ours.
    descs: Vec<[u32; 14]>,
    /// The transforms of those that name one, in their order; none where it could not be read.
    ways: Vec<Option<Way>>,
    /// The streamed buffer made last by then.
    latest: u64,
}

impl Raw {
    /// The inputs at `inputs` (24 bytes: type, flags, count, layout, descriptions).
    pub(super) fn copied(inputs: u64, rebuilt: bool) -> Raw {
        let latest = crate::pieces::latest();
        let kind = read::<[u32; 4]>(inputs).unwrap_or_default();
        let mut raw = Raw { kind, rebuilt, figure: false, car: false, model: false, sways: false, crossed: false, poses: Vec::new(), named: Vec::new(), skins: Vec::new(), descs: Vec::new(), ways: Vec::new(), latest };
        let [kind, _, count, layout] = kind;
        if kind != 1 || layout != 0 || count == 0 || count > GEOMETRIES {
            return raw;
        }
        let mut descs = vec![[0u32; 14]; count as usize];
        if read::<u64>(inputs + 16).is_some_and(|at| read_all(at, &mut descs)) {
            raw.ways = descs.iter().filter_map(way_at).map(read::<Way>).collect();
            raw.descs = descs;
        }
        raw
    }
    /// Puts the shape at rest in the place of the vertices the title would have moved for it: those its skinning reads, of the model
    /// itself. `entries`: the record's array of a geometry each. Everything else (indices, their number, the transforms) is the
    /// build's own, as the title moves a model's vertices one for one. Then no update follows. An error leaves it as it was.
    /// `figure`: of a person or an animal a plain standing shape of that model's size is made.
    /// `bones`: the title's table of them, whose poses the vertices are then read in; 0 for none.
    pub(super) fn at_rest(&mut self, entries: u64, figure: bool, bones: u64) -> Result<(), &'static str> {
        if self.descs.is_empty() || entries == 0 {
            return Err("no record of its model");
        }
        let mut descs = self.descs.clone();
        for (d, i) in descs.iter_mut().zip(0u64..).filter(|(d, _)| d[0] == 0) {
            let model = Model::read(entries, i).ok_or("its model's record cannot be read")?;
            if model.vertices != d[7] {
                return Err("its model has another number of vertices");
            }
            let (at, format) = match model.stride {
                12 => (model.at, 6),
                // (The header is looked for right before the vertices.)
                8.. if model.first == HEADER_AT + HEADER => (model.at, 16),
                8.. => return Err("its model's vertices lie elsewhere"),
                _ => return Err("its model's vertices are of no known kind"),
            };
            (d[5], d[10], d[11], d[12]) = (format, at as u32, (at >> 32) as u32, model.stride | d[12] & 0x8000);
        }
        (self.descs, self.rebuilt, self.figure, self.model) = (descs, true, figure, true);
        if bones != 0 {
            let (poses, of, named) = poses(entries, self.descs.len() as u32, bones);
            self.named = named;
            self.skins = of.into_iter().zip(0u64..).map(|(pose, i)| Bones::read(entries, i, pose?)).collect();
            self.poses = poses;
        }
        Ok(())
    }
    /// It is a tree, a cable or a rope; `crossed`: a tree of two cards.
    pub(super) fn sways(&mut self, crossed: bool) {
        (self.sways, self.crossed) = (true, crossed);
    }
    /// The title's own cube, of a metre about its middle, as its program at the start has its corners and triangles.
    pub(super) fn cube() -> Raw {
        static CORNERS: [[f32; 3]; 36] = {
            const H: f32 = 0.5;
            const P: [[f32; 3]; 8] = [[-H, -H, -H], [H, -H, -H], [H, H, -H], [-H, H, -H], [-H, -H, H], [H, -H, H], [H, H, H], [-H, H, H]];
            const I: [usize; 36] = [0, 1, 5, 0, 5, 4, 0, 7, 3, 0, 4, 7, 2, 7, 6, 2, 3, 7, 1, 6, 5, 1, 2, 6, 4, 6, 7, 4, 5, 6, 3, 1, 0, 3, 2, 1];
            let (mut out, mut k) = ([[0.0; 3]; 36], 0);
            while k < 36 {
                out[k] = P[I[k]];
                k += 1;
            }
            out
        };
        let at = CORNERS.as_ptr() as u64;
        let d = [0, 0, 0, 0, 0, 6, 0, 36, 0, 0, at as u32, (at >> 32) as u32, 12, 0];
        Raw { kind: [1, 0, 1, 0], rebuilt: true, figure: false, car: false, model: false, sways: false, crossed: false, poses: Vec::new(), named: Vec::new(), skins: Vec::new(), descs: vec![d], ways: Vec::new(), latest: 0 }
    }
    /// As of a thing taken at rest, for a bench.
    #[cfg(test)]
    pub(super) fn as_body(mut self, figure: bool) -> Raw {
        (self.rebuilt, self.model, self.figure, self.car) = (true, true, figure, !figure);
        self
    }
    /// Its build's flags and geometries.
    pub(super) fn what(&self) -> [u32; 2] {
        [self.kind[1], self.kind[2]]
    }
    /// Where the vertices of its triangles lie.
    pub(super) fn vertices(&self) -> impl Iterator<Item = u64> + '_ {
        self.descs.iter().filter(|d| d[0] == 0).map(|d| u64::from(d[10]) | u64::from(d[11]) << 32)
    }
    /// How many geometries it has, where it can be one of ours.
    pub(super) fn count(&self) -> Option<u32> {
        (!self.descs.is_empty()).then_some(self.kind[2])
    }
    /// All of it hashed: with the same, the title named the same triangles in the same places.
    pub(super) fn print(&self) -> u64 {
        let turn = |h: u64, v: u32| (h ^ u64::from(v)).wrapping_mul(0x100000001b3).rotate_left(23);
        let h = self.kind.iter().chain(self.descs.iter().flatten()).fold(0xcbf29ce484222325 ^ u64::from(self.rebuilt) ^ u64::from(self.figure) << 1 ^ u64::from(!self.poses.is_empty()) << 2 ^ u64::from(self.crossed) << 3, |h, &v| turn(h, v));
        self.ways.iter().fold(h, |h, w| w.iter().flatten().fold(turn(h, u32::from(w.is_some())), |h, v| turn(h, v.to_bits())))
    }

    /// What is made of them.
    pub(super) fn shape(&self) -> Result<Shape, Not> {
        let [_, flags, count, _] = self.kind;
        if self.descs.is_empty() {
            return Err(Not::Other);
        }
        let mut out = Shape { geometries: Vec::new(), count, triangles: 0, may_move: flags & 1 != 0 && !self.rebuilt, figure: self.figure, car: self.car, fine: false, crossed: self.crossed, poses: self.poses.clone(), named: self.named.clone() };
        let mut other = false;
        let mut triangles = 0u64;
        let mut ways = self.ways.iter();
        for (d, i) in self.descs.iter().zip(0..) {
            let way = way_at(d).and_then(|_| ways.next());
            // Triangles, also those not marked opaque: plain walls lack the mark too. The title's own rays go by a record of the
            // material, which says later which geometries are panes (`super::Asked`); all others stop a ray, leaves too.
            if d[0] != 0 {
                continue;
            }
            match geometry(d, way.copied(), i, self.latest) {
                Some(mut g) => {
                    g.skin = self.skins.get(i as usize).and_then(Option::as_ref).and_then(|b| b.skin(self.latest));
                    triangles += u64::from(g.corners / 3);
                    out.geometries.push(g);
                }
                None => {
                    let why = if vertex_bytes(d[5]).is_none() {
                        0
                    } else if d[7] == 0 || d[7] > VERTICES || !matches!(d[4], 0 | 42 | 53 | 57) || too_large(d) {
                        1
                    } else {
                        2
                    };
                    DROPPED[why].fetch_add(1, Relaxed);
                    other = true;
                }
            }
        }
        out.triangles = u32::try_from(triangles).unwrap_or(u32::MAX);
        out.fine = self.model && !self.car && !self.sways && out.triangles <= FINE;
        if self.figure && triangles != 0 {
            // (However fine the model is: its triangles are never read.)
            out.triangles = FIGURE;
        }
        if out.triangles > TRIANGLES || (other && out.geometries.is_empty()) {
            return Err(Not::Other);
        }
        if out.triangles == 0 { Err(Not::Empty) } else { Ok(out) }
    }
}

/// Where the transform of a geometry of triangles lies, if it names one.
fn way_at(d: &[u32; 14]) -> Option<u64> {
    let at = u64::from(d[2]) | u64::from(d[3]) << 32;
    (d[0] == 0 && at != 0).then_some(at)
}

/// Whether a geometry's vertices or indices, as `d` has them, are more than [`BYTES`].
fn too_large(d: &[u32; 14]) -> bool {
    let index = match d[4] {
        42 => 4,
        57 => 2,
        _ => 0,
    };
    u64::from(d[7]) * u64::from(d[12] & 0x7FFF) > BYTES || u64::from(d[6]) * index > BYTES
}

/// `way`: the transform it names, as read.
fn geometry(d: &[u32; 14], way: Option<Option<Way>>, nth: u32, latest: u64) -> Option<Geometry> {
    let long = |k: usize| u64::from(d[k]) | u64::from(d[k + 1]) << 32;
    let (index_format, vertex_format, indices, vertices) = (d[4], d[5], d[6], d[7]);
    let (ib, vb, stride) = (long(8), long(10), d[12]);
    vertex_bytes(vertex_format)?;
    if vertices == 0 || vertices > VERTICES || !matches!(index_format, 0 | 42 | 53 | 57) || too_large(d) {
        return None;
    }
    let corners = if index_format == 0 { vertices } else { indices } / 3 * 3;
    let way = if let Some(way) = way { Some(way?) } else { None };
    Some(Geometry {
        nth,
        vertices,
        corners,
        stride: (stride & 0x7FFF) as usize,
        vertex_format,
        index_format,
        swap: stride & 0x8000 != 0,
        at: Bytes::at(vb, latest)?,
        from: (vb, latest),
        header: if vertex_format == 16 { Some(Bytes::at(vb.checked_sub(HEADER)?, latest)?) } else { None },
        index: if index_format == 0 { None } else { Some(Bytes::at(ib, latest)?) },
        way,
        skin: None,
    })
}

/// The bytes of a vertex's position.
fn vertex_bytes(format: u32) -> Option<usize> {
    Some(match format {
        6 => 12,
        16 | 10 | 13 | 11 => 8,
        34 | 37 | 35 | 24 | 28 | 31 => 4,
        49 | 51 => 2,
        _ => return None,
    })
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn half(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let (e, m) = (i32::from(h >> 10 & 0x1F), f32::from(h & 0x3FF));
    sign * match e {
        0 => m * 2f32.powi(-24),
        31 => f32::INFINITY,
        e => (1.0 + m / 1024.0) * 2f32.powi(e - 15),
    }
}

/// A position from its vertex's bytes; `header` for format 16.
fn position(format: u32, b: &[u8], header: &[u8]) -> [f32; 3] {
    let two = |f: &dyn Fn(usize) -> f32| [f(0), f(1), 0.0];
    let three = |f: &dyn Fn(usize) -> f32| [f(0), f(1), f(2)];
    let float = |i: usize| f32::from_bits(u32_at(b, 4 * i));
    let half_of = |i: usize| half(u16_at(b, 2 * i));
    let snorm16 = |i: usize| (f32::from(u16_at(b, 2 * i) as i16) / 32767.0).max(-1.0);
    let unorm16 = |i: usize| f32::from(u16_at(b, 2 * i)) / 65535.0;
    let snorm8 = |i: usize| (f32::from(b[i] as i8) / 127.0).max(-1.0);
    let unorm8 = |i: usize| f32::from(b[i]) / 255.0;
    match format {
        6 => three(&float),
        10 => three(&half_of),
        34 => two(&half_of),
        13 => three(&snorm16),
        37 => two(&snorm16),
        11 => three(&unorm16),
        35 => two(&unorm16),
        28 => three(&unorm8),
        49 => two(&unorm8),
        31 => three(&snorm8),
        51 => two(&snorm8),
        24 => [0, 10, 20].map(|s| (u32_at(b, 0) >> s & 0x3FF) as f32 / 1023.0),
        // 16, the console's quantised position (`crate::rt`, `POSITIONS`).
        _ => {
            let (d0, d1) = (u32_at(b, 0), u32_at(b, 4));
            let q = [d0 >> 8, (d1 & 0xFFFF) << 8 | d0 & 0xFF, d1 >> 16];
            let p: [f32; 3] =
                std::array::from_fn(|i| q[i] as f32 * f32::from_bits(u32_at(header, 16 + 4 * i)) + f32::from_bits(u32_at(header, 4 * i)));
            match u32_at(header, 12) {
                0 => [p[2], p[1], p[0]],
                1 => [p[1], p[2], p[0]],
                _ => p,
            }
        }
    }
}

/// How far a packed index buffer goes, from its bytes `b` before the indices: to the last index a triangle names. (Nothing
/// says that there is memory past it.)
fn packed_end(b: &[u8], triangles: usize) -> usize {
    let words = u32_at(b, 4) as usize;
    let first = 12 + 16 * (u32_at(b, 0) & 0x1_FFFF) as usize;
    let last = (0..triangles.min(words)).map(|p| {
        let t = u32_at(b, first + 4 * p);
        let record = 12 + 16 * (t >> 21) as usize;
        let base = (u32_at(b, record) >> 14 & 1) << 16 | u32_at(b, record + 4) & 0xFFFF;
        (base + (t & 0x7F).max(t >> 7 & 0x7F).max(t >> 14 & 0x7F)) as usize + 1
    });
    first + 4 * words + 2 * last.max().unwrap_or(0)
}

/// The corners of the console's packed index buffer `b` (`crate::rt`, `DECODE`): a header, block records, a word a triangle,
/// 16-bit indices.
fn packed(b: &[u8], triangles: usize, swap: bool) -> Vec<u32> {
    let words = u32_at(b, 4) as usize;
    let first = 12 + 16 * (u32_at(b, 0) & 0x1_FFFF) as usize;
    let indices = first + 4 * words;
    let mut out = Vec::with_capacity(triangles * 3);
    for p in 0..triangles.min(words) {
        let t = u32_at(b, first + 4 * p);
        let record = 12 + 16 * (t >> 21) as usize;
        let base = ((u32_at(b, record) >> 14 & 1) << 16 | u32_at(b, record + 4) & 0xFFFF) as usize;
        let mut c = [t & 0x7F, t >> 7 & 0x7F, t >> 14 & 0x7F];
        if swap {
            c.swap(0, 2);
        }
        out.extend(c.map(|c| u32::from(u16_at(b, indices + 2 * (base + c as usize)))));
    }
    out
}

/// A structure's triangles as read, by geometry.
#[derive(Default)]
pub(super) struct Read {
    pub(super) triangles: Vec<Triangle>,
    /// Each geometry's number among the build's, and where its triangles end.
    ends: Vec<(u32, u32)>,
    /// Its vertices may not all have been there: they fill less than half of the box their header gives, or end in many that are nothing.
    pub(super) short: bool,
    /// Of a person or an animal, where its bones are known.
    pub(super) parts: Vec<Part>,
}

impl Read {
    #[cfg(test)]
    pub(super) fn of(t: &[Triangle]) -> Read {
        Read { triangles: t.to_vec(), ..Default::default() }
    }
    pub(super) fn bytes(&self) -> usize {
        std::mem::size_of_val(&self.triangles[..])
    }
    /// The triangles of each geometry, hashed: two readings with the same are of the same thing.
    pub(super) fn print(&self) -> u64 {
        let turn = |h: u64, v: u64| (h ^ v).wrapping_mul(0x100000001b3).rotate_left(23);
        let h = self.ends.iter().fold(0xcbf29ce484222325, |h, &(nth, end)| turn(h, u64::from(nth) << 32 | u64::from(end)));
        self.triangles.iter().flatten().flatten().fold(h, |h, v| turn(h, u64::from(v.to_bits())))
    }
    /// Of each triangle [`Read::without`] keeps, its geometry's number and one more; 0 for one past 254.
    pub(super) fn numbers(&self, out: &[bool]) -> Vec<u8> {
        let mut all = Vec::with_capacity(self.triangles.len());
        let mut from = 0;
        for &(nth, end) in &self.ends {
            if !out.get(nth as usize).copied().unwrap_or(false) {
                all.resize(all.len() + (end - from) as usize, u8::try_from(nth + 1).unwrap_or(0));
            }
            from = end;
        }
        all
    }
    /// All but the geometries named in `out`, by their number.
    pub(super) fn without(&self, out: &[bool]) -> Vec<Triangle> {
        let mut kept = Vec::with_capacity(self.triangles.len());
        let mut from = 0;
        for &(nth, end) in &self.ends {
            if !out.get(nth as usize).copied().unwrap_or(false) {
                kept.extend_from_slice(&self.triangles[from..end as usize]);
            }
            from = end as usize;
        }
        kept
    }
}

impl Shape {
    /// The two colours of [`COLOURED`] vertices spread over geometry `nth` (the build's number), as the title's ray programs find
    /// them by the vertex buffer's own first words; none where the vertices are not laid out so. `named`: where the vertex buffer the
    /// material names begins, for one whose places the build takes from elsewhere (cloth).
    pub(super) fn vertex_colours(&self, nth: u32, named: Option<u64>) -> Option<[[[u8; 4]; COLOURED]; 2]> {
        let g = self.geometries.iter().find(|g| g.nth == nth)?;
        let first = if g.header.is_some() { g.from.0.checked_sub(HEADER_AT + HEADER)? } else { named? };
        let latest = g.from.1;
        let word = |at: u64| -> Option<u32> { Some(u32_at(&Bytes::at(first + at, latest)?.read(4)?, 0)) };
        let mut out = [[[255; 4]; COLOURED]; 2];
        for (colours, stream) in out.iter_mut().zip([4u64, 0x2C]) {
            let said = word(stream)?;
            let (at, stride) = (u64::from(said >> 7 & 0x1FF_FFFC), u64::from(said >> 3 & 60));
            for (k, c) in (0u64..).zip(colours.iter_mut()) {
                let v = u64::from(g.vertices - 1) * k / (COLOURED as u64 - 1);
                *c = word(at + stride * v)?.to_le_bytes();
            }
        }
        Some(out)
    }
    /// Corners of geometry `nth`; 0: it is none of those taken.
    pub(super) fn corners(&self, nth: u32) -> u32 {
        self.geometries.iter().find(|g| g.nth == nth).map_or(0, |g| g.corners)
    }
    /// A box no smaller than its own, from the headers alone: `None` where a geometry's format has none.
    pub(super) fn about(&self) -> Option<Box3> {
        let mut all = Box3::NONE;
        for g in &self.geometries {
            if g.skin.is_some() && !self.figure {
                return None;
            }
            let header = g.header.as_ref()?.read(HEADER as usize)?;
            // (The corners of all a position can name: 24, 24 and 16 bits.)
            for c in 0..8u32 {
                let q = [0xFF_FFFFu32, 0xFF_FFFF, 0xFFFF].map(u64::from);
                let q: [u64; 3] = std::array::from_fn(|k| if c >> k & 1 == 0 { 0 } else { q[k] });
                let d = [(q[0] << 8 | q[1] & 0xFF) as u32, (q[1] >> 8 | q[2] << 16) as u32];
                let b: Vec<u8> = d.iter().flat_map(|w| w.to_le_bytes()).collect();
                let p = position(16, &b, &header);
                all.add(g.way.as_ref().map_or(p, |w| carried(w, p)));
            }
        }
        (all.lo.iter().chain(&all.hi).all(|v| v.is_finite())).then_some(all)
    }

    /// What can be said of it without reading: the numbers, formats and places of its geometries, hashed; not where their memory
    /// is. Two that differ here are not made of the same triangles.
    pub(super) fn kind(&self) -> u64 {
        let turn = |h: u64, v: u64| (h ^ v).wrapping_mul(0x100000001b3).rotate_left(23);
        let pair = |a: u32, b: u32| u64::from(a) << 32 | u64::from(b);
        self.geometries.iter().fold(turn(0xcbf29ce484222325 ^ u64::from(self.figure) ^ u64::from(self.crossed) << 1, pair(self.count, self.triangles)), |h, g| {
            let h = [pair(g.nth, g.vertices), pair(g.corners, g.stride as u32), pair(g.vertex_format, g.index_format), u64::from(g.swap)].into_iter().fold(h, turn);
            g.way.iter().flatten().fold(h, |h, v| turn(h, u64::from(v.to_bits())))
        })
    }

    /// A vehicle, a person or an animal.
    pub(super) fn body(&self) -> bool {
        self.car || self.figure
    }

    /// Whether what is read later is known to be its own still.
    pub(super) fn lasts(&self) -> bool {
        let piece = |b: &Bytes| matches!(b, Bytes::Piece(_));
        self.geometries.iter().all(|g| piece(&g.at) && g.header.iter().chain(&g.index).all(piece))
    }

    /// Whether all of it lies in streamed buffers that are its own still.
    pub(super) fn stands(&self) -> bool {
        let piece = |b: &'_ Bytes| matches!(b, Bytes::Piece(_));
        let all = || self.geometries.iter().flat_map(|g| std::iter::once(&g.at).chain(&g.header).chain(&g.index));
        all().all(piece)
            && crate::pieces::all_there(all().filter_map(|b| match b {
                Bytes::Piece(s) => Some(s),
                Bytes::Plain(_) => None,
            }))
    }

    /// Takes the poses `now` where they move it by more than a few centimetres from those it was read in: whether it has to be read again.
    pub(super) fn pose(&mut self, now: &[Pose]) -> bool {
        if now.len() != self.poses.len() {
            return false;
        }
        let moves = self.geometries.iter().filter_map(|g| g.skin.as_ref()).any(|s| s.off(&self.poses[s.pose], &now[s.pose]).is_some_and(|o| o > POSED_BY));
        if moves {
            self.poses = now.to_vec();
        }
        moves
    }

    /// Whether the vertices of `g` are all there, as far as their bytes and their places say: those of format 16 by the box of all places its
    /// header can name, and none ends in a run of zeros.
    fn all_there(g: &Geometry, bytes: &[u8], header: &[u8], size: usize, points: &[[f32; 3]]) -> bool {
        let n = g.vertices as usize;
        let none = (0..n).rev().take_while(|v| bytes[v * g.stride..][..size].iter().all(|b| *b == 0)).count();
        if none > 3 && none * 8 >= n {
            return false;
        }
        if g.vertex_format != 16 {
            return true;
        }
        let (mut all, mut own) = (Box3::NONE, Box3::NONE);
        for c in [[0u8; 8], [0xFF; 8]] {
            all.add(position(16, &c, header));
        }
        points.iter().for_each(|&p| own.add(p));
        (0..3).all(|k| {
            let wide = all.hi[k] - all.lo[k];
            !(wide > 0.02) || own.hi[k] - own.lo[k] >= 0.5 * wide
        })
    }

    /// Its triangles in its own space, read now; or what could not be.
    pub(super) fn read(&self) -> Result<Read, &'static str> {
        let mut out = Vec::with_capacity(self.triangles as usize);
        let mut ends = Vec::with_capacity(self.geometries.len());
        let mut whole = Box3::NONE;
        let (mut short, mut parts) = (false, Vec::new());
        for g in &self.geometries {
            let size = vertex_bytes(g.vertex_format).ok_or("format")?;
            let bytes = g.at.read((g.vertices as usize - 1) * g.stride + size).ok_or("vertices")?;
            let header = match &g.header {
                Some(h) => h.read(HEADER as usize).ok_or("header")?,
                None => Vec::new(),
            };
            let points: Vec<[f32; 3]> = (0..g.vertices as usize)
                .map(|v| position(g.vertex_format, &bytes[v * g.stride..][..size], &header))
                .collect();
            short |= !Self::all_there(g, &bytes, &header, size, &points);
            if self.figure && g.way.is_none() && let Some(s) = &g.skin && let Some(&names) = self.named.get(s.pose) {
                parts.extend(s.parts(&points, names).into_iter().flatten());
            }
            let posed = g.skin.as_ref().filter(|_| !self.figure).and_then(|s| s.posed(&points, self.poses.get(s.pose)?));
            let mut points = posed.unwrap_or(points);
            if let Some(w) = &g.way {
                points.iter_mut().for_each(|p| *p = carried(w, *p));
            }
            if self.figure {
                points.iter().filter(|p| p.iter().all(|v| v.abs() < 1e3)).for_each(|&p| whole.add(p));
                continue;
            }
            let corners: Vec<u32> = match (&g.index, g.index_format) {
                (Some(i), 57) => i.read(g.corners as usize * 2).ok_or("indices")?.chunks_exact(2).map(|b| u32::from(u16_at(b, 0))).collect(),
                (Some(i), 42) => i.read(g.corners as usize * 4).ok_or("long indices")?.chunks_exact(4).map(|b| u32_at(b, 0)).collect(),
                (Some(i), _) => {
                    // The records say how far the buffer goes.
                    let head = i.read(12).ok_or("packed indices")?;
                    let (blocks, words) = ((u32_at(&head, 0) & 0x1_FFFF) as usize, u32_at(&head, 4) as usize);
                    if words > TRIANGLES as usize {
                        return Err("packed indices' size");
                    }
                    let before = i.read(12 + 16 * blocks + 4 * words).ok_or("packed indices' records")?;
                    let end = packed_end(&before, g.corners as usize / 3);
                    packed(&i.read(end).ok_or("packed indices' end")?, g.corners as usize / 3, g.swap)
                }
                (None, _) => (0..g.corners).collect(),
            };
            for c in corners.chunks_exact(3) {
                // (Two corners in one, or one past the vertices: no triangle.)
                if c[0] == c[1] || c[1] == c[2] || c[0] == c[2] {
                    continue;
                }
                let (Some(&a), Some(&b), Some(&d)) = (points.get(c[0] as usize), points.get(c[1] as usize), points.get(c[2] as usize)) else { continue };
                let t = [a, b, d];
                if t.iter().flatten().all(|v| v.is_finite() && v.abs() < 1e5) && a != b && b != d && a != d {
                    out.push(t);
                }
            }
            if self.crossed {
                let from = ends.last().map_or(0, |e: &(u32, u32)| e.1 as usize);
                let mut card = out.split_off(from);
                crossed(&mut card);
                out.append(&mut card);
            }
            ends.push((g.nth, out.len() as u32));
        }
        // (One bone has of many geometries.)
        let mut all: Vec<(Part, u32)> = Vec::new();
        for (p, n) in parts {
            match all.iter_mut().find(|a| (a.0.names, a.0.bone) == (p.names, p.bone)) {
                Some(a) => {
                    (a.0.b.add(p.b.lo), a.0.b.add(p.b.hi));
                    a.1 += n;
                }
                None => all.push((p, n)),
            }
        }
        if self.figure {
            out = figure(&whole);
            // (Of no geometry of the build's: no panes, and no number.)
            ends.push((GEOMETRIES, out.len() as u32));
        }
        Ok(Read { triangles: out, ends, short, parts: parts_of(all) })
    }
}

/// Rounds and corners a round of a figure's balls, and the triangles of three of them.
const ROUND: (usize, usize) = (5, 8);
const FIGURE: u32 = (3 * 2 * ROUND.1 * (ROUND.0 - 1)) as u32;
/// A standing shape in the place of a person whose model at rest fills the box `b`: legs, body with the arms hanging, head, about the
/// model's own upright axis. What is no person's size (animals) is one ball in its box.
fn figure(b: &Box3) -> Vec<Triangle> {
    let size: [f32; 3] = std::array::from_fn(|k| b.hi[k] - b.lo[k]);
    if !size.iter().all(|v| v.is_finite() && *v > 0.0) {
        return Vec::new();
    }
    let ball = |mid: [f32; 3], r: [f32; 3]| {
        use std::f32::consts::PI;
        let p = move |i: usize, k: usize| -> [f32; 3] {
            let (a, c) = (PI * i as f32 / ROUND.0 as f32, 2.0 * PI * (k % ROUND.1) as f32 / ROUND.1 as f32);
            // (The ends to the bit, for all corners.)
            let s = if i == 0 || i == ROUND.0 { 0.0 } else { a.sin() };
            [mid[0] + r[0] * s * c.cos(), mid[1] + r[1] * s * c.sin(), mid[2] + r[2] * a.cos()]
        };
        (0..ROUND.0).flat_map(move |i| {
            (0..ROUND.1).flat_map(move |k| {
                let [a, b, c, d] = [p(i, k), p(i + 1, k), p(i + 1, k + 1), p(i, k + 1)];
                [(i != ROUND.0 - 1).then_some([a, b, c]), (i != 0).then_some([a, c, d])].into_iter().flatten()
            })
        })
    };
    let h = size[2];
    if !(1.2..=2.4).contains(&h) || size[1] > 0.8 * h {
        return ball(std::array::from_fn(|k| (b.lo[k] + b.hi[k]) / 2.0), size.map(|v| 0.45 * v)).collect();
    }
    // (Arms spread at rest reach as far to either side: the axis is the model's own, where the box is about it.)
    let axis = |k: usize| if b.lo[k] < 0.0 && b.hi[k] > 0.0 { 0.0 } else { (b.lo[k] + b.hi[k]) / 2.0 };
    [(0.26, [0.10, 0.07, 0.26]), (0.66, [0.14, 0.08, 0.21]), (0.92, [0.05, 0.06, 0.08])]
        .into_iter()
        .flat_map(|(up, r)| ball([axis(0), axis(1), b.lo[2] + up * h], r.map(|r| r * h)))
        .collect()
}

/// The inputs at `inputs`, looked at in one go.
#[cfg(test)]
pub(super) fn shape(inputs: u64, rebuilt: bool) -> Result<Shape, Not> {
    Raw::copied(inputs, rebuilt).shape()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Inputs in memory of ours, as the title's records name them.
    fn inputs(flags: u32, descs: &[[u32; 14]]) -> Vec<u32> {
        let at = descs.as_ptr() as u64;
        vec![1, flags, descs.len() as u32, 0, at as u32, (at >> 32) as u32]
    }
    fn desc(flags: u32, index_format: u32, vertex_format: u32, indices: u32, vertices: u32, ib: u64, vb: u64, stride: u32) -> [u32; 14] {
        [0, flags, 0, 0, index_format, vertex_format, indices, vertices, ib as u32, (ib >> 32) as u32, vb as u32, (vb >> 32) as u32, stride, 0]
    }

    #[test]
    fn triangles_are_read_through_their_indices() {
        let vb: Vec<f32> = vec![0.0, 0.0, 0.0, 9.0, 1.0, 0.0, 0.0, 9.0, 0.0, 1.0, 0.0, 9.0, 0.0, 0.0, 1.0, 9.0];
        let ib: Vec<u16> = vec![0, 1, 2, 0, 2, 3, 1, 1, 2];
        let mut boxes = desc(1, 57, 6, 9, 4, ib.as_ptr() as u64, vb.as_ptr() as u64, 16);
        boxes[0] = 1;
        let d = [desc(0, 57, 6, 9, 4, ib.as_ptr() as u64, vb.as_ptr() as u64, 16), boxes];
        let i = inputs(4, &d);
        let s = shape(i.as_ptr() as u64, false).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(s.triangles, 3, "the second is no triangles");
        let t = s.read().map(|r| r.triangles).expect("read");
        assert_eq!(t, vec![[[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], [[0.0; 3], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]]);
    }

    #[test]
    fn what_may_move_is_told_and_what_is_empty_is_left() {
        let vb = [0f32; 9];
        let solid = [desc(1, 0, 6, 0, 3, 0, vb.as_ptr() as u64, 12)];
        let empty = [desc(1, 0, 6, 0, 2, 0, vb.as_ptr() as u64, 12)];
        assert!(shape(inputs(1, &solid).as_ptr() as u64, false).is_ok_and(|s| s.may_move));
        assert!(shape(inputs(1, &solid).as_ptr() as u64, true).is_ok_and(|s| !s.may_move));
        assert!(shape(inputs(4, &solid).as_ptr() as u64, false).is_ok_and(|s| !s.may_move));
        assert_eq!(shape(inputs(0, &empty).as_ptr() as u64, false).err(), Some(Not::Empty));
        assert_eq!(shape(0, false).err(), Some(Not::Other));
    }

    /// A model that the title would have moved is read as it stands at rest: floats, and quantised behind their header.
    #[test]
    fn a_moved_structure_is_taken_at_rest() {
        let moved = [7f32; 9];
        let ib: [u16; 3] = [0, 1, 2];
        let mut floats: Vec<f32> = vec![0.0; 32];
        floats.extend([0.0, 0.0, 2.0, 1.0, 0.0, 2.0, 0.0, 1.0, 2.0]);
        let mut packed: Vec<u32> = vec![0; 24];
        packed.extend([1f32, 2.0, 3.0].map(f32::to_bits));
        packed.push(2);
        packed.extend([0.5f32, 0.5, 0.5, 0.0].map(f32::to_bits));
        packed.extend([0, 0, 2 << 8, 0, 2, 0]);
        let layout = |first: u32, stride: u8, vertices: u32| {
            let mut l = vec![0u32; 80];
            (l[0], l[52], l[78]) = (first, u32::from(stride), vertices << 10);
            l
        };
        let buffer = |at: u64, l: &[u32]| [0u64, 0, 0, at, 0, 0, 0, 0, l.as_ptr() as u64];
        let entries = |a: &[u64; 9], b: &[u64; 9]| {
            let mut e = [0u64; 18];
            (e[0], e[9]) = (a.as_ptr() as u64, b.as_ptr() as u64);
            e
        };
        let d = [desc(0, 57, 6, 3, 3, ib.as_ptr() as u64, moved.as_ptr() as u64, 12); 2];
        let i = inputs(1, &d);
        let of = |layouts: [&Vec<u32>; 2]| {
            let (a, b) = (buffer(floats.as_ptr() as u64, layouts[0]), buffer(packed.as_ptr() as u64, layouts[1]));
            let e = entries(&a, &b);
            let mut raw = Raw::copied(i.as_ptr() as u64, false);
            let was = raw.print();
            let done = raw.at_rest(e.as_ptr() as u64, false, 0);
            assert_eq!(done.is_err(), raw.print() == was, "an error changes nothing");
            done.map(|()| raw)
        };
        let (l0, l1) = (layout(128, 12, 3), layout(128, 8, 3));
        let raw = of([&l0, &l1]).expect("at rest");
        let s = raw.shape().unwrap_or_else(|e| panic!("{e:?}"));
        assert!(!s.may_move && s.fine);
        assert_eq!(
            s.read().expect("read").triangles,
            [[[0.0, 0.0, 2.0], [1.0, 0.0, 2.0], [0.0, 1.0, 2.0]], [[1.0, 2.0, 3.0], [2.0, 2.0, 3.0], [1.0, 3.0, 3.0]]]
        );
        assert!(of([&l0, &layout(128, 8, 4)]).is_err(), "another model's");
        assert!(of([&l0, &layout(64, 8, 3)]).is_err(), "the header is not before them");
        assert!(of([&l0, &layout(128, 4, 3)]).is_err());
        assert!(Raw::copied(i.as_ptr() as u64, false).at_rest(0, false, 0).is_err());
        // A person of that model: no triangle of it, a shape of its size.
        let (a, b) = (buffer(floats.as_ptr() as u64, &l0), buffer(packed.as_ptr() as u64, &l1));
        let mut raw = Raw::copied(i.as_ptr() as u64, false);
        raw.at_rest(entries(&a, &b).as_ptr() as u64, true, 0).expect("at rest");
        let s = raw.shape().unwrap_or_else(|e| panic!("{e:?}"));
        let r = s.read().expect("read");
        assert!(s.figure && s.triangles == FIGURE && r.numbers(&[]).iter().all(|&n| n == 0) && !r.triangles.is_empty());
    }

    /// A thing is read in the pose its bones have in the title's table: a bone for all, one a vertex, four with weights; and again only
    /// where one of the bones it names moves it by more than a few centimetres.
    #[test]
    fn a_thing_is_read_in_its_pose() {
        const REST: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        // (Behind the positions a word of bones and one of weights each.)
        let mut buffer: Vec<u32> = REST.iter().flatten().map(|v| v.to_bits()).collect();
        buffer.extend([0x0000_0201u32, 0x0000_0201, 0x0000_0201, 0x0000_7F80, 0x0000_00FF, 0x0000_FF00]);
        let mut layout = vec![0u32; 80];
        (layout[52], layout[78], layout[20], layout[57], layout[16], layout[56]) = (12, 3 << 10, 36, 4, 48, 4);
        let vb = [0u64, 0, 0, buffer.as_ptr() as u64, 0, 0, 0, 0, layout.as_ptr() as u64];
        let up = |z: f32| -> Way { [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, z] };
        // The thing's bones begin at the fifth of the table: 0 rest, 1 `one` up, 2 two up.
        let table = |one: f32, other: f32| {
            let mut t = vec![up(0.0); 5 + BONES];
            (t[6], t[7], t[20]) = (up(one), up(2.0), up(other));
            t
        };
        let d = [desc(0, 0, 6, 0, 3, 0, buffer.as_ptr() as u64, 12)];
        let i = inputs(1, &d);
        let word = [2u32 << 17 | 1 << 29];
        let single = [0u64, 0, 0, word.as_ptr() as u64];
        let read_as = |skin: &[u64; 2], t: &[Way]| {
            let mut e = [0u64; 9];
            (e[0], e[1], e[2]) = (vb.as_ptr() as u64, if skin[1] == 0 { 0 } else { skin.as_ptr() as u64 }, 5);
            let mut raw = Raw::copied(i.as_ptr() as u64, false);
            raw.at_rest(e.as_ptr() as u64, false, t.as_ptr() as u64).expect("at rest");
            let s = raw.shape().unwrap_or_else(|e| panic!("{e:?}"));
            let z = s.read().expect("read").triangles[0].map(|p| p[2]);
            (s, z, poses(e.as_ptr() as u64, 1, t.as_ptr() as u64).0)
        };
        let t = table(1.0, 0.0);
        let near = |a: [f32; 3], b: [f32; 3]| (0..3).all(|k| (a[k] - b[k]).abs() < 0.01);
        assert!(near(read_as(&[single.as_ptr() as u64, 1 << 63 | 1 << 39], &t).1, [2.0; 3]), "one for all");
        assert!(near(read_as(&[0, 1 << 39], &t).1, [1.0; 3]), "the first number of each");
        let (mut s, z, now) = read_as(&[0, 0], &t);
        assert!(near(z, [1.5, 1.0, 2.0]), "{z:?}");
        assert!(!s.pose(&now), "the same");
        let other = |one: f32, far: f32| read_as(&[0, 0], &table(one, far)).2;
        assert!(!s.pose(&other(1.01, 0.0)) && !s.pose(&other(1.0, 9.0)), "a hair, and a bone it does not name");
        assert!(s.pose(&other(1.5, 0.0)) && !s.pose(&other(1.5, 0.0)));
        assert!(near(s.read().expect("read").triangles[0].map(|p| p[2]), [1.75, 1.5, 2.0]));
        // Long numbers, as a bed cover's: a bone far behind the first hundred carries it all.
        let far: Vec<u32> = REST.iter().flatten().map(|v| v.to_bits()).chain([300, 0, 0, 0, 300, 0, 0, 0, 300, 0, 0, 0, 0xFF, 0xFF, 0xFF]).collect();
        (layout[20], layout[57], layout[16], layout[56]) = (36, 16, 84, 4);
        let (vb, mut t2) = ([0u64, 0, 0, far.as_ptr() as u64, 0, 0, 0, 0, layout.as_ptr() as u64], table(1.0, 0.0));
        t2[305] = up(7.0);
        let i = inputs(1, &[desc(0, 0, 6, 0, 3, 0, far.as_ptr() as u64, 12)]);
        let mut raw = Raw::copied(i.as_ptr() as u64, false);
        let e = [vb.as_ptr() as u64, 0, 5, 0, 0, 0, 0, 0, 0u64];
        raw.at_rest(e.as_ptr() as u64, false, t2.as_ptr() as u64).expect("at rest");
        assert!(near(raw.shape().expect("shape").read().expect("read").triangles[0].map(|p| p[2]), [7.0; 3]));
        // Its further geometries name no place of their own: they follow the first one's.
        let mut two = [0u64; 27];
        (two[2], two[11], two[20]) = (0x9_0000_0005, u64::MAX, 6);
        let of = |e: &[u64]| poses(e.as_ptr() as u64, (e.len() / 9) as u32, t.as_ptr() as u64);
        assert_eq!((of(&two).1, of(&two).0.len()), (vec![Some(0), Some(0), Some(1)], 2));
        assert_eq!(of(&two[9..18]).1, [None]);
        // What is no bone's matrix leaves it at rest.
        // (With the short numbers' places again: the long ones' lie behind this buffer's end.)
        (layout[20], layout[57], layout[16], layout[56]) = (36, 4, 48, 4);
        assert!(near(read_as(&[0, 0], &table(f32::NAN, 0.0)).1, [0.0; 3]));
    }

    /// A person stands in the height of the model, no wider than one with hanging arms; a dog is one ball in its box.
    #[test]
    fn a_figure_has_the_size_of_its_model() {
        let of = |lo, hi| {
            let t = figure(&Box3 { lo, hi });
            let mut b = Box3::NONE;
            t.iter().flatten().for_each(|&p| b.add(p));
            (t, b)
        };
        let (t, b) = of([-0.8, -0.2, -1.0], [0.8, 0.25, 0.76]);
        assert_eq!(t.len() as u32, FIGURE);
        assert!(t.iter().all(|t| t[0] != t[1] && t[1] != t[2] && t[0] != t[2]));
        assert!((b.lo[2] + 1.0).abs() < 0.01 && (b.hi[2] - 0.76).abs() < 0.01, "{b:?}");
        assert!(b.hi[0] - b.lo[0] < 0.55 && b.hi[1] - b.lo[1] < 0.35);
        let (t, b) = of([-0.15, -0.5, 0.0], [0.15, 0.5, 0.7]);
        assert_eq!(t.len() as u32 * 3, FIGURE);
        assert!(b.lo[1] > -0.5 && b.hi[1] < 0.5 && b.hi[2] < 0.7 && b.hi[1] > 0.4);
        assert!(figure(&Box3::NONE).is_empty());
    }

    /// Records no real structure has: nothing of the size they name is asked for, and their triangles are counted past 32 bits.
    #[test]
    fn a_bad_record_is_refused() {
        let vb = [0f32; 9];
        let of = |d: &[[u32; 14]]| shape(inputs(0, d).as_ptr() as u64, false).map(|s| s.triangles);
        let at = vb.as_ptr() as u64;
        // 34 GB of vertices, then of long indices more than the triangles taken could have.
        assert_eq!(of(&[desc(0, 0, 6, 0, VERTICES, 0, at, 0x7FFF)]), Err(Not::Other));
        assert_eq!(of(&[desc(0, 42, 6, u32::MAX, 3, at, at, 12)]), Err(Not::Other));
        // Packed indices, whose own records say how far they go: 3 x 1,431,655,765 triangles and one are 0 in 32 bits.
        let packed = desc(0, 53, 6, u32::MAX, 3, at, at, 12);
        assert_eq!((u32::MAX / 3).wrapping_mul(3).wrapping_add(1), 0);
        assert_eq!(of(&[packed, packed, packed, desc(0, 0, 6, 0, 3, 0, at, 12)]), Err(Not::Other));
        // At the limit it is taken: 64 MB of vertices.
        assert!(!too_large(&desc(0, 0, 6, 0, 1 << 20, 0, at, 64)) && too_large(&desc(0, 0, 6, 0, 1 << 20, 0, at, 65)));
        assert_eq!(of(&[desc(0, 0, 6, 0, 3, 0, at, 12)]), Ok(1));
    }

    /// The console's packed indices: two blocks, the second's base past 16 bits, and the corners swapped.
    #[test]
    fn packed_indices_are_decoded() {
        let mut b = vec![0u8; 12 + 32 + 8 + 2 * (0x1_0004 + 128)];
        let mut put = |at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        put(0, 2);
        put(4, 2);
        put(12 + 4, 1);
        put(12 + 16, 1 << 14);
        put(12 + 16 + 4, 4);
        put(44, 0 | 1 << 7 | 2 << 14);
        put(48, 3 | 4 << 7 | 5 << 14 | 1 << 21);
        for i in 0..0x1_0004 + 128usize {
            b[52 + 2 * i..][..2].copy_from_slice(&((i % 60000) as u16).to_le_bytes());
        }
        let far = |i: u32| (0x1_0004 + i) % 60000;
        assert_eq!(packed(&b, 2, false), vec![1, 2, 3, far(3), far(4), far(5)]);
        assert_eq!(packed(&b, 5, true), vec![3, 2, 1, far(5), far(4), far(3)]);
        // The second triangle's last corner is the last thing read.
        let end = packed_end(&b[..52], 2);
        assert_eq!(end, 52 + 2 * (0x1_0004 + 6));
        assert_eq!(packed(&b[..end], 2, false), packed(&b, 2, false));
        assert_eq!(packed_end(&b[..52], 1), 52 + 2 * 4);
    }

    #[test]
    fn positions_of_the_formats() {
        let h = |v: f32| -> [u8; 2] { if v == 1.0 { 0x3C00u16 } else if v == -2.0 { 0xC000 } else { 0x3800 }.to_le_bytes() };
        let b = [h(1.0), h(-2.0), h(0.5), h(1.0)].concat();
        assert_eq!(position(10, &b, &[]), [1.0, -2.0, 0.5]);
        // Format 16: offset (1, 2, 3), any mode, scale 0.5.
        let head: Vec<u8> = [1f32.to_bits(), 2f32.to_bits(), 3f32.to_bits(), 2, 0.5f32.to_bits(), 0.5f32.to_bits(), 0.5f32.to_bits(), 0].iter().flat_map(|w| w.to_le_bytes()).collect();
        let v: Vec<u8> = [10u32 << 8 | 6, 7u32 << 16].iter().flat_map(|w| w.to_le_bytes()).collect();
        assert_eq!(position(16, &v, &head), [6.0, 5.0, 6.5]);
    }

    /// Geometries go by their number in the build, those left out counted too.
    #[test]
    fn panes_are_left_out_by_their_number() {
        let at = |z: f32| -> Vec<f32> { vec![0.0, 0.0, z, 1.0, 0.0, z, 0.0, 1.0, z] };
        let vb = [at(0.0), at(1.0), at(2.0)];
        let of = |v: &Vec<f32>| desc(0, 0, 6, 0, 3, 0, v.as_ptr() as u64, 12);
        let mut boxes = of(&vb[0]);
        boxes[0] = 1;
        let d = [of(&vb[0]), boxes, of(&vb[1]), of(&vb[2])];
        let i = inputs(4, &d);
        let s = shape(i.as_ptr() as u64, false).unwrap_or_else(|e| panic!("{e:?}"));
        let r = s.read().expect("read");
        assert_eq!((s.count, r.triangles.len()), (4, 3));
        let left = |out: &[bool]| -> Vec<f32> { r.without(out).iter().map(|t| t[0][2]).collect() };
        assert_eq!(left(&[]), [0.0, 1.0, 2.0]);
        assert_eq!(left(&[false, false, true]), [0.0, 2.0]);
        assert_eq!(left(&[true, true, true, true]), [0.0f32; 0]);
        assert_eq!((r.numbers(&[]), r.numbers(&[false, false, true])), (vec![1, 3, 4], vec![1, 4]), "with the boxes counted");
        assert!(s.about().is_none(), "plain floats have no header");
    }

    /// The box from the header holds every position the format can name.
    #[test]
    fn a_header_gives_a_box_about_its_vertices() {
        for mode in 0..3u32 {
            let mut b: Vec<u32> = vec![1f32.to_bits(), (-2f32).to_bits(), 3f32.to_bits(), mode, 1e-6f32.to_bits(), 2e-6f32.to_bits(), 1e-4f32.to_bits(), 0];
            let mut c = 12345u32;
            for _ in 0..60 {
                c = c.wrapping_mul(1664525).wrapping_add(1013904223);
                b.push(c);
            }
            b.extend([0, 0, u32::MAX, u32::MAX, u32::MAX, 0]);
            let d = [desc(0, 0, 16, 0, 33, 0, b.as_ptr() as u64 + HEADER, 8)];
            let i = inputs(4, &d);
            let s = shape(i.as_ptr() as u64, false).unwrap_or_else(|e| panic!("{e:?}"));
            let about = s.about().expect("a box");
            let t = s.read().expect("read").triangles;
            assert!(t.len() == 11 && t.iter().flatten().all(|&p| about.distance(p) < 1e-4), "{about:?}");
        }
    }
}
