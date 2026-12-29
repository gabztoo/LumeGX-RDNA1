//! Every probe's own rays (`LARP_SWRT_EVERY`) on the card over a street, by day and by night, a man and a car in it: the passes of play, each hit's
//! light as the title's program would give it worked out here. Against the light on each probe followed to the end; before any smoothing.

use super::*;
use crate::swrt::tree;

const TREE: usize = 12 << 20;
const LISTS: u64 = SKY_BYTES - 16 - traced::LISTED as u64 * 4;
pub(super) static CODE: [&[u8]; 4] = [include_bytes!(concat!(env!("OUT_DIR"), "/every_args.dxil")), include_bytes!(concat!(env!("OUT_DIR"), "/every_walk.dxil")), include_bytes!(concat!(env!("OUT_DIR"), "/every_take.dxil")), include_bytes!(concat!(env!("OUT_DIR"), "/every_keep.dxil"))];

fn words(b: &[u8]) -> Vec<u32> {
    b.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
}
/// The tree of what the scene holds, about the camera, whole to 24 m; without its bodies (`bodies`: with them).
pub(super) fn grown(s: &Scene, eye: V3, bodies: bool) -> Vec<u32> {
    let mut all = Vec::new();
    for (i, Solid(lo, hi, _)) in s.solids.iter().enumerate() {
        if s.figure == Some(i) && !bodies {
            continue;
        }
        let c = |k: usize| -> V3 { std::array::from_fn(|a| if k >> a & 1 == 1 { hi[a] } else { lo[a] } - eye[a]) };
        for q in [[0, 1, 3, 2], [4, 6, 7, 5], [0, 4, 5, 1], [2, 3, 7, 6], [0, 2, 6, 4], [1, 5, 7, 3]] {
            all.extend([[c(q[0]), c(q[1]), c(q[2])], [c(q[0]), c(q[2]), c(q[3])]]);
        }
    }
    let mut w = tree::structure(&all, true).expect("a tree");
    let begins = (crate::swrt::TOP_AT + crate::swrt::TOP_BYTES).next_multiple_of(256);
    let root = w.placed(begins);
    let one = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let mut t = tree::top(&[tree::Instance { bounds: w.bounds, into: one, root, room: 0, run: 0, mask: tree::EVERY, person: false, car: false }]).expect("a top level");
    let head = tree::header(t.placed(crate::swrt::TOP_AT), all.len() as u32, 1, eye, 24.0);
    let mut out = vec![0u32; begins as usize / 4];
    out[..head.len()].copy_from_slice(&head);
    out[crate::swrt::TOP_AT as usize / 4..][..t.words.len()].copy_from_slice(&t.words);
    out.extend(w.words);
    out
}
/// What a surface a ray meets sends back: its light straight from lamps and sun, and the bounce behind it, of which the title's cache has the mean.
pub(super) fn met(s: &Scene, o: V3, d: V3, day: f32, draw: &mut dyn FnMut() -> f32) -> f32 {
    let Some((t, m, rho, i)) = hit(&s.solids, o, d) else { return 0.0 };
    let at = along(o, d, t);
    let mut l = rho * s.direct(at, m, day) + s.glows(i);
    for _ in 0..4 {
        let (mut o, mut n, mut part) = (along(at, m, 0.01), m, rho / 4.0);
        for _ in 0..3 {
            let (z, a) = (2.0 * draw() - 1.0, draw() * std::f32::consts::TAU);
            let r = (1.0 - z * z).max(0.0).sqrt();
            let mut d = [r * a.cos(), r * a.sin(), z];
            if dot(d, n) < 0.0 {
                d = d.map(|v| -v);
            }
            part *= 2.0 * dot(d, n);
            let Some((t, m, rho, i)) = hit(&s.solids, o, d) else {
                l += part * sky_at(d, day, s.ground, s.overcast);
                break;
            };
            let p = along(o, d, t);
            l += part * (rho * s.direct(p, m, day) + s.glows(i));
            part *= rho;
            (o, n) = (along(p, m, 0.01), m);
        }
    }
    l
}

/// The title's world probes about the camera as they would stand: those its own rays of the probes in view ask for, each with the light and the
/// distance of 256 ways followed through the scene.
struct Filled {
    grid: ID3D12Resource,
    table: ID3D12Resource,
    own: ID3D12Resource,
    far: ID3D12Resource,
    light: ID3D12Resource,
    count: usize,
}
pub(super) const LEVEL: [(f32, f32); 5] = [(16.0, 16.0), (32.0, 32.0), (64.0, 32.0), (128.0, 32.0), (256.0, 64.0)];
pub(super) fn texel_way(x: usize, y: usize) -> V3 {
    let [x, y] = [x, y].map(|k| (k as f32 + 0.5) * 0.125 - 1.0);
    let d = 1.0 - x.abs() - y.abs();
    let r = 1.0 - d.abs();
    let turn = if r > 0.0 { std::f32::consts::FRAC_PI_4 * ((y.abs() - x.abs()) / r + 1.0) } else { 0.0 };
    let k = r * (2.0 - r * r).sqrt();
    [turn.cos().abs().copysign(x) * k, turn.sin().abs().copysign(y) * k, (1.0 - r * r).abs().copysign(d)]
}
/// `reach`: how far about the camera there is something to meet; a way that leaves that has the sky if it is steep and nothing if it is not,
/// as our own fill has it outdoors; below 0: as far, and every way above the level has the sky. Without end every way has what is there.
/// `least`: from how far up on (of 1) it has the sky, in the place of that.
fn filled(b: &Bench, day: f32, seen: &Seen, eye: V3, reach: f32, least: Option<f32>) -> Filled {
    let (s, day, whole, steep, reach) = (&b.scene, day, reach == f32::MAX, least.unwrap_or(if reach < 0.0 { 0.0 } else { 0.5 }), reach.abs());
    let size = |l: usize| -> V3 { [LEVEL[l].0 / 16.0, LEVEL[l].0 / 16.0, LEVEL[l].1 / 16.0] };
    // (Each level's middle lies on the corners of its cells.)
    let mid = |l: usize| -> V3 { std::array::from_fn(|k| (eye[k] / size(l)[k]).floor() * size(l)[k] - eye[k]) };
    let half = |l: usize| -> V3 { [LEVEL[l].0, LEVEL[l].0, LEVEL[l].1] };
    let place = |l: usize, c: [i32; 3]| -> V3 { std::array::from_fn(|k| eye[k] + mid(l)[k] - half(l)[k] + (c[k] as f32 + 0.5) * size(l)[k]) };
    let mut cells = std::collections::BTreeSet::new();
    for (p, n) in seen.at.iter().flatten() {
        let from = along(along(*p, *n, 0.05), eye, -1.0);
        let Some(l) = (0..5).find(|&l| (0..3).all(|k| (from[k] - mid(l)[k]).abs() <= half(l)[k])) else { continue };
        for i in 0..8 {
            let c: [i32; 3] = std::array::from_fn(|k| ((from[k] - mid(l)[k] + half(l)[k]) / size(l)[k] - 0.5).floor() as i32 + (i >> k & 1));
            if c.iter().all(|c| (0..32).contains(c)) && dot(along(place(l, c), along(*p, *n, 0.05), -1.0), *n) > 0.0 {
                cells.insert((l, c));
            }
        }
    }
    let cells: Vec<(usize, [i32; 3])> = cells.into_iter().take(4096).collect();
    let within = |x: V3| s.solids.iter().any(|Solid(lo, hi, _)| (0..3).all(|k| (lo[k]..hi[k]).contains(&x[k])));
    let (mut table, mut own) = (vec![u32::MAX; 5 * 32768], vec![0u32; (12480 + 128 * 16 + 128 * 256 * 12 + 4096 * 32 + 64) / 4]);
    let tags = (12480 + 128 * 16 + 128 * 256 * 12) / 4;
    for (tile, &(l, c)) in cells.iter().enumerate() {
        let x = place(l, c);
        table[c[2] as usize + 32 * (c[1] as usize + 32 * (c[0] as usize + 32 * l))] = tile as u32 | if within(x) { 1 << 29 } else { 0 };
        let at: [i32; 3] = std::array::from_fn(|k| (x[k] / size(l)[k]).floor() as i32);
        let name = 1u32 << 31 | (l as u32) << 28 | (at[0] as u32 & 1023) << 18 | (at[1] as u32 & 1023) << 8 | (at[2] as u32 & 255);
        let set = tags + ((name.wrapping_mul(0x9e37_79b1) >> 20) & 4095) as usize * 8;
        if let Some(k) = (0..4).find(|k| own[set + k * 2] == 0) {
            (own[set + k * 2], own[set + k * 2 + 1]) = (name, 1);
        }
    }
    let each = cells.len().div_ceil(16);
    let rays: Vec<Vec<(f32, f32)>> = std::thread::scope(|t| {
        let parts: Vec<_> = cells
            .chunks(each)
            .enumerate()
            .map(|(i, part)| {
                t.spawn(move || {
                    // (Each way has draws of its own: another reach leaves those of the others as they are.)
                    let one = |o: V3, d: V3, seed: u64| {
                        let mut x = (seed + 77).wrapping_mul(0x9e37_79b9_7f4a_7c15);
                        let draw = &mut || {
                            x ^= x << 13;
                            x ^= x >> 7;
                            x ^= x << 17;
                            (x >> 40) as f32 / (1u64 << 24) as f32
                        };
                        // (Where the way leaves the tree.)
                        let v = along(o, eye, -1.0);
                        let (half, over) = (dot(v, d), dot(v, v) - reach * reach);
                        let ends = if whole { f32::MAX } else if over > 0.0 { 0.0 } else { (half * half - over).sqrt() - half };
                        match hit(&s.solids, o, d) {
                            Some((far, ..)) if far <= ends => (met(s, o, d, day, draw), far),
                            None if whole => (sky_at(d, day, s.ground, s.overcast), 10000.0),
                            _ if d[2] > steep => (sky_at(d, day, s.ground, s.overcast), 10000.0),
                            _ => (0.0, ends),
                        }
                    };
                    part.iter().enumerate().map(|(k, &(l, c))| (0..256).map(|r| one(place(l, c), texel_way(r & 15, r >> 4), ((i * each + k) * 256 + r) as u64)).collect::<Vec<_>>()).collect::<Vec<_>>()
                })
            })
            .collect();
        parts.into_iter().flat_map(|p| p.join().expect("no panic")).collect()
    });
    // How far off what the world probes see beyond the 24 m stands, and how much of their light it is.
    if whole {
        let (mut by, mut all) = ([0.0f32; 7], 0.0f32);
        for (&(l, c), rays) in cells.iter().zip(&rays) {
            for (r, &(light, far)) in rays.iter().enumerate() {
                let end = along(along(place(l, c), texel_way(r & 15, r >> 4), far.min(1e4)), eye, -1.0);
                let away = dot(end, end).sqrt();
                let k = if far >= 9999.0 { 6 } else { [24.0, 32.0, 48.0, 64.0, 127.0].iter().position(|m| away < *m).unwrap_or(5) };
                by[k] += light;
                all += light;
            }
        }
        println!("  the world probes' light by how far from the camera it comes from: to 24 m {:.0} %, 32 m {:.0}, 48 m {:.0}, 64 m {:.0}, 127 m {:.0}, farther {:.0}, the sky {:.0}", by[0] / all * 100.0, by[1] / all * 100.0, by[2] / all * 100.0, by[3] / all * 100.0, by[4] / all * 100.0, by[5] / all * 100.0, by[6] / all * 100.0);
    }
    let e5 = |v: f32| -> u32 {
        let v = v.max(1e-7);
        let e = (v.log2().floor() as i32 + 1).max(-15);
        let m = ((v / 2f32.powi(e - 9)).round() as u32).min(511);
        m | m << 9 | m << 18 | ((e + 15) as u32) << 27
    };
    let (mut far, mut light) = (vec![0u8; 2304 * 576 * 2], vec![0u32; 2304 * 576]);
    for (tile, rays) in rays.iter().enumerate() {
        for y in 0..18usize {
            for x in 0..18usize {
                // (The border: whose ray it is.)
                let (mut a, mut b) = (x, y);
                if a == 0 || a == 17 { (a, b) = (a.clamp(1, 16), 17 - b); }
                if b == 0 || b == 17 { (a, b) = (17 - a, b.clamp(1, 16)); }
                let (l, t) = rays[(b - 1) * 16 + a - 1];
                let at = ((tile >> 7) * 18 + y) * 2304 + (tile & 127) * 18 + x;
                light[at] = e5(l);
                far[at * 2..at * 2 + 2].copy_from_slice(&half_bits(t).to_le_bytes());
            }
        }
    }
    let mut grid = vec![0u32; 0x800 / 4];
    grid[944 / 4..][..3].copy_from_slice(&eye.map(f32::to_bits));
    grid[0x408 / 4..][..2].copy_from_slice(&[32, 32]);
    for l in 0..5 {
        let m = mid(l);
        grid[(0x410 + l * 16) / 4..][..4].copy_from_slice(&[m[0], m[1], m[2], LEVEL[l].0].map(f32::to_bits));
        grid[(0x46c + l * 16) / 4] = LEVEL[l].1.to_bits();
    }
    grid[0x72c / 4] = 5;
    let card = &b.card;
    Filled {
        grid: card.buffer(&bytes32(&grid)),
        table: card.buffer(&bytes32(&table)),
        own: card.buffer(&bytes32(&own)),
        far: card.texture(2304, 576, DXGI_FORMAT_R16_FLOAT, 2, &far, false),
        light: card.texture(2304, 576, DXGI_FORMAT_R32_UINT, 4, &bytes32(&light), false),
        count: cells.len(),
    }
}

struct Every {
    b: Bench,
    made: Vec<ID3D12PipelineState>,
    rays: u32,
    bodies: bool,
    /// A ray that left the tree has the sky there is (as the title's answer for a miss would say), or none.
    sky: bool,
    /// Or what the title's world probes say (`world_end`), and how far about the camera these saw.
    probes: Option<(world::Passes, f32)>,
    /// From how far up what leaves that has the sky (None: as it says there).
    least: Option<f32>,
    /// The world probes were lit at another hour than it is, and the frame the clock was set in as the programs are told (0: they are not told;
    /// the probes were lit in frame 1).
    hour: Option<(f32, u32)>,
    filled: Option<Filled>,
    ms: [f64; 2],
    ends: [u32; 4],
    /// Rays that took a world probe's light, and those that met nothing and found none.
    told: [u32; 2],
    /// Behind the rays the title's own filter, at so bright an exposure.
    filter: Option<(filter::TitleFilter, f32)>,
    /// Or our own, as the probes' light goes through it in play.
    ours: bool,
}
impl Every {
    /// A frame behind the bench's own, which gives the picture kept of the last one: the light on each probe.
    fn go(&mut self, seen: &Seen, eye: V3) -> Vec<f32> {
        self.b.go(seen, false);
        let b = &self.b;
        let card = &b.card;
        // SAFETY: a live buffer.
        let gpu = |r: &ID3D12Resource| unsafe { r.GetGPUVirtualAddress() };
        // With the title's world probes its rays end after the length it gives them: the mark in a probe's record says so (bit 29).
        if let Some((_, reach)) = &self.probes {
            let reach = *reach;
            self.filled.get_or_insert_with(|| filled(b, self.hour.map_or(b.day, |h| h.0), seen, eye, reach, self.least));
        }
        let short = self.filled.is_some() && self.hour.is_none_or(|h| h.1 == 0);
        let marked: Vec<u32> = seen.records.iter().enumerate().map(|(i, w)| if short && i % 3 == 0 { w | 1 << 29 } else { *w }).collect();
        let mut bytes = bytes32(&grown(&b.scene, eye, self.bodies));
        bytes.resize(TREE, 0);
        let (tree_at, hits, args) = (card.buffer(&bytes), card.buffer(&vec![0u8; title::BYTES as usize]), card.buffer(&[0u8; 256]));
        let (out, flags, records) = (card.buffer(&vec![0u8; PROBES as usize * 512]), card.buffer(&vec![0u8; PROBES as usize * 4]), card.buffer(&bytes32(&marked)));
        let k = card.input(&bytes32(&[K.to_bits(), (1.0 / K).to_bits(), 1f32.to_bits(), 0]));
        let light = title::light(&card.device).expect("a texture");
        let (cpu, table) = card.pass.table(&card.device);
        let at = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + (k * card.pass.step) as usize };
        // SAFETY: slots of our heap; live textures.
        unsafe {
            card.device.CreateShaderResourceView(&seen.depth, Some(&srv(DXGI_FORMAT_R32_FLOAT, 0)), at(0));
            card.device.CreateShaderResourceView(&seen.stencil, Some(&srv(DXGI_FORMAT_R32G32_UINT, 0)), at(1));
            card.device.CreateShaderResourceView(&seen.albedo, Some(&srv(DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, 0)), at(5));
            card.device.CreateShaderResourceView(&light, Some(&srv(DXGI_FORMAT_R11G11B10_FLOAT, 0)), at(11));
        }
        let views = [(P_CAMERA, gpu(&seen.camera)), (P_K_NOW, gpu(&k)), (P_K_BEFORE, gpu(&k)), (P_RECORDS, gpu(&records)), (P_FLAGS, gpu(&flags)), (P_SKY, gpu(&b.sky)), (P_GLOBALS, gpu(self.filled.as_ref().map_or(&seen.globals, |f| &f.grid))), (worldcache::P_TARGET, gpu(&tree_at)), (P_MEANS, gpu(&hits))];
        let run = |k: usize, groups: u32| -> f64 {
            // SAFETY: an open list with all bound that the programs read.
            unsafe {
                let mut made: Option<ID3D12QueryHeap> = None;
                card.device.CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2, NodeMask: 0 }, &mut made).expect("queries");
                let queries = made.expect("queries");
                let stamps = card.made(D3D12_HEAP_TYPE_READBACK, 16, false, D3D12_RESOURCE_STATE_COPY_DEST);
                bind(&card.list, &card.pass, table, &views);
                let mut c = [0u32; CONSTANTS as usize];
                (c[0], c[1], c[2], c[3], c[4], c[5], c[7], c[12], c[16], c[18], c[20]) = (b.frame, crate::swrtevery::told(self.rays, short, 0), W, H, PROBES, PROBES, 1, INTERIOR_BITS, TILE, 1, TREE as u32);
                // (No picture of the frame before: what is on screen here is in the tree but for the bodies.)
                (c[8], c[9], c[24], c[27]) = (STEPS, REACH.to_bits(), HY_EYE | HY_JITTER, 1f32.to_bits());
                card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, c.as_ptr().cast(), 0);
                card.list.SetComputeRoot32BitConstant(P_G4, 1 << 23, rays::G4_FILL);
                card.list.SetComputeRootUnorderedAccessView(P_WORDS, gpu(if k == 0 { &args } else { &out }));
                card.list.SetPipelineState(&self.made[k]);
                card.list.EndQuery(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 0);
                card.list.Dispatch(groups, 1, 1);
                card.uav_barrier();
                card.list.EndQuery(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 1);
                card.list.ResolveQueryData(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &stamps, 0);
                card.run();
                let mut p = std::ptr::null_mut();
                stamps.Map(0, None, Some(&mut p)).expect("mapped");
                let t = std::slice::from_raw_parts(p.cast::<u64>(), 2);
                let ms = t[1].wrapping_sub(t[0]) as f64 * 1000.0 / card.queue.GetTimestampFrequency().expect("a clock") as f64;
                stamps.Unmap(0, None);
                ms
            }
        };
        run(0, 1);
        let tiles = words(&card.read(&args, 0, 4))[0];
        let walk = run(1, tiles);
        let bytes = u64::from(tiles) * 64 * 48;
        if let (Some((t, _)), Some(f)) = (&self.probes, &self.filled) {
            let (cpu, table) = card.pass.table(&card.device);
            // SAFETY: slots of our heap; live resources; an open list.
            unsafe {
                world::views_of(&card.device, &card.pass, cpu, [None, None], None, Some((&f.far, &f.light)));
                let views = [(world::ROOT_TREE, gpu(&tree_at)), (world::ROOT_READ + 1, gpu(&f.grid)), (world::ROOT_READ + 3, gpu(&f.table)), (world::ROOT_WRITTEN + 2, gpu(&f.own)), (world::ROOT_WRITTEN + 4, gpu(&hits))];
                t.bind(&card.list, (&card.pass.heap_of(table), table), &views, (b.frame, TREE as u32, self.hour.map_or(0, |h| h.1), 5 * 32768));
                card.list.SetPipelineState(&t.end);
                card.list.Dispatch(tiles, 1, 1);
            }
            card.uav_barrier();
            card.run();
        }
        let mut h = words(&card.read(&hits, 0, bytes));
        let count = |c: &[u32]| h.chunks_exact(12).filter(|r| c.contains(&r[9])).count() as u32;
        self.ends = [count(&[1, 5]), count(&[2, 6]), count(&[3, 8]), count(&[9, 10])];
        self.told = [count(&[4, 7]), self.ends[1]];
        let (scene, day, frame, sky) = (&b.scene, b.day, u64::from(b.frame), self.sky);
        let f = f32::from_bits;
        std::thread::scope(|s| {
            for (i, part) in h.chunks_mut(tiles.div_ceil(12) as usize * 64 * 12).enumerate() {
                s.spawn(move || {
                    let mut x = (frame * 1000 + i as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
                    let mut draw = || {
                        x ^= x << 13;
                        x ^= x >> 7;
                        x ^= x << 17;
                        (x >> 40) as f32 / (1u64 << 24) as f32
                    };
                    for r in part.chunks_exact_mut(12) {
                        let (o, d) = (along(eye, [f(r[0]), f(r[1]), f(r[2])], 1.0), [f(r[3]), f(r[4]), f(r[5])]);
                        let l = match r[9] {
                            1 | 5 => met(scene, along(o, d, (f(r[6]) - 0.02).max(0.0)), d, day, &mut draw),
                            2 | 6 if sky => hit(&scene.solids, o, d).map_or_else(|| sky_at(d, day, scene.ground, scene.overcast), |_| met(scene, o, d, day, &mut draw)),
                            _ => continue,
                        };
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
        self.ms = [walk, run(if self.filter.is_some() { 3 } else { 2 }, tiles)];
        // What falls on each probe: its 64 ways, each by how far up it lies.
        let got: Vec<V3> = match &mut self.filter {
            None if self.ours => {
                let (image, means) = (card.texture(2048, 256, DXGI_FORMAT_R32_UINT, 4, &vec![0u8; 2048 * 256 * 4], true), card.buffer(&vec![0u8; PROBES as usize * 4]));
                let back = card.made(D3D12_HEAP_TYPE_READBACK, 2048 * 256 * 4, false, D3D12_RESOURCE_STATE_COPY_DEST);
                let mut views = views.to_vec();
                views.iter_mut().filter(|v| v.0 == P_MEANS).for_each(|v| v.1 = gpu(&means));
                views.push((P_WORDS, gpu(&out)));
                // SAFETY: a slot of our heap; live resources; an open list with all bound that the program reads.
                unsafe {
                    card.device.CreateUnorderedAccessView(&image, None::<&ID3D12Resource>, Some(&uav(DXGI_FORMAT_R32_UINT)), at(3));
                    bind(&card.list, &card.pass, table, &views);
                    let mut c = [0u32; CONSTANTS as usize];
                    (c[0], c[2], c[3], c[4], c[5], c[7], c[12], c[16], c[23], c[24]) = (b.frame, W, H, PROBES, PROBES, 1, INTERIOR_BITS, TILE, 1, HY_FILTER1);
                    card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, c.as_ptr().cast(), 0);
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
                    let turn = |a, b| card.list.ResourceBarrier(&[crate::host::transition(&image, a, b)]);
                    turn(D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE);
                    card.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
                    card.run();
                    let mut p = std::ptr::null_mut();
                    back.Map(0, None, Some(&mut p)).expect("mapped");
                    let all = std::slice::from_raw_parts(p.cast::<u32>(), 2048 * 256);
                    let got = (0..PROBES as usize * 64).map(|i| colour_of(all[(((i / 64) >> 8) * 8 + i % 64 / 8) * 2048 + ((i / 64) & 255) * 8 + i % 8])).collect();
                    back.Unmap(0, None);
                    got
                }
            }
            Some((filter, exposure)) => filter.frame(card, (&seen.records, &seen.camera_words), gpu(&out), self.rays, *exposure),
            None => words(&card.read(&out, 0, u64::from(PROBES) * 512)).chunks_exact(2).map(|w| colour_of(w[0])).collect(),
        };
        (0..PROBES as usize)
            .map(|p| {
                let (mut sum, mut all) = (0.0, 0.0);
                for i in 0..64 {
                    let (u, v) = (((i % 8) as f32 + 0.5) / 4.0 - 1.0, ((i / 8) as f32 + 0.5) / 4.0 - 1.0);
                    let q = 1.0 - (1.0 - ((u + v) / 2.0).abs() - ((u - v) / 2.0).abs()).abs();
                    sum += (1.0 - q * q) * dot(got[p * 64 + i], [0.2126, 0.7152, 0.0722]);
                    all += 1.0 - q * q;
                }
                sum / all
            })
            .collect()
    }
}
fn ev(a: f32, b: f32) -> f32 {
    (a.max(1e-7) / b.max(1e-7)).log2()
}

fn body(mut s: Scene, lo: V3, hi: V3) -> Scene {
    s.figure = Some(s.solids.len());
    s.solids.push(Solid(lo, hi, 0.25));
    s
}
fn man() -> Scene {
    body(Scene { lamp: Some(([-2.0, 1.5, 3.0], 20.0)), ..scene() }, [-1.25, 0.85, 0.1], [-0.75, 1.15, 1.85])
}
fn car() -> Scene {
    let mut s = Scene { solids: vec![Solid([-300.0, -300.0, -1.0], [300.0, 300.0, 0.1], 0.3)], ..Default::default() };
    for i in -2..4 {
        let at = 25.0 * i as f32;
        s.solids.push(Solid([7.2, at + 0.2, 0.0], [12.0, at + 18.3, 7.2], 0.4));
        s.solids.push(Solid([-13.0, at + 6.2, 0.0], [-7.3, at + 22.3, 5.2], 0.5));
        s.lamps.push(([5.6, at + 3.1, 5.0], 40.0));
    }
    body(s, [-1.9, 8.0, 0.35], [-0.1, 12.5, 1.55])
}
/// A man in the long shade of a house, the ground beside it in the sun.
fn shade() -> Scene {
    let solids = vec![
        Solid([-300.0, -300.0, -1.0], [300.0, 300.0, 0.1], 0.3),
        Solid([-3.6, 6.3, 0.0], [12.0, 14.0, 7.2], 0.4),
        Solid([3.2, -14.0, 0.0], [9.0, 6.3, 5.2], 0.5),
        Solid([-16.0, -20.0, 0.0], [-11.2, 20.0, 5.2], 0.5),
    ];
    body(Scene { solids, ..Default::default() }, [-1.25, 0.85, 0.1], [-0.75, 1.15, 1.85])
}
const SCENES: [(&str, fn() -> Scene, V3); 2] = [("a man by a lamp", man, [-1.0, -2.0, 1.7]), ("a car on a road", car, [-1.0, 3.0, 2.0])];

/// A street six metres wide between fronts of twenty, a hundred and fifty metres either way; `roof`: a passage of a hundred and twenty with a
/// roof over it at four metres. No lamps: what light there is comes from the sky and the sun.
fn between_fronts(roof: bool) -> Scene {
    let mut s = Scene { solids: vec![Solid([-300.0, -300.0, -1.0], [300.0, 300.0, 0.1], 0.3)], ..Default::default() };
    s.solids.push(Solid([2.1, -150.0, 0.0], [12.0, 150.0, 20.0], 0.4));
    s.solids.push(Solid([-14.0, -150.0, 0.0], [-4.1, 150.0, 20.0], 0.5));
    if roof {
        s.solids.push(Solid([-4.1, -60.0, 4.1], [2.1, 60.0, 5.0], 0.4));
    }
    body(s, [-1.9, 8.0, 0.35], [-0.1, 12.5, 1.55])
}

/// From how far up on what leaves the 24 m is taken for the sky by day: from the level, and from steeper, against what is there. On the open
/// road the low sky is missing when it begins too high; between tall fronts and under a roof there is none, and it leaks in when it begins
/// too low. Told; judged is the level, which is what the programs have by day.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::every"]
fn by_day_the_sky_begins_at_the_level() {
    let mut bad = Vec::new();
    let scenes: [(&str, fn() -> Scene, V3); 3] = [("a car on a road", car, [-1.0, 3.0, 2.0]), ("between tall fronts", || between_fronts(false), [-1.0, 3.0, 2.0]), ("a covered passage", || between_fronts(true), [-1.0, 3.0, 2.0])];
    for (name, of, eye) in scenes {
        if std::env::var("LARP_BENCH_ONLY").is_ok_and(|v| !name.contains(&v)) {
            continue;
        }
        let seen = Bench::of(Way::Now, 1.0, of()).look(eye, 90.0);
        let scene = of();
        let on: [Vec<usize>; 2] = [false, true].map(|wall| (0..PROBES as usize).filter(|&p| seen.at[p].is_some_and(|(x, n)| { let v = along(x, eye, -1.0); dot(v, v) < 24.0 * 24.0 && (n[2] < 0.5) == wall })).step_by(5).collect());
        let want = on.each_ref().map(|on| {
            let (scene, at) = (&scene, &seen.at);
            std::thread::scope(|s| {
                let parts: Vec<_> = on.chunks(on.len().div_ceil(12)).map(|c| s.spawn(move || c.iter().map(|&p| at[p].map_or(0.0, |(x, n)| scene.truth(x, n, 1.0))).sum::<f32>())).collect();
                parts.into_iter().map(|p| p.join().expect("no panic")).sum::<f32>()
            })
        });
        println!("{name}, by day");
        for (reach, least) in [(f32::MAX, 0.0f32), (24.0, 0.0), (24.0, 0.09), (24.0, 0.17), (24.0, 0.26), (24.0, 0.34), (24.0, 0.5)] {
            let b = Bench::of(Way::Now, 1.0, of());
            let made = CODE.iter().map(|c| crate::pipeline::ours_compute(&b.card.device, &b.card.pass.root, &b.card.pass.root_bytes, c).expect("a program")).collect();
            let seen = b.look(eye, 90.0);
            let probes = Some((world::Passes::new(&b.card.device, world::STREET).expect("the programs"), reach));
            let mut e = Every { b, made, rays: 64, bodies: true, sky: false, probes, least: Some(least), hour: None, filled: None, ms: [0.0; 2], ends: [0; 4], told: [0; 2], filter: None, ours: false };
            let got = e.go(&seen, eye);
            let off: [f32; 2] = std::array::from_fn(|g| ev(on[g].iter().map(|&p| got[p]).sum(), want[g]));
            println!("  {}: ground {:+.2}, walls {:+.2}", if reach == f32::MAX { "all there is".to_owned() } else { format!("24 m, the sky from {:.0} degrees up", least.asin().to_degrees()) }, off[0], off[1]);
            if reach != f32::MAX && least == 0.0 && off.iter().any(|o| o.abs() > 0.3) {
                bad.push(format!("{name}: {off:+.2?}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// From day into night in the same place, by the clock alone: the world probes there were lit by day. Told of it none of them answers, and the
/// street is no brighter than one without any; not told, the day's light stays in it.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::every"]
fn a_set_clock_leaves_no_day_in_the_street() {
    const NIGHT: f32 = 0.000_01;
    let eye = [-1.0, 3.0, 2.0];
    let level = |probes: bool, hour: Option<(f32, u32)>| {
        let b = Bench::of(Way::Now, NIGHT, car());
        let made = CODE.iter().map(|c| crate::pipeline::ours_compute(&b.card.device, &b.card.pass.root, &b.card.pass.root_bytes, c).expect("a program")).collect();
        let seen = b.look(eye, 90.0);
        let probes = probes.then(|| (world::Passes::new(&b.card.device, world::STREET).expect("the programs"), 24.0));
        let mut e = Every { b, made, rays: 64, bodies: true, sky: false, probes, least: None, hour, filled: None, ms: [0.0; 2], ends: [0; 4], told: [0; 2], filter: None, ours: false };
        let got = e.go(&seen, eye);
        let on: Vec<f32> = seen.at.iter().zip(&got).filter(|a| a.0.is_some()).map(|a| *a.1).collect();
        (on.iter().sum::<f32>() / on.len() as f32, e.told[0])
    };
    let (none, night, stale, told) = (level(false, None), level(true, None), level(true, Some((1.0, 0))), level(true, Some((1.0, 2))));
    println!("the street by night: {:.4} without world probes, {:.4} with those of the night; with the day's {:+.2} EV off that, and {:+.2} told of the hour ({} and {} rays took theirs)", none.0, night.0, ev(stale.0, night.0), ev(told.0, night.0), stale.1, told.1);
    assert!(ev(stale.0, night.0) > 1.0, "the fault does not show");
    assert_eq!(told.1, 0, "light of another hour");
    assert!(ev(told.0, none.0).abs() < 0.05);
}

/// At rest for 16 frames, by day and by night, on a pavement with a man and on a road with a car: each group's level in single frames and over all
/// 16, how far single probes are off, and what the walk took. Judged: no frame's level is more than 0.3 stop off with the bodies in the tree and
/// the rays that leave it answered. (That answer is of every solid there is, also far ones: the best a far answer can be.)
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::every"]
fn every_probe_has_the_light_that_falls_on_it() {
    let mut bad = Vec::new();
    for (name, of, eye) in SCENES {
        for day in [0.000_01f32, 1.0] {
            // (`LARP_BENCH_ONLY`: one of the four, by a word of its name and `night` or `day`.)
            if std::env::var("LARP_BENCH_ONLY").is_ok_and(|v| !v.split(' ').all(|w| format!("{name} {}", if day == 1.0 { "day" } else { "night" }).contains(w))) {
                continue;
            }
            let made = |b: &Bench| CODE.iter().map(|c| crate::pipeline::ours_compute(&b.card.device, &b.card.pass.root, &b.card.pass.root_bytes, c).expect("a program")).collect::<Vec<_>>();
            // (Each row starts from nothing: its first frame is the first after a cut.)
            let anew = |rays, bodies, sky| {
                let b = Bench::of(Way::Now, day, of());
                let made = made(&b);
                let seen = b.look(eye, 90.0);
                (Every { b, made, rays, bodies, sky, probes: None, least: None, hour: None, filled: None, ms: [0.0; 2], ends: [0; 4], told: [0; 2], filter: None, ours: false }, seen)
            };
            let (e, seen) = anew(16, false, true);
            let solid = &e.b.scene.solids[e.b.scene.figure.expect("a body")];
            let (lo, hi) = (solid.0, solid.1);
            let group = |p: usize| -> Option<usize> {
                let (x, n) = seen.at[p]?;
                let v = along(x, eye, -1.0);
                (dot(v, v) < 24.0 * 24.0).then(|| if (0..3).all(|k| (lo[k] - 0.01..hi[k] + 0.01).contains(&x[k])) { 2 } else { usize::from(n[2] < 0.5) })
            };
            let of_group: [Vec<usize>; 3] = std::array::from_fn(|g| (0..PROBES as usize).filter(|&p| group(p) == Some(g)).collect());
            let want: Vec<f32> = std::thread::scope(|s| {
                let (scene, at) = (&e.b.scene, &seen.at);
                let parts: Vec<_> = (0..12).map(|t| s.spawn(move || (t * PROBES as usize / 12..(t + 1) * PROBES as usize / 12).map(|p| at[p].map_or(0.0, |(x, n)| scene.truth(x, n, day))).collect::<Vec<f32>>())).collect();
                parts.into_iter().flat_map(|p| p.join().expect("no panic")).collect()
            });
            println!("{name}, {}", if day == 1.0 { "by day" } else { "by night" });
            for (rays, bodies, sky, probes) in [(16u32, true, true, None), (16, true, false, None), (16, true, false, Some(f32::MAX)), (64, true, false, Some(f32::MAX)), (16, true, false, Some(24.0)), (16, true, false, Some(32.0)), (16, true, false, Some(48.0)), (16, true, false, Some(64.0))] {
                // (`LARP_BENCH_REACH=1`: how far the world probes have to see, alone.)
                if std::env::var("LARP_BENCH_REACH").is_ok() != probes.is_some_and(|r| r != f32::MAX) {
                    continue;
                }
                let (mut e, seen) = anew(rays, bodies, sky);
                e.probes = probes.map(|reach| (world::Passes::new(&e.b.card.device, world::STREET).expect("the programs"), reach));
                let sky = sky || probes == Some(f32::MAX);
                let frames: Vec<Vec<f32>> = (0..16).map(|_| e.go(&seen, eye)).collect();
                let mut row = String::new();
                for (g, what) in ["ground", "walls", "body"].iter().enumerate() {
                    let on = &of_group[g];
                    let sum = |v: &[f32]| on.iter().map(|&p| v[p]).sum::<f32>();
                    let one: Vec<f32> = frames.iter().map(|f| ev(sum(f), sum(&want))).collect();
                    let all: Vec<f32> = (0..PROBES as usize).map(|p| frames.iter().map(|f| f[p]).sum::<f32>() / 16.0).collect();
                    let mut off: Vec<f32> = on.iter().map(|&p| ev(all[p], want[p]).abs()).collect();
                    off.sort_by(f32::total_cmp);
                    let step = one.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
                    row += &format!("; {what} {:+.2} in the first frame, {:+.2} over 16, step {step:.2}, single {:.2} ({:.2} half of them)", one[0], ev(sum(&all), sum(&want)), off[off.len() * 95 / 100], off[off.len() / 2]);
                    // (The steps are those of single frames before the title's smoothing over neighbours and time: told, not judged.)
                    if bodies && sky && one.iter().any(|o| o.abs() > 0.3) {
                        bad.push(format!("{name}, day {day}, {rays} rays, {what}: {:+.2}, step {step:.2}", one[0]));
                    }
                }
                println!("  {rays} rays, {}, {}{row}; walk {:.3} ms, taken {:.3} ms; ends: tree {}, left it {}, not whole {}, picture {}", if bodies { "bodies in the tree" } else { "no bodies" }, match probes { None if sky => "misses answered from every solid".to_owned(), None => "misses not answered".to_owned(), Some(reach) => format!("{} world probes, {}: {} rays took theirs, {} found none", e.filled.as_ref().map_or(0, |f| f.count), if reach == f32::MAX { "of all there is".to_owned() } else { format!("of our fill to {reach} m") }, e.told[0], e.told[1]) }, e.ms[0], e.ms[1], e.ends[0], e.ends[1], e.ends[2], e.ends[3]);
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The same rays through our own filter, and through our step and the title's, against our plain taking of them: how far each group's light steps from one
/// frame to the next, and that of single probes (95 of 100 stay under it), from the 8th frame on and in the first ones after a cut; how far
/// a probe stands out over the ones about it (95 of 100 stay under it / the most) in the first frame, the next seven, and after; how
/// far the level is off, at the end. Judged: no group steps by more than 0.1 stop from the 8th frame on, and none is more than 0.3 off.
#[test]
#[ignore = "needs a D3D12 device, for the title's LARP_BENCH_TITLE_FILTER: cargo test --release -p larp-gpu --lib -- --ignored simple::street::every::a_filter_holds"]
fn a_filter_holds_the_light_still() {
    const FRAMES: usize = 40;
    // (A part of it at a time, by words in a row's name.)
    let asked = std::env::var("LARP_BENCH_CASE").unwrap_or_default();
    let mut bad = Vec::new();
    let shade: (&str, fn() -> Scene, V3) = ("shade beside the sun", shade, [-1.0, -4.0, 1.7]);
    for (name, of, eye) in SCENES.into_iter().chain([shade]) {
        for day in [0.000_01f32, 1.0] {
            let row = format!("{name}, {}", if day == 1.0 { "by day" } else { "by night" });
            if !row.contains(&asked) {
                continue;
            }
            println!("{row}");
            let mut want: Vec<f32> = Vec::new();
            for (rays, filtered, ours) in [(16u32, false, false), (16, false, true), (16, true, false), (8, true, false), (4, true, false)] {
                let b = Bench::of(Way::Now, day, of());
                let made: Vec<_> = CODE.iter().map(|c| crate::pipeline::ours_compute(&b.card.device, &b.card.pass.root, &b.card.pass.root_bytes, c).expect("a program")).collect();
                let seen = b.look(eye, 90.0);
                let (lo, hi) = (b.scene.solids[b.scene.figure.expect("a body")].0, b.scene.solids[b.scene.figure.expect("a body")].1);
                if want.is_empty() {
                    let (scene, at) = (&b.scene, &seen.at);
                    want = std::thread::scope(|s| {
                        let parts: Vec<_> = (0..12).map(|t| s.spawn(move || (t * PROBES as usize / 12..(t + 1) * PROBES as usize / 12).map(|p| at[p].map_or(0.0, |(x, n)| scene.truth(x, n, day))).collect::<Vec<f32>>())).collect();
                        parts.into_iter().flat_map(|p| p.join().expect("no panic")).collect()
                    });
                }
                let near = |p: usize| -> Option<usize> {
                    let (x, n) = seen.at[p]?;
                    let v = along(x, eye, -1.0);
                    (dot(v, v) < 24.0 * 24.0).then(|| if (0..3).all(|k| (lo[k] - 0.01..hi[k] + 0.01).contains(&x[k])) { 2 } else { usize::from(n[2] < 0.5) })
                };
                let groups: [Vec<usize>; 3] = std::array::from_fn(|g| (0..PROBES as usize).filter(|&p| near(p) == Some(g)).collect());
                // (The picture's exposure as the eye would have it: the middle of the view at a fifth.)
                let mut lights: Vec<f32> = groups.iter().flatten().map(|&p| want[p]).collect();
                lights.sort_by(f32::total_cmp);
                let exposure = 0.2 / lights[lights.len() / 2].max(1e-7);
                let filter = if filtered { filter::TitleFilter::new(&b.card).map(|f| (f, exposure)) } else { None };
                if filtered && filter.is_none() {
                    println!("  LARP_BENCH_TITLE_FILTER names no file: left out");
                    continue;
                }
                let mut e = Every { b, made, rays, bodies: true, sky: true, probes: None, least: None, hour: None, filled: None, ms: [0.0; 2], ends: [0; 4], told: [0; 2], filter, ours };
                let frames: Vec<Vec<f32>> = (0..FRAMES).map(|_| e.go(&seen, eye)).collect();
                let mut row = String::new();
                for (g, what) in ["ground", "walls", "body"].iter().enumerate() {
                    let on = &groups[g];
                    let sum = |v: &[f32]| on.iter().map(|&p| v[p]).sum::<f32>();
                    let steps = |from: usize, to: usize| (from..to).map(|i| ev(sum(&frames[i]), sum(&frames[i - 1])).abs()).fold(0.0, f32::max);
                    let mut single: Vec<f32> = (8..FRAMES).flat_map(|i| on.iter().map(move |&p| (i, p))).map(|(i, p)| ev(frames[i][p], frames[i - 1][p]).abs()).collect();
                    single.sort_by(f32::total_cmp);
                    // How far a probe stands out brighter than the ones about it, more than it should: 95 of 100, and the most.
                    let spots = |from: usize, to: usize| -> (f32, f32) {
                        let mut all: Vec<f32> = (from..to)
                            .flat_map(|i| on.iter().map(move |&p| (i, p)))
                            .filter_map(|(i, p)| {
                                let (x, y) = (p as i32 % ACROSS as i32, p as i32 / ACROSS as i32);
                                let by: Vec<usize> = on.iter().copied().filter(|&q| q != p && (q as i32 % ACROSS as i32 - x).abs() < 2 && (q as i32 / ACROSS as i32 - y).abs() < 2).collect();
                                let mean = |v: &[f32]| by.iter().map(|&q| v[q]).sum::<f32>() / by.len() as f32;
                                (by.len() > 2).then(|| ev(frames[i][p], mean(&frames[i])) - ev(want[p], mean(&want)))
                            })
                            .collect();
                        all.sort_by(f32::total_cmp);
                        all.last().map_or((0.0, 0.0), |most| (all[all.len() * 95 / 100], *most))
                    };
                    let of: Vec<String> = [(0, 1), (1, 8), (8, FRAMES)].map(|(from, to)| spots(from, to)).iter().map(|s| format!("{:.2}/{:.2}", s.0, s.1)).collect();
                    let (early, late, off) = (steps(1, 8), steps(8, FRAMES), ev(sum(&frames[FRAMES - 1]), sum(&want)));
                    row += &format!("; {what} first {:+.2}, steps {early:.2} then {late:.3}, single {:.2}, spots {}, at the end {off:+.2}", ev(sum(&frames[0]), sum(&want)), single[single.len() * 95 / 100], of.join(" "));
                    if (filtered || ours) && rays == 16 && (late > 0.1 || off.abs() > 0.3) {
                        bad.push(format!("{name}, day {day}, {what}: steps {late:.3}, off {off:+.2}"));
                    }
                }
                println!("  {rays} rays, {}{row}{}", if ours { "our filter" } else if filtered { "the title's filter" } else { "taken as they are" }, e.filter.as_ref().map_or(String::new(), |f| format!("; history {:.1} frames", f.0.age)));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
