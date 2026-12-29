//! Our step against the title's rule, worked out here ray by ray.
use super::super::worldcache::tests::Card;
use super::*;

type V3 = [f64; 3];
fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
/// A place on the square of all directions, equal in area.
fn way(x: f64, y: f64) -> V3 {
    let d = 1.0 - x.abs() - y.abs();
    let r = 1.0 - d.abs();
    let turn = if r == 0.0 { 0.0 } else { ((y.abs() - x.abs()) / r + 1.0) * std::f64::consts::FRAC_PI_4 };
    let k = (2.0 - r * r).max(0.0).sqrt() * r;
    let up = (1.0 - r * r) * if d < 0.0 { -1.0 } else { 1.0 };
    [turn.cos().abs() * k * if x < 0.0 { -1.0 } else { 1.0 }, turn.sin().abs() * k * if y < 0.0 { -1.0 } else { 1.0 }, up]
}
fn e5(c: V3) -> u32 {
    let c = c.map(|v| v.clamp(0.0, 65408.0) as f32);
    let m = c[0].max(c[1]).max(c[2]).max(f32::from_bits(0x3780_0000));
    let e = (m.to_bits() + 0x0780_4000) & 0x7f80_0000;
    let ef = f32::from_bits(e);
    let bits = |v: f32| (v + ef).to_bits();
    (bits(c[2]) << 18) | ((e << 4).wrapping_add(0x1000_0000)) | (bits(c[1]) << 9) | (bits(c[0]) & 0x1ff)
}
fn un_e5(w: u32) -> V3 {
    let s = 2f64.powi((w >> 27) as i32 - 24);
    [w & 511, w >> 9 & 511, w >> 18 & 511].map(|v| f64::from(v) * s)
}
/// Numbers without order, the same in every run.
struct Any(u64);
impl Any {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 40) as f64 / (1u64 << 24) as f64
    }
}

/// The rays of a probe: light, length and where in its block; None: no answer.
type Ray = Option<(V3, f64, [u32; 2], bool)>;
struct Probe {
    record: [u32; 3],
    rays: Vec<Ray>,
}
/// The size of a block of the 8 x 8 parts with `each` rays.
fn block(each: u32) -> [u32; 2] {
    [if each >= 64 { 1 } else if each >= 16 { 2 } else { 4 }, if each >= 32 { 1 } else if each >= 8 { 2 } else { 4 }]
}
/// A probe `lit` of whose `each` rays have an answer; of one that lets light through every eighth went behind it.
fn probe(r: &mut Any, lit: u32, through: bool, each: u32) -> Probe {
    let normal = (r.next() * 255.0) as u32 | ((r.next() * 255.0) as u32) << 8 | ((r.next() * 255.0) as u32) << 16;
    let mut places: Vec<u32> = (0..each).collect();
    for i in (1..places.len()).rev() {
        places.swap(i, (r.next() * (i + 1) as f64) as usize);
    }
    // (One in five is black: that is light too.)
    let mut ray = |k: u32| {
        let light = if r.next() < 0.2 { [0.0; 3] } else { un_e5(e5([0; 3].map(|_| (r.next() * 14.0 - 6.0).exp2()))) };
        let far = half(&half_of(r.next() * 90.0 + 0.03).to_le_bytes());
        (light, far, [0; 2].map(|_| (r.next() * 256.0) as u32), through && k % 8 == 7)
    };
    let rays = (0..each).map(|k| places[..lit as usize].contains(&k).then(|| ray(k))).collect();
    Probe { record: [7 | 9 << 13 | u32::from(through) << 26, 3f32.to_bits(), normal], rays }
}
fn half_of(v: f64) -> u16 {
    let e = v.log2().floor();
    (((e as i32 + 15) as u16) << 10) + ((v / e.exp2() - 1.0) * 1024.0) as u16
}
/// Its 64 places of two words; what stands in those without a ray is rubbish but for the length, which is 0.
fn words(p: &Probe, r: &mut Any) -> Vec<u32> {
    let mut all: Vec<u32> = (0..64).flat_map(|_| [(r.next() * 4e9) as u32, (r.next() * 65535.0) as u32 * 0x1_0000]).collect();
    for (k, ray) in p.rays.iter().enumerate() {
        if let Some((light, far, at, behind)) = ray {
            all[k * 2] = e5(*light);
            all[k * 2 + 1] = u32::from(half_of(*far)) | u32::from(*behind) << 15 | at[0] << 16 | at[1] << 24;
        }
    }
    all
}
/// A place on the 8 x 8 parts as a direction about the normal.
fn part(x: f64, y: f64) -> V3 {
    let (u, v) = (x / 4.0 - 1.0, y / 4.0 - 1.0);
    way((u + v) / 2.0, (u - v) / 2.0)
}
/// The light and the length of texel `x`, `y`, and the light from behind, by the title's rule.
fn texel(p: &Probe, x: u32, y: u32) -> (V3, f64) {
    let (dir, size) = (part(f64::from(x) + 0.5, f64::from(y) + 0.5), block(p.rays.len() as u32));
    let (mut sum, mut shares, mut best, mut nearest) = ([0.0; 4], 0.0, 0.0, [0.0; 4]);
    for (k, ray) in p.rays.iter().enumerate() {
        let Some(([r, g, b], far, at, false)) = *ray else { continue };
        let first = [k as u32 % (8 / size[0]), k as u32 / (8 / size[0])];
        let at: [f64; 2] = std::array::from_fn(|a| (f64::from(first[a]) + (f64::from(at[a]) + 0.5) / 256.0) * f64::from(size[a]));
        let c = dot(part(at[0], at[1]), dir).clamp(0.0, 1.0);
        let got = [r, g, b, far];
        if c > best {
            (best, nearest) = (c, got);
        }
        let share = (64.0 * (c - 0.984_375)).clamp(0.0, 1.0);
        (0..4).for_each(|k| sum[k] += got[k] * share);
        shares += share;
    }
    let got = if shares > 0.0 { sum.map(|v| v / shares) } else { nearest };
    ([got[0], got[1], got[2]], got[3])
}
fn mean(p: &Probe) -> V3 {
    let on: Vec<V3> = p.rays.iter().flatten().filter(|r| !r.3).map(|r| r.0).collect();
    std::array::from_fn(|k| on.iter().map(|l| l[k]).sum::<f64>() / on.len().max(1) as f64)
}
fn behind(p: &Probe, bright: f64) -> V3 {
    let mut all = [0.0; 4];
    for (light, far, ..) in p.rays.iter().flatten().filter(|r| r.3) {
        let c = light.map(|v| v * ((far - 0.1) * 10.0).clamp(0.0, 1.0));
        let share = 1.0 / (1.0 + dot(c, [0.2125, 0.7154, 0.0721]) * bright);
        (0..3).for_each(|k| all[k] += c[k] * share);
        all[3] += share;
    }
    if all[3] > 0.0 { std::array::from_fn(|k| all[k] / all[3]) } else { mean(p) }
}

/// The first row's words of a picture's `w` x `h` texels of `pixel` bytes, read back.
pub(in crate::screenprobes) fn texels(card: &Card, t: &ID3D12Resource, format: DXGI_FORMAT, w: u32, h: u32, pixel: u32) -> Vec<u8> {
    let pitch = (w * pixel).next_multiple_of(256);
    let back = card.made(D3D12_HEAP_TYPE_DEFAULT, u64::from(pitch * h), true, D3D12_RESOURCE_STATE_COMMON);
    // SAFETY: an open list; a live texture in the unordered access state and a buffer of its rows.
    unsafe {
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(t),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&back),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT { Offset: 0, Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: format, Width: w, Height: h, Depth: 1, RowPitch: pitch } },
            },
        };
        card.list.ResourceBarrier(&[crate::host::transition(t, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        card.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        card.list.ResourceBarrier(&[crate::host::transition(t, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
    }
    card.run();
    let all = card.read(&back, 0, u64::from(pitch * h));
    all.chunks_exact(pitch as usize).flat_map(|r| r[..(w * pixel) as usize].to_vec()).collect()
}
pub(in crate::screenprobes) fn half(b: &[u8]) -> f64 {
    let h = u32::from(u16::from_le_bytes([b[0], b[1]]));
    let (e, m) = (h >> 10 & 31, f64::from(h & 1023));
    if e == 0 { m * 2f64.powi(-24) } else { (1.0 + m / 1024.0) * 2f64.powi(e as i32 - 15) }
}
fn bytes(w: impl IntoIterator<Item = u32>) -> Vec<u8> {
    w.into_iter().flat_map(u32::to_le_bytes).collect()
}

#[test]
fn memory_that_shares_a_byte_is_known() {
    let at = (100, 50);
    assert_eq!([(150, 10), (149, 1), (0, 100), (0, 101), (110, 5), (0, 900)].map(|b| overlap(at, b)), [false, true, false, true, true, true]);
}

/// Every texel of probes all, some, one and none of whose rays have an answer, of those that let light through and those that do not, with
/// every number of rays there is, and of the probes about the 65,536th and the last of the finest grid at 4K: the title's mean or its
/// nearest ray, and nothing of the places without one, whatever stands in them. A place in the grid with no probe is not touched.
#[test]
fn the_rays_become_the_titles_picture() {
    let chosen: Vec<u64> = (0..48).chain([255, 256, 32_767, 32_768, 65_535, 65_536, 129_599]).collect();
    against_the_rule(129_600, 16, &chosen);
    for each in [4, 8, 32, 64] {
        against_the_rule(8160, each, &(0..36).chain([8159]).collect::<Vec<u64>>());
    }
}
fn against_the_rule(all: u64, each: u32, chosen: &[u64]) {
    let _one = crate::softdevice::one();
    let card = Card::software();
    let step = Inject::new(&card.device).expect("the step");
    let mut r = Any(7);
    let probes: Vec<Probe> = chosen.iter().enumerate().map(|(i, _)| probe(&mut r, [each, each, each / 2 + 1, 1, each, 0][i % 6], i % 4 == 1, each)).collect();
    // (The others are no probes: their depth is negative.)
    let mut records: Vec<u32> = (0..all).flat_map(|_| [0, (-1f32).to_bits(), 0]).collect();
    let mut rays = vec![0x3c00_3c00u32; all as usize * 128];
    for (at, p) in chosen.iter().zip(&probes) {
        records[*at as usize * 3..][..3].copy_from_slice(&p.record);
        rays[*at as usize * 128..][..128].copy_from_slice(&words(p, &mut r));
    }
    let (w, h) = (2048u32, (all.div_ceil(256) * 8) as u32);
    let mark = 0x1234_5678u32;
    let light = card.texture(w, h, DXGI_FORMAT_R32_UINT, 4, &bytes(vec![mark; (w * h) as usize]), true);
    let far = card.texture(w, h, DXGI_FORMAT_R16_FLOAT, 2, &vec![0u8; (w * h * 2) as usize], true);
    let exposure = card.texture(1, 1, DXGI_FORMAT_R32_FLOAT, 4, &bytes([2.5f32.to_bits()]), false);
    let (rays, records) = (card.buffer(&bytes(rays)), card.buffer(&bytes(records)));
    let marks = || card.buffer(&bytes(vec![mark; all as usize]));
    let (scale, backs, means) = (card.buffer(&bytes([0.4f32.to_bits(), 0, 0, 0])), marks(), marks());
    // SAFETY: live buffers.
    let gpu = |b: &ID3D12Resource| unsafe { b.GetGPUVirtualAddress() };
    let frame = Frame {
        probes: all,
        each,
        rays: gpu(&rays),
        records: gpu(&records),
        scale: gpu(&scale),
        exposure: Some((&exposure, DXGI_FORMAT_R32_FLOAT)),
        backs: gpu(&backs),
        means: gpu(&means),
        light: &light,
        far: &far,
    };
    step.record(&card.device, &card.list, &frame);
    card.run();
    let (got, went) = (texels(&card, &light, DXGI_FORMAT_R32_UINT, w, h, 4), texels(&card, &far, DXGI_FORMAT_R16_FLOAT, w, h, 2));
    let read = |b: &ID3D12Resource| -> Vec<u32> { card.read(b, 0, all * 4).chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().expect("four"))).collect() };
    let (back, front) = (read(&backs), read(&means));
    let word = |i: usize| u32::from_le_bytes(got[i * 4..i * 4 + 4].try_into().expect("four"));
    let close = |is: V3, want: V3| (0..3).map(|c| (is[c] - want[c]).abs()).fold(0.0, f64::max) / want.iter().fold(1e-4f64, |a, v| a.max(*v));
    let (mut most, mut texels_seen) = (0f64, 0);
    for (at, p) in chosen.iter().zip(&probes) {
        for k in 0..64u32 {
            let i = ((at >> 8) as u32 * 8 + k / 8) * w + (at & 255) as u32 * 8 + k % 8;
            let (want, long) = texel(p, k % 8, k / 8);
            let (is, off) = (un_e5(word(i as usize)), close(un_e5(word(i as usize)), want));
            let far_off = (half(&went[i as usize * 2..]) - long).abs() / long.max(0.1);
            assert!(off < 0.006 && far_off < 0.004, "{each} rays, probe {at}, texel {k}: {is:?} for {want:?}, {} for {long}", half(&went[i as usize * 2..]));
            most = most.max(off);
            texels_seen += 1;
        }
        assert!(close(un_e5(front[*at as usize]), mean(p)) < 0.006, "{each} rays, probe {at}: its mean");
        if p.record[0] >> 26 & 1 != 0 {
            let (is, want) = (un_e5(back[*at as usize]), behind(p, 0.4 * 2.5 * 0.01));
            assert!(close(is, want) < 0.006, "{each} rays, probe {at} from behind: {is:?} for {want:?}");
        } else {
            assert_eq!(back[*at as usize], mark, "probe {at} lets no light through");
        }
    }
    println!("{each} rays: {texels_seen} texels, the farthest off by {:.2} % of its brightest colour", most * 100.0);
    let of_ours = |i: usize| chosen.contains(&((i as u64 % 2048) / 8 + (i as u64 / 2048 / 8) * 256));
    assert!((0..(w * h) as usize).filter(|i| !of_ours(*i)).all(|i| word(i) == mark), "only the probes there are are written");
    assert_eq!(front.iter().filter(|m| **m != mark).count(), chosen.len());
}
