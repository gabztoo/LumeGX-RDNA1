// LumeGX background "Original": the coast, drawn on the CPU. Plain Rust, no crates. Same steps, same order and same numbers as scene.glsl.
// A picture is always 1672 x 941, and so are the maps: one map pixel is one picture pixel. Stretch the finished picture to the window.
#![allow(dead_code, clippy::all)]
pub const W: usize = 1672;
pub const H: usize = 941;
pub const NC: usize = 25;
pub const NF: usize = 27;
/// the place of the classic sunset in the day. There the picture is exactly the original painting.
pub const CLASSIC: f32 = 4.0;
// the order of "colors" and "numbers" in stages.json
const TOP: usize = 0;
const MID: usize = 1;
const LOW: usize = 2;
const HOR: usize = 3;
const LEFT: usize = 4;
const GLOW: usize = 5;
const CSH: usize = 6;
const CLT: usize = 7;
const SUN1: usize = 8;
const SUN2: usize = 9;
const CTA: usize = 10;
const CTB: usize = 11;
const HAZE: usize = 12;
const SHORE: usize = 13;
const WTA: usize = 14;
const WTB: usize = 15;
const GLINT: usize = 16;
const NFL: usize = 17;
const NTI: usize = 18;
const PFL: usize = 19;
const PTI: usize = 20;
const SHINE: usize = 21;
const MOON: usize = 22;
const SUN3: usize = 23;
const GAR: usize = 24;
const LEFTA: usize = 0;
const GLOWR: usize = 1;
const GLOWA: usize = 2;
const SUNX: usize = 3;
const SUNY: usize = 4;
const SUNR: usize = 5;
const SUNA: usize = 6;
const CSA: usize = 7;
const CLA: usize = 8;
const HAZEA: usize = 9;
const WHOR: usize = 10;
const GLINTA: usize = 11;
const SHINEA: usize = 12;
const LIGHTS: usize = 13;
const STARS: usize = 14;
const MOONX: usize = 15;
const MOONY: usize = 16;
const MOONR: usize = 17;
const MOONA: usize = 18;
const LAMP: usize = 19;
const REDA: usize = 20;
const REDW: usize = 21;
const HALO: usize = 22;
const BEAC: usize = 23;
const CITYG: usize = 24;
const LEFTX: usize = 25;
const DAYA: usize = 26;

/// An RGB picture in memory, 8 bits a channel, as a PNG decoder gives it.
pub struct Map { pub w: usize, pub h: usize, pub px: Vec<u8> }
/// All are 1672 x 941. art is the original painting.
pub struct Maps { pub art: Map, pub parts: Map, pub far: Map, pub near: Map, pub lights: Map, pub water: Map, pub soft: Map, pub day: Map }
/// One moment: colors as 0..1 red, green, blue, and the numbers. art: how much of the original painting shows through, 1 = the painting itself.
#[derive(Clone)] pub struct Moment { pub c: [[f32; 3]; NC], pub f: [f32; NF], pub art: f32 }

type V = [f32; 3];
#[inline(always)] fn add(a: V, b: V) -> V { [a[0] + b[0], a[1] + b[1], a[2] + b[2]] }
#[inline(always)] fn mul(a: V, k: f32) -> V { [a[0] * k, a[1] * k, a[2] * k] }
#[inline(always)] fn mv(a: V, b: V) -> V { [a[0] * b[0], a[1] * b[1], a[2] * b[2]] }
#[inline(always)] fn mix(a: V, b: V, t: f32) -> V { [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t] }
#[inline(always)] fn mx(a: f32, b: f32, t: f32) -> f32 { a + (b - a) * t }
#[inline(always)] fn c1(x: f32) -> f32 { x.max(0.0).min(1.0) }
#[inline(always)] fn ss(x: f32) -> f32 { let x = c1(x); x * x * (3.0 - 2.0 * x) }
#[inline(always)] fn fract(x: f32) -> f32 { x - x.floor() }
#[inline(always)] fn lum(v: V) -> f32 { v[0] * 0.3 + v[1] * 0.59 + v[2] * 0.11 }
#[inline(always)] fn hash(x: f32, y: f32) -> f32 { let (mut a, mut b) = (fract(x * 123.34), fract(y * 456.21)); let d = a * (a + 45.32) + b * (b + 45.32); a += d; b += d; fract(a * b) }
fn noise(x: f32, y: f32) -> f32 { let (i, j) = (x.floor(), y.floor()); let (u, v) = (x - i, y - j); let (u, v) = (u * u * (3.0 - 2.0 * u), v * v * (3.0 - 2.0 * v)); mx(mx(hash(i, j), hash(i + 1.0, j), u), mx(hash(i, j + 1.0), hash(i + 1.0, j + 1.0), u), v) }
impl Map { #[inline(always)] fn at(&self, i: usize) -> V { let p = &self.px[i * 3..i * 3 + 3]; const K: f32 = 1.0 / 255.0; [p[0] as f32 * K, p[1] as f32 * K, p[2] as f32 * K] } }
/// the dark seas on the moon: x, y, size
const MARE: [[f32; 3]; 7] = [[-0.28, -0.42, 0.36], [0.20, -0.40, 0.24], [0.42, -0.10, 0.28], [-0.58, 0.02, 0.34], [-0.18, 0.42, 0.28], [0.70, -0.30, 0.13], [0.60, 0.20, 0.18]];

/// The place in the day, 0 to 16, as one moment. k: the 16 stages in order. It is smooth, never overshoots, and 16 is 0 again.
pub fn at(k: &[Moment], u: f32) -> Moment {
    let n = k.len() as f32; let d = (u - CLASSIC + n / 2.0).rem_euclid(n) - n / 2.0; let a = d.abs();
    // the sun rests a moment where the original painting has it
    let rest = if a >= 1.0 { u } else { CLASSIC + d.signum() * (0.06 * a + 0.94 * ((a - 0.44).max(0.0) / 0.56).powf(1.15)) };
    let mut m = curve(k, u); let r = curve(k, rest); for i in [SUNX, SUNY, SUNR] { m.f[i] = r.f[i]; } for i in [SUN1, SUN2] { m.c[i] = r.c[i]; }
    m.art = ss(1.0 - (a - 0.02) / 0.44); m
}
fn curve(k: &[Moment], u: f32) -> Moment {
    let n = k.len(); let i = (u.floor() as isize).rem_euclid(n as isize) as usize; let t = u - u.floor(); let (a, b, c, d) = (&k[(i + n - 1) % n], &k[i], &k[(i + 1) % n], &k[(i + 2) % n]);
    let h = |a: f32, b: f32, c: f32, d: f32| { let (d0, d1, d2) = (b - a, c - b, d - c); let m = |x: f32, y: f32| if x * y > 0.0 { 2.0 * x * y / (x + y) } else { 0.0 }; let (t2, t3) = (t * t, t * t * t);
        (2.0 * t3 - 3.0 * t2 + 1.0) * b + (t3 - 2.0 * t2 + t) * m(d0, d1) + (3.0 * t2 - 2.0 * t3) * c + (t3 - t2) * m(d1, d2) };
    Moment { c: std::array::from_fn(|q| std::array::from_fn(|j| h(a.c[q][j], b.c[q][j], c.c[q][j], d.c[q][j]))), f: std::array::from_fn(|q| h(a.f[q], b.f[q], c.f[q], d.f[q])), art: 0.0 }
}

#[inline] fn scene(m: &Maps, s: &Moment, ix: usize, iy: usize, art: V) -> V {
    let (c, f) = (&s.c, &s.f); let i = iy * W + ix; let (px, py) = (ix as f32 + 0.5, iy as f32 + 0.5);
    let (wh, li, so, dy) = (m.parts.at(i), m.lights.at(i), m.soft.at(i), m.day.at(i)); let (wa, da) = { let w = m.water.at(i); (w, w[2]) }; let l = f[LIGHTS]; let l2 = l * l; let sky = (1.0 - wh[0] - wh[1] - wh[2]).max(0.0); let mut r = [0.0f32; 3];
    let wn = ss((l - li[1]) / 0.05 + 0.5); let tn = fract(li[1] * 97.0); let wc = if tn < 0.34 { [1.0, 0.745, 0.41] } else if tn < 0.62 { [1.0, 0.81, 0.54] } else if tn < 0.80 { [1.0, 0.67, 0.32] } else if tn < 0.93 { [1.0, 0.886, 0.72] } else { [0.69, 0.81, 1.0] };
    if sky > 0.003 {
        let fa = m.far.at(i); let y = c1(py / 446.0);
        let mut k = if y < 0.38 { mix(c[TOP], c[MID], ss(y / 0.38) * 0.5 + y / 0.38 * 0.5) } else if y < 0.72 { mix(c[MID], c[LOW], (y - 0.38) / 0.34) } else { mix(c[LOW], c[HOR], (y - 0.72) / 0.28) };
        k = mix(k, c[LEFT], ss((f[LEFTX] - px) / (f[LEFTX] - 250.0)) * f[LEFTA]);
        let (sx, sy) = (f[SUNX], f[SUNY]); let sd = { let (a, b) = ((px - sx) * 0.9685, py - sy); (a * a + b * b).sqrt() };
        let gl = { let (a, b) = ((px - sx) * 0.8, (py - sy.min(455.0)) * 1.15); (a * a + b * b).sqrt() }; let g = (-(gl / f[GLOWR]).powf(1.35)).exp() * f[GLOWA]; k = mix(k, c[GLOW], g);
        let (body, lit) = (fa[0], fa[1]); let thick = c1(body * 1.45); let mut shade = mix(c[CSH], c[GLOW], 0.30 * g); let bright = mix(c[CLT], c[SUN1], 0.5 * g);
        // stars, then the moon
        if li[0] > 0.0 && f[STARS] > 0.0 { let on = ss((f[STARS] - li[1]) / 0.12 + 0.5); k = add(k, mul([0.80, 0.85, 1.0], li[0] * on * f[STARS] * (1.0 - thick) * 0.85)); }
        let (dx, dy_) = (px - f[MOONX], py - f[MOONY]); let md = (dx * dx + dy_ * dy_).sqrt(); let (mr, ma) = (f[MOONR], f[MOONA]); let rise = ss((450.0 - f[MOONY]) / 150.0);
        if rise > 0.0 && ma > 0.0 { k = add(k, mul(c[MOON], ma * rise * (0.34 * (-(md / (mr * 2.6)).powf(1.1)).exp() + 0.10 * (-md / (mr * 9.0)).exp()))); }
        if md < mr + 1.5 && ma > 0.0 {
            let (qx, qy) = (dx / mr, dy_ / mr); let limb = (1.0 - qx * qx - qy * qy).max(0.0).sqrt(); let (ax, ay) = (0.42 * (noise(qx * 3.4 + 7.0, qy * 3.4 + 7.0) - 0.5), 0.42 * (noise(qx * 3.4 + 2.0, qy * 3.4 + 2.0) - 0.5));
            let mut sea = 0.0; for q in &MARE { let (ex, ey) = (qx + ax - q[0], qy + ay - q[1]); sea += ss(1.15 - (ex * ex + ey * ey).sqrt() / q[2]); }
            k = mix(k, mul(c[MOON], (0.78 + 0.22 * limb) * (1.0 - 0.17 * sea.min(1.15) - 0.05 * noise(qx * 9.0, qy * 9.0))), ss((mr - md) / 1.5 + 0.5) * ma);
        }
        // the sun, then the clouds
        let disc = ss((f[SUNR] - sd) / 1.4 + 0.5) * f[SUNA]; if disc > 0.0 { let sc = mix(c[SUN1], c[SUN2], c1((py - sy) / f[SUNR] * 0.5 + 0.5)); k = mix(k, sc, disc); shade = mix(shade, sc, 0.30 * disc); }
        k = mix(k, shade, thick * f[CSA]); k = mix(k, bright, lit * f[CLA]);
        let cg = f[CITYG] * l * ss((px - 610.0) / 130.0); if cg > 0.0 { let up = (446.0 - py).max(0.0); let e = |x: f32, w: f32| (-((px - x) / w) * ((px - x) / w)).exp(); let (a, b) = ((-up / 62.0).exp() * (0.35 + 0.65 * e(985.0, 330.0)), (-up / 170.0).exp() * e(1000.0, 520.0)); k = add(k, mul(add(mul([0.463, 0.235, 0.227], a), mul([0.133, 0.078, 0.18], b)), cg * (1.0 - 0.45 * thick))); }
        k = add(k, mul([0.92, 0.62, 0.50], so[0] * l2 * 0.16)); r = add(r, mul(k, sky));
    }
    if wh[1] > 0.0 { // the city and the far shore
        let fa = m.far.at(i); let mut k = mix(c[CTA], c[CTB], fa[2]); let hz = f[HAZEA] * (0.22 + 0.78 * ss((py - 255.0) / 215.0) + 0.28 * ss((px - 1180.0) / 420.0)); k = mix(k, c[HAZE], hz.max(0.0).min(0.95));
        let far = 1.0 - ss((wh[0] - 0.10) / 0.35); let tr = da * far * ss((py - 405.0) / 10.0); if tr > 0.0 { k = mix(k, mix(mul(c[SHORE], 0.80 + 0.55 * lum(dy)), c[HAZE], (hz * 0.55).max(0.0).min(0.6)), tr * 0.92); k = mix(k, mv(dy, c[SUN3]), tr * f[DAYA]); }
        k = add(k, mul([0.92, 0.66, 0.48], so[0] * l2 * 0.26)); k = mix(k, wc, (li[0] * wn * 1.08).min(1.0)); r = add(r, mul(k, wh[1]));
    }
    if wh[2] > 0.0 { // the water
        let wet = c1((wa[0] - 0.28) / 0.46); let dep = c1((py - 478.0) / 100.0); let mut k = mix(c[WTA], c[WTB], wet * 0.75 + 0.12); k = mix(k, c[HOR], 0.38 * (-dep * 2.6).exp() * f[WHOR]);
        k = mix(k, c[GLINT], wa[1] * f[GLINTA]); k = add(k, mul([0.80, 0.50, 0.32], so[2] * (0.22 + 1.35 * wet) * l2)); r = add(r, mul(k, wh[2]));
    }
    if wh[0] > 0.0 { // everything near
        let ne = m.near.at(i); let (pl, sh) = (li[2], ne[1]); let (fl, ti) = (mix(c[NFL], c[PFL], pl), mix(c[NTI], c[PTI], pl)); let mut n = add(fl, mul(ti, ne[0].powf(0.92) * 2.0 * (1.0 - 0.80 * (sh * 1.25).min(1.0))));
        if sh > 0.0 { n = add(n, mul(mix(c[SHINE], c[GLOW], 0.6 * f[GLOWA] * ss((px - 1180.0) / 380.0)), sh * f[SHINEA])); }
        if py < 690.0 { n = mix(n, mul(art, f[LAMP]), ne[2].min(1.0)); } else { let w = f[REDW]; n = add(mul(n, 1.0 - 0.6 * ne[2] * (1.0 - l * 1.4).max(0.0)), mul(mv(art, [1.0, mx(0.55, 1.0, w), mx(0.7, 1.0, w)]), ne[2] * f[REDA])); }
        // the garden and the road never go flat black: a little of the evening or the moon stays on the leaves, and the houses there have rooms with lights
        if da > 0.0 { let dl = lum(dy); let q = mul(mv(mix(dy, [dl; 3], 0.45), c[GAR]), (0.35 + 1.1 * dl) * da * (1.0 - f[DAYA])); n = std::array::from_fn(|j| 1.0 - (1.0 - c1(n[j])) * (1.0 - q[j])); n = mix(n, mv(dy, c[SUN3]), f[DAYA] * da); } else { n = [c1(n[0]), c1(n[1]), c1(n[2])]; }
        if py <= 470.0 { n = mix(n, wc, (li[0] * wn).min(1.0) * ss((py - 60.0) / 40.0)); } n = add(n, mul([1.0, 0.16, 0.14], so[1] * 0.5 * f[HALO]));
        n = mul(n, mx(0.62 + 0.38 * ss((px - 180.0) / 520.0), 1.0, (f[DAYA] * 0.8).max(li[0] * wn))); r = add(r, mul(n, wh[0]));
    }
    if f[BEAC] > 0.0 { for b in [[888.5f32, 245.0f32], [1242.5, 320.0]] { let (dx, dy) = (px - b[0], py - b[1]); if dx.abs() < 40.0 && dy.abs() < 40.0 { let d = (dx * dx + dy * dy).sqrt(); r = add(r, mul([1.0, 0.22, 0.24], f[BEAC] * (ss((2.0 - d) / 1.2 + 0.5) * 0.9 + 0.40 * (-d / 4.0).exp()) * (1.0 - wh[0]))); } } }
    r
}
#[inline] fn pixel(m: &Maps, s: &Moment, cl: &Moment, x: usize, y: usize) -> V {
    let art = m.art.at(y * W + x); if s.art >= 0.9995 { return art; } let mut r = scene(m, s, x, y, art);
    if s.art > 0.0005 { let k = scene(m, cl, x, y, art); for j in 0..3 { r[j] += (art[j] - k[j]) * s.art; } }
    let d = (hash(x as f32 + 0.5, y as f32 + 0.5) - 0.5) / 200.0; [c1(r[0]) + d, c1(r[1]) + d, c1(r[2]) + d]
}
/// Draws one moment into out, as RGB bytes, sharing the rows between "threads" workers. classic: the stage of the classic sunset, from stages.json.
/// step 1 is the full picture, 1672 x 941. step 2 is a quarter of the work, 836 x 470, for while the slider is being dragged.
pub fn draw(m: &Maps, s: &Moment, classic: &Moment, out: &mut [u8], threads: usize, step: usize) {
    let (w, h) = (W / step, H / step); let rows = std::sync::Mutex::new(out[..w * h * 3].chunks_mut(w * 3).enumerate());
    std::thread::scope(|z| { for _ in 0..threads.max(1) { z.spawn(|| loop {
        let next = rows.lock().unwrap().next(); let Some((y, row)) = next else { break };
        for x in 0..w { let c = pixel(m, s, classic, x * step, y * step); for k in 0..3 { row[x * 3 + k] = (c1(c[k]) * 255.0 + 0.5) as u8; } }
    }); } });
}
/// Draws only a part of the picture, x, y, width and height in pixels, into its own small buffer. For lamps that switch.
pub fn draw_part(m: &Maps, s: &Moment, classic: &Moment, r: [usize; 4]) -> Vec<u8> {
    let mut o = Vec::with_capacity(r[2] * r[3] * 3);
    for y in r[1]..r[1] + r[3] { for x in r[0]..r[0] + r[2] { let c = pixel(m, s, classic, x, y); for k in 0..3 { o.push((c1(c[k]) * 255.0 + 0.5) as u8); } } } o
}
