// LumeGX theme "Cyber noir", drawn on the CPU. Plain Rust, no crates. Same steps, same order and same numbers as scene.glsl.
// A picture is always 1672 x 941, and so are the maps: one map pixel is one picture pixel. Stretch the finished picture to the window.
#![allow(dead_code, clippy::all)]
pub const W: usize = 1672;
pub const H: usize = 941;
pub const NC: usize = 8;
pub const NF: usize = 33;
// the order of "colors" and "numbers" in stages.json
const TOP: usize = 0;
const HOR: usize = 1;
const SMOG: usize = 2;
const CITY: usize = 3;
const WAT: usize = 4;
const NSH: usize = 5;
const NLT: usize = 6;
const SUN: usize = 7;
const SMOGA: usize = 0;
const HAZE: usize = 1;
const SUNX: usize = 2;
const SUNY: usize = 3;
const SUNR: usize = 4;
const SUNA: usize = 5;
const GAM: usize = 6;
const CARS: usize = 7;
const LIGHTS: usize = 8;
const TAIL: usize = 9;
const RAIN: usize = 10;
pub const RAIN_: usize = RAIN;
const MONO: usize = 11;
const WET: usize = 12;
const DISC: usize = 13;
const LAMP: usize = 14;
const BAR: usize = 15;
const NOOD: usize = 16;
const SHUT: usize = 17;
const SIGN: usize = 18;
const WEVE: usize = 19;
const WLATE: usize = 20;
const EARLY: usize = 21;
const HOLO: usize = 22;
const BILL: usize = 23;
const CEVE: usize = 24;
const CLATE: usize = 25;
const DRY: usize = 26;
const FOGB: usize = 27;
const RAYS: usize = 28;
const DRIFT: usize = 29;
const MNX: usize = 30;
const MNY: usize = 31;
const MNA: usize = 32;

/// An RGB picture in memory, 8 bits a channel, as a PNG decoder gives it.
pub struct Map { pub w: usize, pub h: usize, pub px: Vec<u8> }
/// form, city, glow, when-a and when-b are 1672 x 941. life is the small sheet with the inside of the noodle bar. The people, trains and ships on it are not used any more: live.rs plays them.
pub struct Maps { pub form: Map, pub city: Map, pub glow: Map, pub when_a: Map, pub when_b: Map, pub life: Map, pub open: Open }
/// One moment: colors as 0..1 red, green, blue, and the numbers.
pub struct Moment { pub c: [[f32; 3]; NC], pub f: [f32; NF] }
/// Where the sky is open, 209 x 118, made once from the city map with Open::new. The beams of the sun look through it.
pub struct Open { px: Vec<f32> }
const OW: usize = 209; const OH: usize = 118;
impl Open {
    pub fn new(city: &Map) -> Open { let mut px = vec![0.0; OW * OH]; for y in 0..OH { for x in 0..OW { let (mut s, mut n) = (0.0, 0.0f32); for j in y * 8..(y * 8 + 8).min(H) { for i in x * 8..x * 8 + 8 { let c = city.at(j * W + i); s += (1.0 - c[1]) * (1.0 - 0.75 * c[2]); n += 1.0; } } px[y * OW + x] = s / n.max(1.0); } } Open { px } }
    #[inline(always)] fn at(&self, x: f32, y: f32) -> f32 { let (x, y) = ((x / 8.0 - 0.5).max(0.0).min(OW as f32 - 1.01), (y / 8.0 - 0.5).max(0.0).min(OH as f32 - 1.01)); let (i, j) = (x as usize, y as usize); let (a, b) = (x - i as f32, y - j as f32); let p = &self.px[j * OW + i..j * OW + i + OW + 2]; mx(mx(p[0], p[1], a), mx(p[OW], p[OW + 1], a), b) }
}
/// How much sunlight reaches each place between the towers, one value for every 8 x 8 pixels: from there look back at the sun and count the open sky on the way.
struct Beams { v: Vec<f32> }
impl Beams {
    fn new(m: &Maps, s: &Moment) -> Beams {
        if s.f[RAYS] <= 0.002 { return Beams { v: vec![] }; } let (sx, sy) = (s.f[SUNX], s.f[SUNY]); let mut v = vec![0.0; (OW + 1) * 72];
        for j in 0..72 { for i in 0..OW + 1 { let (x, y) = (i as f32 * 8.0, j as f32 * 8.0); let mut o = 0.0; for k in 0..32 { let t = (k as f32 + 0.5) / 32.0 * 0.97; let qy = mx(y, sy, t); if qy < 470.0 { o += m.open.at(mx(x, sx, t), qy); } } v[j * (OW + 1) + i] = ss((o / 32.0 - 0.16) / 0.62); } } Beams { v }
    }
    #[inline(always)] fn at(&self, x: f32, y: f32) -> f32 { let (x, y) = (x / 8.0, y / 8.0); let (i, j) = (x as usize, y as usize); let (a, b) = (x - i as f32, y - j as f32); let p = &self.v[j * (OW + 1) + i..]; mx(mx(p[0], p[1], a), mx(p[OW + 1], p[OW + 2], a), b) }
}
struct Spr { u: [f32; 4], s: [f32; 2] }
const S_SHOP: Spr = Spr { u: [0.8125000, 0.5488281, 0.1796875, 0.4042969], s: [120.0, 135.0] };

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
#[inline(always)] fn spr(m: &Map, px: f32, py: f32, x: f32, y: f32, s: &Spr) -> V {
    let (a, b) = ((px - x) / s.s[0], (py - y) / s.s[1]); if a < 0.0 || b < 0.0 || a > 1.0 || b > 1.0 { return [0.0; 3]; } m.soft(s.u[0] + a * s.u[2], s.u[1] + b * s.u[3])
}
#[inline] fn rain(px: f32, py: f32, w: f32, len: f32, seed: f32) -> f32 {
    let x = px + py * 0.16; let col = (x / w).floor(); let h = hash(col, seed); let y = py / len + h * 37.0; let cell = y.floor(); let t = y - cell;
    if hash(col * 1.7 + cell, seed + cell) < 0.62 { return 0.0; }
    let d = (fract(x / w) - 0.2 - 0.6 * hash(cell, col + seed)).abs() * w; if d > 0.62 { return 0.0; }
    ss((0.62 - d) / 0.5) * ss(t / 0.5) * ss((1.0 - t) / 0.12) * (0.4 + 0.6 * h)
}
#[inline] fn pixel(m: &Maps, s: &Moment, be: &Beams, ix: usize, iy: usize) -> V {
    let (c, f) = (&s.c, &s.f); let i = iy * W + ix; let (px, py) = (ix as f32 + 0.5, iy as f32 + 0.5); let (u, v) = (px / 1672.0, py / 941.0);
    let (mut a, n, e) = (m.form.at(i), m.city.at(i), m.glow.at(i)); let kr = a[0];
    // which lights are on
    let (wa, wb) = (m.when_a.at(i), m.when_b.at(i)); let sd = ss((px - 600.0) / 60.0); let holo = ss((f[HOLO] - 0.5) * 2.0);
    let mut l = wa[0] * f[LAMP] + wa[1] * mx(f[BAR], holo, sd) + wa[2] * mx(f[NOOD], f[BILL], sd) + wb[0] * mx(f[SIGN], f[CEVE], sd) + wb[1] * mx(f[WEVE], f[CLATE], sd) + wb[2] * mx(f[WLATE], f[LIGHTS], sd)
        + (1.0 - wa[0] - wa[1] - wa[2] - wb[0] - wb[1] - wb[2]).max(0.0) * f[EARLY];
    let day = ss((1.0 - f[LIGHTS]) / 0.75);
    let mut r = [0.0f32; 3];
    let (gx, gy) = ((px - f[SUNX]) * 0.97, py - f[SUNY]); let covered = a[1] >= 0.999 || a[2] >= 0.999; // nothing far shows here: skip it
    if !covered {
        let sl = (gx * gx + gy * gy).sqrt(); let mut disc = 0.0;
        if py <= 477.0 {
            let y = c1(py / 476.0); let mut k = mix(c[TOP], c[HOR], y.powf(1.35)); let cl = if py < 476.0 { m.city.soft(u + f[DRIFT], v)[2] } else { 0.0 };
            k = mix(k, c[SMOG], cl * f[SMOGA] * (0.35 + 0.65 * y)); let sun = ss((f[SUNR] - sl) / 3.0 + 0.5) * (1.0 - 0.35 * cl) * ss((f[DISC] - 0.5) * 2.0);
            k = add(k, mul(c[SUN], f[SUNA] * (sun + 0.42 * (-sl / (f[SUNR] * 1.7)).exp())));
            let hz = c1(n[0] * f[HAZE] + 0.55 * f[HAZE] * ss((py - 330.0) / 150.0)); let mut ci = mix(c[CITY], mix(c[HOR], c[SMOG], 0.35), hz);
            if f[MNA] > 0.0 { let (a, b) = ((px - f[MNX]) * 0.97, py - f[MNY]); let ml = (a * a + b * b).sqrt(); k = add(k, mul(c[SUN], f[MNA] * (ss((30.0 - ml) / 3.0 + 0.5) * (1.0 - 0.35 * cl) * ss((f[MNA] / 0.9 - 0.5) * 2.0) + 0.42 * (-ml / 51.0).exp()))); }
            ci = add(ci, mul(c[SUN], f[SUNA] * (0.10 + 0.22 * hz) * (-sl / (f[SUNR] * 1.9)).exp())); disc = sun; r = mix(k, ci, n[1]);
        } else {
            let mut w = mix(c[WAT], c[HOR], 0.42 * (-(py - 477.0) / 42.0).exp()); w = mix(w, mix(c[CITY], c[HOR], 0.30), n[1] * 0.50); w = mul(w, 1.0 + (n[0] - 0.42) * 0.55); r = mix(w, c[HOR], 0.40 * ss((n[0] - 0.62) / 0.3));
        }
        // sunlight between the towers
        if f[RAYS] > 0.002 && py < 560.0 { r = add(r, mul(c[SUN], f[RAYS] * 0.62 * be.at(px, py) * (-(sl - f[SUNR]).max(0.0) / 300.0).exp() * ss((560.0 - py) / 170.0) * (1.0 - 0.6 * disc * (1.0 - n[1])))); }
    }
    let fogc = mix(c[HOR], c[SMOG], 0.35); let mut fz = 0.0;
    if f[FOGB] > 0.002 && a[2] < 0.999 { fz = 0.35 + 0.65 * m.city.soft(u * 0.8 + 0.1 + f[DRIFT] * 2.0, 0.16 + v * 0.22)[2]; if !covered { let q = f[FOGB] * fz * ss((py - 190.0) / 250.0) * ss((760.0 - py) / 220.0); r = mix(r, fogc, q * 0.95); } }
    // the street
    if px > 445.0 && px < 565.0 && py > 575.0 && py < 710.0 {
        let ed = 575.0 + 135.0 * f[SHUT];
        if py > ed { a[0] = spr(&m.life, px, py, 445.0, 575.0, &S_SHOP)[0] * mx(1.0, 0.55, ss((ed + 9.0 - py) / 9.0)); } else { l *= 1.0 - wa[2] * ss((ed - py) / 2.0); a[0] *= 1.0 - 0.5 * ss((py - ed + 4.0) / 3.0); }
    }
    let mut dry = 1.0;
    if a[1] > 0.0 {
        let mut nr = mix(c[NSH], c[NLT], c1(a[0] * 1.18).powf(f[GAM]));
        if py > 690.0 {
            dry = mx(1.0, ss((n[2] - 0.74) / 0.13), f[DRY]); nr = mul(nr, 1.0 + 0.30 * f[DRY] * (1.0 - dry));
            nr = mix(nr, mix(mix(c[HOR], c[TOP], ss((py - 700.0) / 260.0)), mix(c[NSH], c[NLT], c1(n[0] * 1.1).powf(f[GAM])), n[1]), n[2] * f[WET] * dry * ss((py - 700.0) / 14.0)); dry = mx(1.0, dry, ss((py - 735.0) / 12.0) * (1.0 - a[2]));
        }
        r = mix(r, nr, a[1]);
    }
    if fz > 0.0 { r = mix(r, fogc, f[FOGB] * fz * 0.42 * ss((py - 330.0) / 330.0) * ss((900.0 - py) / 170.0) * (1.0 - a[2])); }
    // the car
    if a[2] > 0.0 {
        let mut cr = mix(mul(c[NSH], mx(0.8, 1.05, day)), mul(c[NLT], mx(0.62, 0.70, day)), c1(kr).powf(mx(1.25, 0.86, day))); cr = mix(cr, mix(c[HOR], c[NLT], 0.5), n[0] * f[CARS]); r = mix(r, cr, a[2]);
    }
    // light on top
    r = screen(r, mul(e, l * mx(0.35, 1.0, dry))); if py < 690.0 && a[2] > 0.0 { let k = n[1] * a[2] * f[TAIL]; r = screen(r, [0.75 * k, 0.05 * k, 0.05 * k]); }
    if f[RAIN] > 0.002 {
        let rn = rain(px, py, 7.0, 120.0, 1.0) * 0.5 + rain(px + 31.0, py + 31.0, 13.0, 190.0, 2.0) * 0.85 + rain(px + 77.0, py + 77.0, 29.0, 300.0, 3.0) * 1.2;
        if rn > 0.0 { r = add(r, mul(add(mul(mix(c[NLT], [0.75, 0.88, 1.0], 0.5), 0.10), mul(e, l * 0.35)), rn * f[RAIN])); }
    }
    if f[MONO] > 0.002 { let k = lum(r); let q = lum(c[SMOG]).max(0.01); let t = |j: usize| k * mx(1.0, c[SMOG][j] / q, 0.6); r = mix(r, [t(0), t(1), t(2)], f[MONO] * (1.0 - ss((r[0] - r[1].max(r[2]) - 0.10) * 4.0))); }
    let (dx, dy) = (u - 0.56, (v - 0.5) * 0.95); let vg = 1.0 - 0.34 * (dx * dx + dy * dy).powf(1.1) * 1.6; let d = (hash(px, py) - 0.5) / 200.0;
    [c1(r[0] * vg) + d, c1(r[1] * vg) + d, c1(r[2] * vg) + d]
}
/// Draws one moment into out, as RGB bytes, sharing the rows between "threads" workers.
/// step 1 is the full picture, 1672 x 941. step 2 is a quarter of the work, 836 x 470, for while the slider is being dragged.
pub fn draw(m: &Maps, s: &Moment, out: &mut [u8], threads: usize, step: usize) {
    let be = Beams::new(m, s); let (w, h) = (W / step, H / step); let rows = std::sync::Mutex::new(out[..w * h * 3].chunks_mut(w * 3).enumerate());
    std::thread::scope(|z| { for _ in 0..threads.max(1) { z.spawn(|| loop {
        let next = rows.lock().unwrap().next(); let Some((y, row)) = next else { break };
        for x in 0..w { let c = pixel(m, s, &be, x * step, y * step); for k in 0..3 { row[x * 3 + k] = (c1(c[k]) * 255.0 + 0.5) as u8; } }
    }); } });
}
/// Draws only a part of the picture, x, y, width and height in pixels, into its own small buffer. For a lamp or a sign that switches.
pub fn draw_part(m: &Maps, s: &Moment, r: [usize; 4]) -> Vec<u8> {
    let be = Beams::new(m, s); let mut o = Vec::with_capacity(r[2] * r[3] * 3);
    for y in r[1]..r[1] + r[3] { for x in r[0]..r[0] + r[2] { let c = pixel(m, s, &be, x, y); for k in 0..3 { o.push((c1(c[k]) * 255.0 + 0.5) as u8); } } } o
}
