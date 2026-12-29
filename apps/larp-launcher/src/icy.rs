// LumeGX theme "Mountain pass", drawn on the CPU. Plain Rust, no crates. Same steps and numbers as scene.glsl.
// A picture is always 1672 x 941, and so are the seven maps: one map pixel is one picture pixel. Stretch the finished picture to the window.
#![allow(dead_code, clippy::all)]
pub const W: usize = 1672;
pub const H: usize = 941;
pub const NC: usize = 14;
pub const NF: usize = 22;
// the order of "colors" and "numbers" in stages.json
const TOP: usize = 0;
const MID: usize = 1;
const HOR: usize = 2;
const SUN: usize = 3;
const CLT: usize = 4;
const CLS: usize = 5;
const MLT: usize = 6;
const MSH: usize = 7;
const HAZE: usize = 8;
const NLT: usize = 9;
const NSH: usize = 10;
const ICE: usize = 11;
const CRT: usize = 12;
const CRB: usize = 13;
const SUNX: usize = 0;
const SUNY: usize = 1;
const SUNR: usize = 2;
const SUNA: usize = 3;
const DISC: usize = 4;
const STARS: usize = 5;
const CIR: usize = 6;
const PUF: usize = 7;
/// The painted northern lights. Set it to 0 while the live scenes play, since those draw their own.
pub const AUR: usize = 8;
const SHAD: usize = 9;
const SOFT: usize = 10;
const LOW: usize = 11;
const HAZEA: usize = 12;
const MIR: usize = 13;
const FOG: usize = 14;
const CARS: usize = 15;
const TAIL: usize = 16;
const WIN: usize = 17;
const RED: usize = 18;
const HEAD: usize = 19;
/// The painted snowfall. Set it to 0 while the live scenes play, since they let the snow fall.
pub const FLAKE: usize = 20;
const VIG: usize = 21;

/// An RGB picture in memory, 8 bits a channel, as a PNG decoder gives it.
pub struct Map { pub w: usize, pub h: usize, pub px: Vec<u8> }
/// The seven maps, and three small blurred ones for the reflection in the ice.
pub struct Maps { pub mount: Map, pub near: Map, pub light: Map, pub mix: Map, pub glow: Map, pub aurora: Map, pub soft: Map, pub mount_blur: Map, pub mix_blur: Map, pub aurora_blur: Map }
/// One moment: colors as 0..1 red, green, blue, and the numbers.
pub struct Moment { pub c: [[f32; 3]; NC], pub f: [f32; NF] }

type V = [f32; 3];
#[inline(always)] fn add(a: V, b: V) -> V { [a[0] + b[0], a[1] + b[1], a[2] + b[2]] }
#[inline(always)] fn mul(a: V, k: f32) -> V { [a[0] * k, a[1] * k, a[2] * k] }
#[inline(always)] fn mix(a: V, b: V, t: f32) -> V { [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t] }
#[inline(always)] fn mx(a: f32, b: f32, t: f32) -> f32 { a + (b - a) * t }
#[inline(always)] fn c1(x: f32) -> f32 { x.max(0.0).min(1.0) }
#[inline(always)] fn ss(x: f32) -> f32 { let x = c1(x); x * x * (3.0 - 2.0 * x) }
#[inline(always)] fn lum(v: V) -> f32 { v[0] * 0.3 + v[1] * 0.59 + v[2] * 0.11 }
#[inline(always)] fn fract(x: f32) -> f32 { x - x.floor() }
#[inline(always)] fn screen(r: V, g: V) -> V { [1.0 - (1.0 - c1(r[0])) * (1.0 - c1(g[0])), 1.0 - (1.0 - c1(r[1])) * (1.0 - c1(g[1])), 1.0 - (1.0 - c1(r[2])) * (1.0 - c1(g[2]))] }
#[inline(always)] fn hash(x: f32, y: f32) -> f32 { let (mut a, mut b) = (fract(x * 123.34), fract(y * 456.21)); let d = a * (a + 45.32) + b * (b + 45.32); a += d; b += d; fract(a * b) }
impl Map {
    #[inline(always)] fn at(&self, i: usize) -> V { let p = &self.px[i * 3..i * 3 + 3]; const K: f32 = 1.0 / 255.0; [p[0] as f32 * K, p[1] as f32 * K, p[2] as f32 * K] }
    /// between the pixels, u and v run from 0 to 1, edges are held
    #[inline] fn soft(&self, u: f32, v: f32) -> V {
        let (x, y) = ((u * self.w as f32 - 0.5).max(0.0).min(self.w as f32 - 1.0), (v * self.h as f32 - 0.5).max(0.0).min(self.h as f32 - 1.0));
        let (x0, y0) = (x as usize, y as usize); let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1)); let (a, b) = (x - x0 as f32, y - y0 as f32);
        mix(mix(self.at(y0 * self.w + x0), self.at(y0 * self.w + x1), a), mix(self.at(y1 * self.w + x0), self.at(y1 * self.w + x1), a), b)
    }
}
/// sky, clouds, northern lights, mountains and the forest across the lake. m, k, a = the mount, mix and aurora maps at this spot
#[inline] fn far(s: &Moment, px: f32, py: f32, m: V, k: V, q: V, a: V) -> V {
    let (c, f) = (&s.c, &s.f); let mut r = [0.0; 3];
    if m[2] < 0.999 {
        let y = c1(py / 470.0); r = mix(mix(c[TOP], c[MID], ss(y / 0.62)), c[HOR], ss((y - 0.42) / 0.55)); let (dx, dy) = (px - f[SUNX], py - f[SUNY]);
        if f[SUNA] > 0.0 { r = add(r, mul(c[SUN], f[SUNA] * (ss((f[SUNR] - (dx * dx + dy * dy).sqrt()) / 3.0 + 0.5) * f[DISC] + 0.55 * (-(dx * dx * 0.64 + dy * dy).sqrt() / (f[SUNR] * 2.6)).exp()))); }
        if py <= 440.0 { r = add(r, mul([0.9, 0.95, 1.0], k[2] * f[STARS])); }
        r = mix(r, c[CLT], q[0] * f[CIR] * 0.7); r = mix(r, mix(c[CLS], c[CLT], q[2]), k[1] * f[PUF] * 0.95); r = screen(r, mul(a, f[AUR]));
    }
    if m[2] > 0.0 {
        let up = ss((f[SHAD] - py + 18.0 * (m[1] - 0.5)) / f[SOFT]); let l = m[0] * mx(f[LOW], 1.0, up); let sn = mix(c[MSH], c[MLT], l);
        let rk = mix([c[MSH][0] * 0.27, c[MSH][1] * 0.28, c[MSH][2] * 0.31], [c[MLT][0] * 0.66, c[MLT][1] * 0.575, c[MLT][2] * 0.50], l); let mut t = mix(sn, rk, m[1] * 0.86);
        t = mix(t, c[HAZE], f[HAZEA] * (0.10 + 0.90 * ss((py - 285.0) / 190.0))); r = mix(r, t, m[2]);
    }
    if k[0] > 0.0 && py <= 480.0 {
        let mut fo = mix([c[NSH][0] * 0.16, c[NSH][1] * 0.26, c[NSH][2] * 0.24], [c[NLT][0] * 0.20, c[NLT][1] * 0.31, c[NLT][2] * 0.26], 0.45 * f[LOW] + 0.25);
        fo = mix(fo, c[HAZE], f[HAZEA] * (0.30 + 0.45 * (1.0 - k[0]) + 0.35 * ss((py - 445.0) / 30.0))); r = mix(r, fo, ss(k[0] / 0.42));
    }
    r
}
#[inline] fn pixel(m: &Maps, s: &Moment, ix: usize, iy: usize) -> V {
    let (c, f) = (&s.c, &s.f); let i = iy * W + ix; let (px, py) = (ix as f32 + 0.5, iy as f32 + 0.5); let (u, v) = (px / 1672.0, py / 941.0);
    let (a, n, k, g) = (m.near.at(i), m.light.at(i), m.mix.at(i), m.glow.at(i)); let mut r = [0.0; 3];
    if n[1] < 0.999 && n[2] < 0.999 { // nothing far shows behind the near things: skip it
        let q3 = m.soft.at(i);
        if py < 475.0 { r = far(s, px, py, m.mount.at(i), k, q3, m.aurora.at(i)); } else {
            let d = py - 475.0; let q = q3[1] - 0.5; let (x2, y2) = (px + q * 7.0 + 3.3, 475.0 - d * 1.75 + q * 5.0 + 2.8); let (u2, v2) = (x2 / 1672.0, y2 / 941.0);
            let mi = far(s, x2, y2, m.mount_blur.soft(u2, v2), m.mix_blur.soft(u2, v2), m.soft.soft(u2, v2), m.aurora_blur.soft(u2, v2));
            let mut ice = [0.0; 3]; for j in 0..3 { ice[j] = mi[j] * c[ICE][j] * f[MIR] + c[ICE][j] * c[NSH][j] * (1.0 - f[MIR]) * 0.9; } ice = add(ice, mul(mix(c[NSH], c[NLT], 0.8), k[1] * 0.42));
            let sw = mul(mix(c[NSH], c[NLT], c1(0.62 + q * 0.5) * mx(0.45, 1.0, f[LOW])), 0.93); r = mix(ice, sw, k[0] * 0.80); r = mix(r, c[HAZE], f[FOG] * (-d / 38.0).exp());
        }
    }
    let l = mix(c[NSH], c[NLT], n[0] * mx(0.40, 1.0, f[LOW])); r = mix(r, [a[0] * l[0], a[1] * l[1], a[2] * l[2]], n[1]);
    if n[2] > 0.0 { // the car
        let vy = c1((py - 480.0) / 135.0); let dl = ss((lum(c[NLT]) - 0.30) / 0.60) * mx(0.55, 1.0, f[LOW]);
        let mut cr = mix(add([0.010, 0.014, 0.024], mul(c[NSH], mx(0.03, 0.045, dl))), mul(mix(c[NSH], c[NLT], 0.45), 0.80), c1(a[0] * mx(1.0, 1.06, dl)).powf(mx(1.15, 0.76, dl)));
        let rim = mul(mix(c[CRT], c[CRB], c1(vy * 0.95)), mx(0.82, 1.08, ss((px - 700.0) / 650.0))); cr = mix(cr, rim, c1(a[1] * 1.12) * f[CARS]);
        if py <= 690.0 { let t = a[2] * 1.35 * f[TAIL]; let z = screen(cr, [t, 0.09 * t, 0.11 * t]); cr = [z[0], z[1], z[2]]; } r = mix(r, cr, n[2]);
    }
    let e = [g[0] * f[WIN] + g[1] * f[RED] + g[2] * f[HEAD], 0.66 * g[0] * f[WIN] + 0.13 * g[1] * f[RED] + 0.90 * g[2] * f[HEAD], 0.30 * g[0] * f[WIN] + 0.18 * g[1] * f[RED] + 0.72 * g[2] * f[HEAD]]; r = screen(r, e);
    if f[FLAKE] > 0.002 {
        let (wx, wy) = ((px / 19.0).floor(), (py / 17.0).floor()); let h = hash(wx, wy);
        if h >= 0.72 { let (ox, oy) = ((hash(wx + 7.0, wy + 7.0) * 0.7 + 0.15) * 19.0, (hash(wx + 3.0, wy + 3.0) * 0.7 + 0.15) * 17.0); let (x, y) = (px - wx * 19.0 - ox, py - wy * 17.0 - oy);
            r = add(r, mul(mix(c[NLT], [1.0; 3], 0.5), f[FLAKE] * ss((0.5 + h * 1.1 - (x * x + y * y).sqrt()) / 0.8) * (1.0 - 0.6 * n[2]) * (0.15 + 0.5 * hash(wx + 11.0, wy + 11.0)))); }
    }
    let (dx, dy) = (u - 0.56, (v - 0.5) * 0.95); let vg = 1.0 - f[VIG] * c1((dx * dx + dy * dy).sqrt()).powf(2.2) * 1.8; let d = (hash(px, py) - 0.5) / 200.0;
    [c1(r[0] * vg) + d, c1(r[1] * vg) + d, c1(r[2] * vg) + d]
}
/// Draws one moment into out, as RGB bytes, sharing the rows between "threads" workers.
/// step 1 is the full picture, 1672 x 941. step 2 is a quarter of the work, 836 x 470, for while the slider is being dragged.
pub fn draw(m: &Maps, s: &Moment, out: &mut [u8], threads: usize, step: usize) {
    let (w, h) = (W / step, H / step); let rows = std::sync::Mutex::new(out[..w * h * 3].chunks_mut(w * 3).enumerate());
    std::thread::scope(|z| { for _ in 0..threads.max(1) { z.spawn(|| loop {
        let next = rows.lock().unwrap().next(); let Some((y, row)) = next else { break };
        for x in 0..w { let c = pixel(m, s, x * step, y * step); for k in 0..3 { row[x * 3 + k] = (c1(c[k]) * 255.0 + 0.5) as u8; } }
    }); } });
}
/// Draws only a part of the picture, x, y, width and height in pixels, into its own small buffer. For lamps that switch.
pub fn draw_part(m: &Maps, s: &Moment, r: [usize; 4]) -> Vec<u8> {
    let mut o = Vec::with_capacity(r[2] * r[3] * 3);
    for y in r[1]..r[1] + r[3] { for x in r[0]..r[0] + r[2] { let c = pixel(m, s, x, y); for k in 0..3 { o.push((c1(c[k]) * 255.0 + 0.5) as u8); } } } o
}
