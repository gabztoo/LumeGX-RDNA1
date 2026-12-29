//! Every probe's own rays (`LARP_SWRT_EVERY`) as they play: over the frames of any bench of these, in place of the trace. The whole way is that of
//! play, pass by pass, and nothing it reads is set by hand: what the rays of a frame ask for is marked by them (`world_end`), those world probes
//! are walked and told by our own fill in the next frame (`world_walk`, `world_settle`), outdoors where the word of the hour in the tree says so, which
//! `every_args` writes, then the rays, their answers, and our own filter. Only what is the title's is worked out here: which of the cells asked for
//! get a place, and the light of what a ray met. A cut goes by the rules of play: more rays for a frame, and no light seen before it.
//! `LARP_SWRT_EVERY=16`, as in play, puts them in every bench of the normal light.

use super::every::{CODE, LEVEL, met, texel_way};
use super::*;
use crate::swrt::tree;
use std::collections::BTreeMap;

const TREE: usize = 12 << 20;
/// World probes our fill walks in a frame.
const FILLED: usize = 128;
const TILES: usize = 4096;
/// The title goes on asking for a cell for so many frames after a ray did.
const ASKED: u32 = 8;
/// Of the cells asked for and lit already it takes one in so many again.
const AGAIN: usize = 16;
/// How far about the camera the tree goes.
fn reach() -> f32 {
    std::env::var("LARP_BENCH_REACH").ok().and_then(|v| v.parse().ok()).unwrap_or(24.0)
}
pub(super) fn asked() -> bool {
    crate::swrtevery::wanted() != 0
}
/// The lights a bench goes through: with the rays the normal one alone, for they are not in the other.
pub(super) fn lights() -> Vec<Way> {
    if asked() { vec![Way::Now] } else { vec![Way::Now, Way::Simple] }
}

type Cell = (usize, [i32; 3]);
/// What our passes and the title's keep from frame to frame.
struct Kept {
    tree: ID3D12Resource,
    own: ID3D12Resource,
    records: ID3D12Resource,
    marks: [ID3D12Resource; 2],
    far: ID3D12Resource,
    /// The probes' light behind the title's program, by texel of the picture.
    light: Vec<u32>,
}
pub(super) struct Play {
    made: Vec<ID3D12PipelineState>,
    world: world::Passes,
    kept: Option<Kept>,
    /// The title's table: a cell's place, the frame it was lit, and its word beside the place (room, inside a wall).
    table: BTreeMap<Cell, (usize, u32, u32)>,
    free: Vec<usize>,
    /// The cells asked for, with the frame of the last ask.
    asks: BTreeMap<Cell, u32>,
    last: Option<(V3, f32)>,
    anew: bool,
    /// The frames of the last cut, and of the last set clock.
    cut: u32,
    hour: u32,
    /// What `keep_view` had left before this frame, and its picture; and the probes' light of the frame before by pixel.
    pub(super) before: Option<(Vec<u8>, ID3D12Resource)>,
    pub(super) resolved: Option<ID3D12Resource>,
    /// Rays: met in the tree, answered by a world probe, by the picture, by none.
    pub(super) ends: [usize; 4],
    /// World probes of this frame: listed, walked, filled in rooms, filled outdoors, inside walls.
    pub(super) filled: [u32; 5],
}

/// The tree about the camera: what stands by its room, and the figure apart, which moves.
fn grown(s: &Scene, eye: V3) -> Vec<u32> {
    let of = |i: usize, lo: &V3, hi: &V3| -> usize {
        if s.figure == Some(i) {
            return s.rooms.len() + 1;
        }
        let small = (0..2).all(|k| hi[k] - lo[k] < 40.0);
        s.rooms.iter().position(|(a, b)| small && (0..3).all(|k| lo[k] < b[k] + 0.3 && hi[k] > a[k] - 0.3)).map_or(0, |r| r + 1)
    };
    let mut parts = vec![Vec::new(); s.rooms.len() + 2];
    for (i, Solid(lo, hi, _)) in s.solids.iter().enumerate() {
        let c = |k: usize| -> V3 { std::array::from_fn(|a| if k >> a & 1 == 1 { hi[a] } else { lo[a] } - eye[a]) };
        for q in [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]] {
            parts[of(i, lo, hi)].extend([[c(q[0]), c(q[1]), c(q[2])], [c(q[0]), c(q[2]), c(q[3])]]);
        }
    }
    // (Grey walls, whose back only what is inside them sees, for all of them: a run of colours before the structures.)
    let run = (crate::swrt::TOP_AT + crate::swrt::TOP_BYTES).next_multiple_of(256);
    let mut out = vec![0u32; run as usize / 4];
    out.extend([0x8000_0000u32 | 10 << 26 | 12 << 21 | 14 << 16 | 4; 256]);
    let one = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let (mut all, mut triangles) = (Vec::new(), 0);
    for (k, part) in parts.iter().enumerate().filter(|p| !p.1.is_empty()) {
        out.resize(out.len().next_multiple_of(64), 0);
        let mut w = tree::structure(part, true).expect("a tree");
        let root = w.placed(out.len() as u64 * 4);
        let moves = k == s.rooms.len() + 1;
        all.push(tree::Instance { bounds: w.bounds, into: one, root, room: if moves { 0 } else { k as u32 }, run: run as u32, mask: tree::EVERY, person: moves, car: false });
        out.extend(w.words);
        triangles += part.len() as u32;
    }
    let mut t = tree::top(&all).expect("a top level");
    let head = tree::header(t.placed(crate::swrt::TOP_AT), triangles, all.len() as u32, eye, reach());
    out[..head.len()].copy_from_slice(&head);
    out[crate::swrt::TOP_AT as usize / 4..][..t.words.len()].copy_from_slice(&t.words);
    out
}

fn mid(eye: V3, l: usize) -> V3 {
    let size = size(l);
    std::array::from_fn(|k| (eye[k] / size[k]).floor() * size[k])
}
fn size(l: usize) -> V3 {
    [LEVEL[l].0 / 16.0, LEVEL[l].0 / 16.0, LEVEL[l].1 / 16.0]
}
fn half(l: usize) -> V3 {
    [LEVEL[l].0, LEVEL[l].0, LEVEL[l].1]
}
/// A cell by its number in the world: its middle.
fn place((l, c): Cell) -> V3 {
    std::array::from_fn(|k| (c[k] as f32 + 0.5) * size(l)[k])
}
impl Play {
    pub(super) fn new(card: &Card) -> Play {
        let made = CODE.iter().map(|c| crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, c).expect("a program")).collect();
        let world = world::Passes::new(&card.device, world::STREET).expect("the programs");
        Play { made, world, kept: None, table: BTreeMap::new(), free: Vec::new(), asks: BTreeMap::new(), last: None, anew: true, cut: 0, hour: 0, before: None, resolved: None, ends: [0; 4], filled: [0; 5] }
    }
    /// The bench begins again: nothing stands from before.
    pub(super) fn afresh(&mut self) {
        (self.kept, self.last, self.anew, self.before, self.resolved) = (None, None, true, None, None);
        (self.table, self.asks, self.hour) = Default::default();
    }

    /// The title's list of this frame, and our fill over it; then the light of what those probes' rays met, as the title's program gives it.
    fn fill(&mut self, b: &Bench, eye: V3, grid: &ID3D12Resource) {
        let (card, frame) = (&b.card, b.frame);
        if self.kept.is_none() {
            self.free = (0..TILES).rev().collect();
            let zero = |n: usize| card.buffer(&vec![0u8; n]);
            self.kept = Some(Kept {
                tree: zero(TREE),
                own: zero(world::ALL_BYTES as usize),
                records: zero(TILES * 1536),
                marks: [zero(5 * 32768), zero(5 * 32768)],
                far: card.texture(2304, 576, DXGI_FORMAT_R16_FLOAT, 2, &vec![0u8; 2304 * 576 * 2], true),
                light: vec![0; 2304 * 576],
            });
        }
        let kept = self.kept.as_mut().expect("just made");
        // The tree of this frame; what the passes keep behind it stays.
        let new = bytes32(&grown(&b.scene, eye));
        assert!(new.len() < TREE - (7 << 20));
        let up = card.input(&new);
        // SAFETY: an open list; live buffers.
        unsafe { card.list.CopyBufferRegion(&kept.tree, 0, &up, 0, new.len() as u64) };
        card.run();
        // The title's: cells asked for and without a place first, then the oldest of the others.
        self.asks.retain(|_, at| frame - *at < ASKED);
        let far = |c: &Cell| { let v = along(place(*c), eye, -1.0); dot(v, v) };
        let lies = |&(l, n): &Cell| -> Option<usize> {
            let at: [i32; 3] = std::array::from_fn(|k| n[k] - (mid(eye, l)[k] / size(l)[k]).round() as i32 + 16);
            at.iter().all(|c| (0..32).contains(c)).then(|| at[2] as usize + 32 * (at[1] as usize + 32 * (at[0] as usize + 32 * l)))
        };
        let (mut due, mut again): (Vec<Cell>, Vec<Cell>) = self.asks.keys().filter(|c| lies(c).is_some()).partition(|c| !self.table.contains_key(c));
        due.sort_by(|a, b| far(a).total_cmp(&far(b)));
        again.sort_by_key(|c| self.table[c].1);
        again.truncate(self.asks.len().div_ceil(AGAIN));
        due.extend(again);
        due.truncate(TILES / 2);
        let mut list = Vec::new();
        for c in &due {
            let tile = self.table.get(c).map(|t| t.0).or_else(|| self.free.pop()).unwrap_or_else(|| {
                let oldest = *self.table.iter().min_by_key(|t| t.1.1).expect("some").0;
                self.table.remove(&oldest).expect("there").0
            });
            self.table.insert(*c, (tile, frame, 0));
            // (The number of a cell in the list: its level above, its place below.)
            let at = lies(c).expect("in the grid");
            list.extend([(c.0 as u32) << 29 | (at - c.0 * 32768) as u32, tile as u32]);
        }
        self.filled = [due.len() as u32, 0, 0, 0, 0];
        if due.is_empty() {
            return;
        }
        // Without rays of its own the title says of each of them that nothing was met: the sky all about. Then our fill.
        let sky = card.input(&bytes32(&vec![0xffff_0000u32; 384]));
        let words = |b: Vec<u8>| -> Vec<u32> { b.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect() };
        let head = words(card.read(&kept.own, 0, 72));
        // SAFETY: a live buffer.
        let gpu = |r: &ID3D12Resource| unsafe { r.GetGPUVirtualAddress() };
        let buffer = |w: &[u32]| card.buffer(&bytes32(w));
        let (items, args, told, counts) = (buffer(&list), buffer(&[due.len() as u32 * 8, 1, 1, 0]), buffer(&[0; 64]), buffer(&vec![0; TILES]));
        let (cpu, table) = card.pass.table(&card.device);
        // SAFETY: slots of our heap; live resources; an open list.
        unsafe {
            for t in list.chunks_exact(2) {
                card.list.CopyBufferRegion(&kept.records, u64::from(t[1]) * 1536, &sky, 0, 1536);
            }
            card.uav_barrier();
            world::views_of(&card.device, &card.pass, cpu, [None, None], Some(&kept.far), None);
            let views = [
                (world::ROOT_TREE, gpu(&kept.tree)),
                (world::ROOT_READ, gpu(&items)),
                (world::ROOT_READ + 1, gpu(grid)),
                (world::ROOT_READ + 2, gpu(&args)),
                (world::ROOT_WRITTEN, gpu(&kept.records)),
                (world::ROOT_WRITTEN + 1, gpu(&counts)),
                (world::ROOT_WRITTEN + 2, gpu(&kept.own)),
                (world::ROOT_WRITTEN + 3, gpu(&told)),
            ];
            // (2: the sky above rooms, 8: inside walls, 16: what a probe had is held: as in play.)
            self.world.bind(&card.list, (&card.pass.heap_of(table), table), &views, (frame, TREE as u32 | 2 | 8 | 16, self.cut, TILES as u32));
            card.list.SetComputeRoot32BitConstant(world::ROOT_CONSTANTS, due.len() as u32, world::C_LISTED);
            for (pipe, groups) in [(&self.world.clear, 2), (&self.world.walk, due.len() as u32 * 8), (&self.world.settle, due.len() as u32 * 8)] {
                card.list.SetPipelineState(pipe);
                card.list.Dispatch(groups, 1, 1);
                card.uav_barrier();
            }
        }
        card.run();
        let now = words(card.read(&kept.own, 0, 192 + FILLED as u64 * 12));
        let since = |k: usize| now[k].wrapping_sub(head[k]);
        self.filled = [since(9), since(0), since(1) - since(11), since(11), since(13)];
        // What the title makes of it: each one's room, those inside walls, and the light.
        let counts = words(card.read(&counts, 0, TILES as u64 * 4));
        for (nth, c) in due.iter().enumerate() {
            let t = self.table.get_mut(c).expect("just put");
            let row = &now[48 + nth.min(FILLED - 1) * 3..][..3];
            let room = if nth < FILLED && row[0] == t.0 as u32 && row[1] != 0 { row[2] & 0x1fff } else { 0 };
            t.2 = if counts[t.0] / 512 >= 64 { 1 << 29 } else { 0 } | room << 17;
        }
        let (s, day) = (&b.scene, b.day);
        let e5 = |v: f32| -> u32 {
            let v = v.max(1e-7);
            let e = (v.log2().floor() as i32 + 1).max(-15);
            let m = ((v / 2f32.powi(e - 9)).round() as u32).min(511);
            m | m << 9 | m << 18 | ((e + 15) as u32) << 27
        };
        let hits: Vec<(Cell, usize, Vec<u8>)> = due.iter().map(|c| (*c, self.table[c].0, card.read(&kept.records, self.table[c].0 as u64 * 1536, 1536))).collect();
        let lit: Vec<(usize, Vec<u32>)> = std::thread::scope(|t| {
            let one = |(cell, tile, hits): &(Cell, usize, Vec<u8>)| {
                let of = (0..256usize)
                    .map(|r| {
                        let (o, d) = (place(*cell), texel_way(r & 15, r >> 4));
                        let mut x = (u64::from(frame) << 32 | (*tile as u64) << 8 | r as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
                        let draw = &mut || {
                            x ^= x << 13;
                            x ^= x >> 7;
                            x ^= x << 17;
                            (x >> 40) as f32 / (1u64 << 24) as f32
                        };
                        e5(match u32::from_le_bytes(hits[r * 6..][..4].try_into().expect("four")) {
                            0 => 0.0,
                            0xffff_0000 => sky_at(d, day, s.ground, s.overcast),
                            _ => met(s, o, d, day, draw),
                        })
                    })
                    .collect::<Vec<_>>();
                (*tile, of)
            };
            let parts: Vec<_> = hits.chunks(hits.len().div_ceil(16)).map(|part| t.spawn(move || part.iter().map(one).collect::<Vec<_>>())).collect();
            parts.into_iter().flat_map(|p| p.join().expect("no panic")).collect()
        });
        for (tile, of) in lit {
            for y in 0..18usize {
                for x in 0..18usize {
                    let (mut a, mut b) = (x, y);
                    if a == 0 || a == 17 { (a, b) = (a.clamp(1, 16), 17 - b); }
                    if b == 0 || b == 17 { (a, b) = (17 - a, b.clamp(1, 16)); }
                    kept.light[((tile >> 7) * 18 + y) * 2304 + (tile & 127) * 18 + x] = of[(b - 1) * 16 + a - 1];
                }
            }
        }
    }

    /// The light of each probe, in place of the trace's, behind the bench's own frame.
    pub(super) fn frame(&mut self, b: &Bench, seen: &Seen, told: bool, c: &[u32; CONSTANTS as usize]) -> Vec<V3> {
        let card = &b.card;
        let eye: V3 = std::array::from_fn(|k| f32::from_bits(seen.eye[k]));
        // (The step of the sun says a set clock in its own frame; a cut of the camera is told as the bench tells it.)
        let clock = self.last.is_some_and(|(_, day)| (day / b.day).max(b.day / day) > 1.5);
        let fresh = std::mem::take(&mut self.anew);
        let cut = told || clock || fresh;
        if cut {
            self.cut = b.frame;
        }
        if clock {
            self.hour = b.frame;
        }
        self.last = Some((eye, b.day));
        // SAFETY: a live buffer.
        let gpu = |r: &ID3D12Resource| unsafe { r.GetGPUVirtualAddress() };
        let mut grid = vec![0u32; 0x800 / 4];
        grid[944 / 4..][..3].copy_from_slice(&eye.map(f32::to_bits));
        grid[0x408 / 4..][..2].copy_from_slice(&[32, 32]);
        for l in 0..5 {
            let m = along(mid(eye, l), eye, -1.0);
            grid[(0x410 + l * 16) / 4..][..4].copy_from_slice(&[m[0], m[1], m[2], LEVEL[l].0].map(f32::to_bits));
            grid[(0x46c + l * 16) / 4] = LEVEL[l].1.to_bits();
        }
        grid[0x72c / 4] = 5;
        let buffer = |w: &[u32]| card.buffer(&bytes32(w));
        let grid = buffer(&grid);
        self.fill(b, eye, &grid);
        let mut table = vec![u32::MAX; 5 * 32768];
        let base: Vec<[i32; 3]> = (0..5).map(|l| std::array::from_fn(|k| (mid(eye, l)[k] / size(l)[k]).round() as i32 - 16)).collect();
        for (&(l, n), &(tile, _, word)) in &self.table {
            let at: [i32; 3] = std::array::from_fn(|k| n[k] - base[l][k]);
            if at.iter().all(|c| (0..32).contains(c)) {
                table[at[2] as usize + 32 * (at[1] as usize + 32 * (at[0] as usize + 32 * l))] = tile as u32 | word;
            }
        }
        // Which of the picture's probes have all of the eight about them: their rays may end early (bit 29).
        let mut marked = seen.records.clone();
        for (i, a) in seen.at.iter().enumerate() {
            let Some((p, n)) = a else { continue };
            let from = along(*p, *n, 0.05);
            let Some(l) = (0..5).find(|&l| (0..3).all(|k| (from[k] - mid(eye, l)[k]).abs() <= half(l)[k])) else { continue };
            let mut cells = (0..8).map(|i| (l, std::array::from_fn(|k| (from[k] / size(l)[k] - 0.5).floor() as i32 + (i >> k & 1))));
            if cells.all(|c| self.table.contains_key(&c) || dot(along(place(c), from, -1.0), *n) <= 0.0) {
                marked[i * 3] |= 1 << 29;
            }
        }
        let kept = self.kept.as_ref().expect("made by the fill");
        // The tree, and what the passes bind.
        let sky = {
            // (The rays come before this frame's view is kept: they see the one before.)
            let mut now = card.read(&b.sky, 0, SKY_BYTES);
            match &self.before {
                Some((view, _)) => now[128..188].copy_from_slice(view),
                None => now[128..188].fill(0),
            }
            card.buffer(&now)
        };
        let (tree_at, own, hits, args, table_at) = (&kept.tree, &kept.own, card.buffer(&vec![0u8; title::BYTES as usize]), card.buffer(&[0u8; 256]), buffer(&table));
        let (out, flags, records) = (card.buffer(&vec![0u8; PROBES as usize * 512]), card.buffer(&vec![0u8; PROBES as usize * 4]), buffer(&marked));
        let (far, probes_light) = (&kept.far, card.texture(2304, 576, DXGI_FORMAT_R32_UINT, 4, &bytes32(&kept.light), false));
        let k = card.input(&bytes32(&[K.to_bits(), (1.0 / K).to_bits(), 1f32.to_bits(), 0]));
        let lit = title::light(&card.device).expect("a texture");
        let image = card.texture(2048, 256, DXGI_FORMAT_R32_UINT, 4, &vec![0u8; 2048 * 256 * 4], true);
        let means = card.buffer(&vec![0u8; PROBES as usize * 4]);
        let (cpu, table) = card.pass.table(&card.device);
        let at = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + (k * card.pass.step) as usize };
        let picture = self.before.as_ref().filter(|_| !cut).map(|p| &p.1);
        // SAFETY: slots of our heap; live textures.
        unsafe {
            let d = &card.device;
            d.CreateShaderResourceView(&seen.depth, Some(&srv(DXGI_FORMAT_R32_FLOAT, 0)), at(0));
            d.CreateShaderResourceView(&seen.stencil, Some(&srv(DXGI_FORMAT_R32G32_UINT, 0)), at(1));
            d.CreateUnorderedAccessView(&image, None::<&ID3D12Resource>, Some(&uav(DXGI_FORMAT_R32_UINT)), at(3));
            if let Some(p) = picture {
                d.CreateUnorderedAccessView(p, None::<&ID3D12Resource>, Some(&uav(DXGI_FORMAT_R16G16B16A16_FLOAT)), at(4));
            }
            d.CreateShaderResourceView(&seen.albedo, Some(&srv(DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, 0)), at(5));
            if let Some(p) = &self.resolved {
                d.CreateShaderResourceView(p, Some(&srv(DXGI_FORMAT_R32_UINT, 0)), at(6));
            }
            d.CreateShaderResourceView(&lit, Some(&srv(DXGI_FORMAT_R11G11B10_FLOAT, 0)), at(11));
        }
        let views = |means_at: u64| [(P_CAMERA, gpu(&seen.camera)), (P_K_NOW, gpu(&k)), (P_K_BEFORE, gpu(&k)), (P_RECORDS, gpu(&records)), (P_FLAGS, gpu(&flags)), (P_SKY, gpu(&sky)), (P_GLOBALS, gpu(&grid)), (worldcache::P_TARGET, gpu(tree_at)), (P_MEANS, means_at)];
        let rays = crate::swrtevery::rays_of(crate::swrtevery::wanted(), cut).expect("asked for").each;
        let mut c = *c;
        (c[6], c[12], c[16], c[18], c[20], c[21]) = (u32::from(picture.is_some()), INTERIOR_BITS, TILE, 1, TREE as u32, 0);
        c[24] = HY_EYE | HY_JITTER | HY_REPROJECT | HY_SCRUB | HY_LOOP;
        self.ends = [0; 4];
        for turn in 0..crate::swrtevery::turns(rays, u64::from(PROBES)) {
            c[1] = crate::swrtevery::told(rays, !cut && world::settled(u64::from(self.hour), u64::from(b.frame)), turn);
            let run = |k: usize, groups: u32| {
                // SAFETY: an open list with all bound that the programs read.
                unsafe {
                    bind(&card.list, &card.pass, table, &views(gpu(&hits)));
                    card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, c.as_ptr().cast(), 0);
                    card.list.SetComputeRoot32BitConstant(P_G4, 1 << 23, rays::G4_FILL);
                    card.list.SetComputeRootUnorderedAccessView(P_WORDS, gpu(if k == 0 { &args } else { &out }));
                    card.list.SetPipelineState(&self.made[k]);
                    card.list.Dispatch(groups, 1, 1);
                    card.uav_barrier();
                }
                card.run();
            };
            run(0, 1);
            let words = |b: Vec<u8>| -> Vec<u32> { b.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect() };
            let tiles = words(card.read(&args, 0, 4))[0];
            if tiles == 0 {
                continue;
            }
            run(1, tiles);
            if !cut {
                let (cpu, table) = card.pass.table(&card.device);
                // SAFETY: slots of our heap; live resources; an open list.
                unsafe {
                    world::views_of(&card.device, &card.pass, cpu, [None, None], None, Some((far, &probes_light)));
                    for (k, m) in kept.marks.iter().enumerate() {
                        let view = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                            Format: DXGI_FORMAT_R8_UINT,
                            ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Buffer: D3D12_BUFFER_UAV { NumElements: 5 * 32768, ..Default::default() } },
                        };
                        card.device.CreateUnorderedAccessView(m, None::<&ID3D12Resource>, Some(&view), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + k * card.pass.step as usize });
                    }
                    let views = [(world::ROOT_TREE, gpu(tree_at)), (world::ROOT_READ + 1, gpu(&grid)), (world::ROOT_READ + 3, gpu(&table_at)), (world::ROOT_WRITTEN + 2, gpu(own)), (world::ROOT_WRITTEN + 4, gpu(&hits))];
                    self.world.bind(&card.list, (&card.pass.heap_of(table), table), &views, (b.frame, TREE as u32, self.hour, 5 * 32768));
                    card.list.SetPipelineState(&self.world.end);
                    card.list.Dispatch(tiles, 1, 1);
                }
                card.uav_barrier();
                card.run();
            }
            let bytes = u64::from(tiles) * 64 * 48;
            let mut h = words(card.read(&hits, 0, bytes));
            for r in h.chunks_exact(12) {
                match r[9] {
                    1 | 5 => self.ends[0] += 1,
                    4 | 7 => self.ends[1] += 1,
                    9 | 10 => self.ends[2] += 1,
                    0 => {}
                    _ => self.ends[3] += 1,
                }
            }
            let (scene, day, frame) = (&b.scene, b.day, u64::from(b.frame));
            let f = f32::from_bits;
            std::thread::scope(|s| {
                for (i, part) in h.chunks_mut(tiles.div_ceil(16) as usize * 64 * 12).enumerate() {
                    s.spawn(move || {
                        let mut x = (frame * 1000 + i as u64 + 1 + u64::from(turn) * 100).wrapping_mul(0x9e37_79b9_7f4a_7c15);
                        let mut draw = || {
                            x ^= x << 13;
                            x ^= x >> 7;
                            x ^= x << 17;
                            (x >> 40) as f32 / (1u64 << 24) as f32
                        };
                        for r in part.chunks_exact_mut(12).filter(|r| matches!(r[9], 1 | 5)) {
                            let (o, d) = (along(eye, [f(r[0]), f(r[1]), f(r[2])], 1.0), [f(r[3]), f(r[4]), f(r[5])]);
                            let l = met(scene, along(o, d, (f(r[6]) - 0.02).max(0.0)), d, day, &mut draw);
                            r[..3].fill(l.to_bits());
                            (r[9], r[10]) = (if r[9] < 5 { 4 } else { 7 }, f(r[6]).clamp(0.03, 1000.0).to_bits());
                        }
                    });
                }
            });
            let up = card.input(&bytes32(&h));
            // SAFETY: an open list; live buffers.
            unsafe { card.list.CopyBufferRegion(&hits, 0, &up, 0, bytes) };
            card.run();
            run(2, tiles);
        }
        // What was asked for, for the title's list of the next frame.
        if !cut {
            let marks = card.read(&kept.marks[0], 0, 5 * 32768);
            for (i, _) in marks.iter().enumerate().filter(|m| *m.1 != 0) {
                let (l, at) = (i >> 15, [(i >> 10 & 31) as i32, (i >> 5 & 31) as i32, (i & 31) as i32]);
                self.asks.insert((l, std::array::from_fn(|k| at[k] + base[l][k])), b.frame);
            }
            let none = card.input(&vec![0u8; 5 * 32768]);
            // SAFETY: an open list; live buffers.
            unsafe { card.list.CopyBufferRegion(&kept.marks[0], 0, &none, 0, 5 * 32768) };
            card.run();
        }
        let back = card.made(D3D12_HEAP_TYPE_READBACK, 2048 * 256 * 4, false, D3D12_RESOURCE_STATE_COPY_DEST);
        // SAFETY: an open list with all bound that our filter reads; live resources.
        let atlas = unsafe {
            bind(&card.list, &card.pass, table, &views(gpu(&means)));
            c[1] = 0;
            (c[23], c[24]) = (1, HY_FILTER1);
            card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, c.as_ptr().cast(), 0);
            card.list.SetComputeRootUnorderedAccessView(P_WORDS, gpu(&out));
            card.list.SetPipelineState(&card.pass.filter);
            let (x, y) = probe_groups(u64::from(PROBES));
            card.list.Dispatch(x, y, 1);
            card.uav_barrier();
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&back),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT { Offset: 0, Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R32_UINT, Width: 2048, Height: 256, Depth: 1, RowPitch: 8192 } } },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION { pResource: std::mem::transmute_copy(&image), Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 } };
            card.list.ResourceBarrier(&[crate::host::transition(&image, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            card.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            card.run();
            let mut p = std::ptr::null_mut();
            back.Map(0, None, Some(&mut p)).expect("mapped");
            let all = std::slice::from_raw_parts(p.cast::<u32>(), 2048 * 256).to_vec();
            back.Unmap(0, None);
            all
        };
        // What falls on each probe: its 64 ways, each by how far up it lies.
        (0..PROBES as usize)
            .map(|p| {
                let (mut sum, mut all) = ([0.0; 3], 0.0);
                for i in 0..64 {
                    let (u, v) = (((i % 8) as f32 + 0.5) / 4.0 - 1.0, ((i / 8) as f32 + 0.5) / 4.0 - 1.0);
                    let q = 1.0 - (1.0 - ((u + v) / 2.0).abs() - ((u - v) / 2.0).abs()).abs();
                    sum = along(sum, colour_of(atlas[((p >> 8) * 8 + i / 8) * 2048 + (p & 255) * 8 + i % 8]), 1.0 - q * q);
                    all += 1.0 - q * q;
                }
                sum.map(|s| s / all)
            })
            .collect()
    }
}
