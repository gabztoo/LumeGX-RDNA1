//! The New Year edition: a splash in which the name tips up beside its sun, GX pops off like a
//! cork and lands as the last two digits of the year, and a home page at night with fireworks
//! over the city for as long as it is open.
//!
//! Everything is egui meshes: no shader, no font to install, nothing to download.
//!
//! * [`greeting_year`]: is it time, and which year is coming in (noon of Dec 31 to the end of Jan 2).
//! * [`splash_due`] and [`mark_shown`]: the splash plays once a year; a small file remembers.
//! * [`NewYear::paint_splash`]: the splash from [`TURN`] on. Before that the normal logo opens.
//! * [`NewYear::paint_home`]: the night home page, in place of `HeroScene::paint`.
//!
//! To see it on any day, start the launcher with the environment variable `LUMEGX_NEW_YEAR=2027`.

#![allow(clippy::type_complexity, clippy::too_many_arguments)]

use std::path::Path;
use std::sync::Arc;

use egui::epaint::{Mesh, Vertex};
use egui::{pos2, vec2, Color32, ColorImage, Painter, Pos2, Rect, TextureHandle, TextureId, TextureOptions, Ui, Vec2};

use crate::assets::{HeroAssets, Rgba};
use crate::easing::{CubicBezier, Timing, Tween};
use crate::light::{self, Sunlight};
use crate::hero::{Framing, HeroScene, Placement, Scrims};
use crate::motion;

#[path = "new_year_glyphs.rs"]
#[rustfmt::skip]
#[allow(clippy::approx_constant)] // a letter's point is not pi
mod glyphs;
#[path = "new_year_places.rs"]
mod places;
pub use places::Place;
pub use glyphs::Outline;

// ------------------------------------------------------------------ when

/// The first and the last day of it, as (month, day). Change them here.
pub const FIRST_DAY: (u32, u32) = (12, 31);
pub const LAST_DAY: (u32, u32) = (1, 2);
/// The hour of the first day it starts at, by the player's own clock: noon.
pub const FIRST_HOUR: u32 = 12;

/// The year to greet if `today` (year, month, day) is one of those days.
pub fn season((year, month, day): (i32, u32, u32)) -> Option<i32> {
    if (month, day) >= FIRST_DAY {
        Some(year + 1)
    } else if (month, day) <= LAST_DAY {
        Some(year)
    } else {
        None
    }
}

/// The same with the hour of the day: the first day counts from [`FIRST_HOUR`] on.
pub fn season_at((year, month, day): (i32, u32, u32), hour: u32) -> Option<i32> {
    if (month, day) == FIRST_DAY && hour < FIRST_HOUR {
        return None;
    }
    season((year, month, day))
}

/// The year to greet right now, by this computer's own date and hour. `None` for the rest of the year.
pub fn greeting_year() -> Option<i32> {
    forced().or_else(|| {
        let (day, hour) = now();
        season_at(day, hour)
    })
}

/// `LUMEGX_NEW_YEAR=2027` shows it on any day, and the splash on every start. `2570`, the same year
/// in the Buddhist era, also acts as if this PC counted its dates that way.
fn forced() -> Option<i32> {
    let y = asked()?;
    Some(if BUDDHIST_YEARS.contains(&y) { y - BUDDHIST_ERA } else { y })
}
fn asked() -> Option<i32> {
    std::env::var("LUMEGX_NEW_YEAR").ok()?.trim().parse().ok().filter(|y| (2000..=2099).contains(y) || BUDDHIST_YEARS.contains(y))
}

/// The Buddhist era, as Thailand counts it, is this many years ahead; its year turns on the same day.
const BUDDHIST_ERA: i32 = 543;
const BUDDHIST_YEARS: std::ops::RangeInclusive<i32> = 2000 + BUDDHIST_ERA..=2099 + BUDDHIST_ERA;

/// Whether this PC shows its own dates in Buddhist years: the calendar in Windows' region settings.
/// (`now` is not touched by that setting: `GetLocalTime` gives the common year on every PC.)
fn buddhist_dates() -> bool {
    match asked() {
        Some(y) => BUDDHIST_YEARS.contains(&y),
        None => calendar_is_thai(),
    }
}
#[cfg(windows)]
fn calendar_is_thai() -> bool {
    const LOCALE_ICALENDARTYPE: u32 = 0x1009;
    const LOCALE_RETURN_NUMBER: u32 = 0x2000_0000;
    const CAL_THAI: u32 = 7;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetLocaleInfoEx(locale: *const u16, what: u32, out: *mut u32, chars: i32) -> i32;
    }
    let mut calendar = 0u32;
    // SAFETY: no locale name is the user's own; with LOCALE_RETURN_NUMBER the answer is one u32, which
    // counts as two characters, and there is room for exactly that. 0 means that it could not be read.
    let got = unsafe { GetLocaleInfoEx(std::ptr::null(), LOCALE_ICALENDARTYPE | LOCALE_RETURN_NUMBER, &mut calendar, 2) };
    got != 0 && calendar == CAL_THAI
}
#[cfg(not(windows))]
fn calendar_is_thai() -> bool {
    false
}

/// The year to greet if the splash has not played for it yet. `marker` is a small file of the
/// launcher's own, next to its other ones.
pub fn splash_due(marker: &Path) -> Option<i32> {
    if let Some(y) = forced() {
        return Some(y);
    }
    let (day, hour) = now();
    let year = season_at(day, hour)?;
    let shown = std::fs::read_to_string(marker).ok().and_then(|s| s.trim().parse::<i32>().ok());
    (shown != Some(year)).then_some(year)
}

/// Remember that the splash has played for `year`.
pub fn mark_shown(marker: &Path, year: i32) -> std::io::Result<()> {
    std::fs::write(marker, year.to_string())
}

/// Today's date and the hour where the player is.
#[cfg(windows)]
fn now() -> ((i32, u32, u32), u32) {
    #[repr(C)]
    #[derive(Default)]
    struct SystemTime([u16; 8]); // year, month, weekday, day, hour, minute, second, ms
    #[link(name = "kernel32")]
    extern "system" {
        fn GetLocalTime(out: *mut SystemTime);
    }
    let mut t = SystemTime::default();
    // SAFETY: the call only fills in the eight words it is given.
    unsafe { GetLocalTime(&mut t) };
    ((t.0[0] as i32, t.0[1] as u32, t.0[3] as u32), t.0[4] as u32)
}

/// Today's date and the hour, in UTC: the standard library has no local time.
#[cfg(not(windows))]
fn now() -> ((i32, u32, u32), u32) {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    (civil((secs / 86_400) as i64), (secs % 86_400 / 3600) as u32)
}

/// Days since 1970-01-01 to (year, month, day).
#[cfg(any(not(windows), test))]
fn civil(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    ((yoe + era * 400 + i64::from(m <= 2)) as i32, m as u32, (doy - (153 * mp + 2) / 5 + 1) as u32)
}

// ------------------------------------------------------------------ the splash's timeline, in seconds

/// The normal splash would lift at 2.34; this one hangs on a moment, then the name tips up.
pub const TURN: f32 = 2.8;
const POP: f32 = 3.75;
const YEAR: f32 = POP + 0.50;
/// The greeting waits until the year has landed and can be read; its words come in on the bells.
const HAPPY: f32 = POP + 1.25;
const HAPPY_WORDS: [f32; 4] = [HAPPY, HAPPY + 0.17, HAPPY + 0.34, HAPPY + 0.50];
/// Then a breath, and the quiet line is written.
const PEACE: f32 = POP + 2.55;
const PEACE_LAST: f32 = 1.45;
/// The dark starts to lift off the launcher, and the menu music starts.
pub const LIFT: f32 = POP + 7.05;
/// The launcher is in.
pub const END: f32 = POP + 7.85;

/// The splash's sound: the usual Sunrise opening, then the pop, the fireworks and the greeting.
pub static INTRO_OGG: &[u8] = include_bytes!("../assets/new-year/lumegx_intro_new_year.ogg");

/// How much of the splash is still there at `t`: 1 until [`LIFT`], 0 from [`END`].
pub fn stay(t: f32) -> f32 {
    1.0 - sm((t - LIFT) / (END - LIFT))
}
/// The splash leaves in the order it is read, the sun last: it is what lights the launcher.
const LEAVE: Leave = Leave { sky: [LIFT - 0.30, LIFT + 0.36], happy: [LIFT - 0.40, LIFT], year: [LIFT - 0.30, LIFT + 0.10], peace: [LIFT - 0.16, LIFT + 0.22], name: [LIFT - 0.02, LIFT + 0.34], sun: [LIFT + 0.05, LIFT + 0.55] };
struct Leave {
    sky: [f32; 2],
    happy: [f32; 2],
    year: [f32; 2],
    peace: [f32; 2],
    name: [f32; 2],
    sun: [f32; 2],
}
fn left(t: f32, [a, b]: [f32; 2]) -> f32 {
    1.0 - sm(seg(t, a, b))
}

// ------------------------------------------------------------------ small maths

const TAU: f32 = std::f32::consts::TAU;
type Rgb = [f32; 3];
const GOLD: Rgb = [255.0, 204.0, 85.0];
const CORAL: Rgb = [254.0, 115.0, 100.0];
const PINK: Rgb = [251.0, 26.0, 115.0];
const ORANGE: Rgb = [255.0, 154.0, 61.0];
const WHITE: Rgb = [255.0; 3];
const CREAM: Rgb = [255.0, 246.0, 228.0];
const VIOLET: Rgb = [150.0, 112.0, 255.0];
const BLUE: Rgb = [110.0, 160.0, 255.0];
const MINT: Rgb = [120.0, 235.0, 200.0];
const AMBER: Rgb = [255.0, 158.0, 48.0];
const RED: Rgb = [255.0, 82.0, 74.0];
const AQUA: Rgb = [120.0, 225.0, 240.0];
const GREEN: Rgb = [110.0, 245.0, 110.0];
const ROSE: Rgb = [255.0, 140.0, 190.0];
const SILVER: Rgb = [225.0, 232.0, 255.0];
const LEMON: Rgb = [255.0, 230.0, 90.0];
const SKY: Rgb = [70.0, 140.0, 255.0];
const GRAPE: Rgb = [165.0, 85.0, 255.0];
const TEAL: Rgb = [50.0, 230.0, 185.0];
const ROSY: Rgb = [214.0, 70.0, 120.0];
const SUNLIGHT: Rgb = [255.0, 196.0, 112.0];

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
fn mixc(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [mix(a[0], b[0], t), mix(a[1], b[1], t), mix(a[2], b[2], t)]
}
fn sm(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}
fn seg(t: f32, a: f32, b: f32) -> f32 {
    ((t - a) / (b - a)).clamp(0.0, 1.0)
}
fn out_back(x: f32, s: f32) -> f32 {
    let x = x.clamp(0.0, 1.0) - 1.0;
    1.0 + (s + 1.0) * x * x * x + s * x * x
}
/// Paint that covers what is under it.
fn over(c: Rgb, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c[0] as u8, c[1] as u8, c[2] as u8, (a.clamp(0.0, 1.0) * 255.0).round() as u8)
}
/// Light that adds to what is under it (egui's blending adds where alpha is 0).
fn light(c: Rgb, a: f32) -> Color32 {
    let k = |x: f32| (x * a).clamp(0.0, 255.0).round() as u8;
    Color32::from_rgba_premultiplied(k(c[0]), k(c[1]), k(c[2]), 0)
}

/// The same small random numbers as the web draft, so both show the same fireworks.
struct Rng(u32);
impl Rng {
    fn new(seed: u32) -> Self {
        Self(seed.max(1))
    }
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (f64::from(self.0) / 4_294_967_296.0) as f32
    }
    fn pick(&mut self, n: usize) -> usize {
        ((self.next() * n as f32) as usize).min(n - 1)
    }
    fn gauss(&mut self) -> f32 {
        (self.next() + self.next() + self.next() - 1.5) / 1.5
    }
}
fn hash(a: f32, b: f32) -> f32 {
    let v = (f64::from(a) * 127.1 + f64::from(b) * 311.7).sin() * 43_758.545_3;
    (v - v.floor()) as f32
}

// ------------------------------------------------------------------ one brush for everything

/// Soft shapes for light, edges and lines, in one small picture: all of a frame's fireworks and
/// letters go into one mesh, one draw call.
const ATLAS: [usize; 2] = [256, 128];

fn atlas() -> ColorImage {
    let mut px = vec![Color32::TRANSPARENT; ATLAS[0] * ATLAS[1]];
    for y in 0..128 {
        for x in 0..256 {
            let (fx, fy) = (x as f32, y as f32);
            let a = if x < 128 {
                // a broad glow
                glow_at(vec2(fx - 63.5, fy - 63.5).length() / 63.0)
            } else if x < 192 && y < 64 {
                // a dot with a soft rim
                let r = vec2(fx - 159.5, fy - 31.5).length() / 31.0;
                1.0 - sm((r - 0.55) / 0.45)
            } else if x < 192 {
                // a tight glow round a bright core
                let r = (vec2(fx - 159.5, fy - 95.5).length() / 31.0).min(1.0);
                (1.0 - r).powi(3) * 0.9 + (1.0 - r).powi(8) * 0.1
            } else if x < 224 {
                // across a line
                let r = (fy - 63.5).abs() / 63.0;
                1.0 - sm((r - 0.35) / 0.65)
            } else {
                1.0
            };
            px[y * ATLAS[0] + x] = Color32::from_white_alpha((a * 255.0).round() as u8);
        }
    }
    ColorImage::new(ATLAS, px)
}
/// The broad glow, from 1 at its middle to 0 at its rim, with no edge or ring anywhere on the way.
fn glow_at(r: f32) -> f32 {
    if r >= 1.0 {
        return 0.0;
    }
    let r2 = r * r;
    (-4.0 * r2).exp() * (1.0 - r2 * r2 * r2)
}
const GLOW: [f32; 4] = [0.5, 0.5, 127.5, 127.5];
const DOT: [f32; 4] = [128.5, 0.5, 191.5, 63.5];
const CORE: [f32; 4] = [128.5, 64.5, 191.5, 127.5];
const SOLID: Pos2 = pos2(240.0 / ATLAS[0] as f32, 64.0 / ATLAS[1] as f32);
fn uv(x: f32, y: f32) -> Pos2 {
    pos2(x / ATLAS[0] as f32, y / ATLAS[1] as f32)
}

struct Ink {
    mesh: Mesh,
    /// Points per physical pixel: the width of a smooth edge.
    px: f32,
}

impl Ink {
    fn new(tex: TextureId, ctx: &egui::Context) -> Self {
        Self { mesh: Mesh::with_texture(tex), px: 1.0 / ctx.pixels_per_point() }
    }
    fn vert(&mut self, pos: Pos2, uv: Pos2, color: Color32) -> u32 {
        self.mesh.vertices.push(Vertex { pos, uv, color });
        self.mesh.vertices.len() as u32 - 1
    }
    fn stamp(&mut self, at: Pos2, r: Vec2, part: [f32; 4], color: Color32) {
        if color == Color32::TRANSPARENT {
            return;
        }
        let [x0, y0, x1, y1] = part;
        let a = self.vert(at - r, uv(x0, y0), color);
        self.vert(at + vec2(r.x, -r.y), uv(x1, y0), color);
        self.vert(at + vec2(-r.x, r.y), uv(x0, y1), color);
        self.vert(at + r, uv(x1, y1), color);
        self.mesh.indices.extend_from_slice(&[a, a + 1, a + 2, a + 2, a + 1, a + 3]);
    }
    fn glow(&mut self, at: Pos2, r: f32, c: Rgb, a: f32) {
        self.stamp(at, Vec2::splat(r), GLOW, light(c, a));
    }
    /// A round spot `r` wide from its middle, its rim one pixel soft at any size.
    fn dot(&mut self, at: Pos2, r: f32, color: Color32) {
        self.stamp(at, Vec2::splat(r * 1.28 + 0.3 * self.px), DOT, color);
    }
    /// A line through `pts` (place, width, colour), soft across.
    fn line(&mut self, pts: &[(Pos2, f32, Color32)]) {
        let mut last = None;
        for i in 0..pts.len() {
            let (p, w, c) = pts[i];
            let (a, b) = (pts[i.saturating_sub(1)].0, pts[(i + 1).min(pts.len() - 1)].0);
            let d = b - a;
            let n = if d.length_sq() < 1e-6 { vec2(0.0, 1.0) } else { d.normalized().rot90() } * (w * 0.74 + 0.35 * self.px);
            let k = self.vert(p + n, uv(208.0, 0.5), c);
            self.vert(p - n, uv(208.0, 127.5), c);
            if let Some(j) = last {
                self.mesh.indices.extend_from_slice(&[j, j + 1, k, k, j + 1, k + 1]);
            }
            last = Some(k);
        }
    }
    fn ring(&mut self, at: Pos2, r: f32, w: f32, color: Color32) {
        let pts: Vec<_> = (0..=20).map(|i| (at + Vec2::angled(TAU * i as f32 / 20.0) * r, w, color)).collect();
        self.line(&pts);
    }
    /// Which way is out, at each point of closed outlines (`rings`: where each one ends). As long as
    /// the corner needs, so that a step of 1 along it moves both edges out by 1.
    fn outward(p: &[(Pos2, Color32)], rings: impl Iterator<Item = usize>) -> Vec<Vec2> {
        let mut normal = vec![Vec2::ZERO; p.len()];
        let mut from = 0;
        for to in rings {
            for i in from..to {
                let a = p[if i == from { to - 1 } else { i - 1 }].0;
                let b = p[if i + 1 == to { from } else { i + 1 }].0;
                let (u, v) = ((p[i].0 - a).normalized(), (b - p[i].0).normalized());
                let m = (u + v).rot90();
                let l = m.length_sq();
                normal[i] = if l < 0.2 { (if l < 1e-6 { u.rot90() } else { m.normalized() }) * 1.5 } else { m * (2.0 / l) };
            }
            from = to;
        }
        normal
    }
    /// A band along closed outlines, from the vertices at `a` to those at `b`.
    fn band(&mut self, rings: impl Iterator<Item = usize>, a: u32, b: u32) {
        let mut from = 0;
        for to in rings {
            let to = to as u32;
            for i in from..to {
                let j = if i + 1 == to { from } else { i + 1 };
                self.mesh.indices.extend_from_slice(&[a + i, b + i, a + j, a + j, b + i, b + j]);
            }
            from = to;
        }
    }
    /// A filled letter: `at` gives each of its points a place and a colour. The edge is feathered
    /// by one pixel, wherever the letter has been bent to.
    fn fill(&mut self, o: &Outline, at: impl Fn([f32; 2]) -> (Pos2, Color32)) {
        let p: Vec<(Pos2, Color32)> = o.pts.iter().map(|&q| at(q)).collect();
        let rings = || o.rings.iter().map(|&r| r as usize);
        let base = self.soft(&p, &Self::outward(&p, rings()));
        self.mesh.indices.extend(o.tris.iter().map(|&i| base + u32::from(i)));
        self.band(rings(), base, base + p.len() as u32);
    }
    /// The points of a feathered shape: all of them half a pixel in, then half a pixel out.
    fn soft(&mut self, p: &[(Pos2, Color32)], normal: &[Vec2]) -> u32 {
        let base = self.mesh.vertices.len() as u32;
        let h = self.px * 0.5;
        for (&(q, c), &d) in p.iter().zip(normal) {
            self.vert(q - d * h, SOLID, c);
        }
        for (&(q, _), &d) in p.iter().zip(normal) {
            self.vert(q + d * h, SOLID, Color32::TRANSPARENT);
        }
        base
    }
    /// Light that catches a letter's edges: a soft band `w` wide, just inside its outline. `c`
    /// gives its colour from the place and the way that part of the edge faces.
    fn rim(&mut self, o: &Outline, w: f32, at: impl Fn([f32; 2]) -> Pos2, c: impl Fn(Pos2, Vec2) -> Color32) {
        let p: Vec<(Pos2, Color32)> = o.pts.iter().map(|&q| (at(q), Color32::TRANSPARENT)).collect();
        let rings = || o.rings.iter().map(|&r| r as usize);
        let normal = Self::outward(&p, rings());
        let base = self.mesh.vertices.len() as u32;
        let h = self.px * 0.5;
        for (&(q, _), &d) in p.iter().zip(&normal) {
            let col = c(q, d.normalized());
            self.vert(q - d * h, SOLID, col);
        }
        for (&(q, _), &d) in p.iter().zip(&normal) {
            self.vert(q - d.normalized() * d.length().min(1.3) * w, SOLID, Color32::TRANSPARENT);
        }
        self.band(rings(), base, base + p.len() as u32);
    }
    /// Cut away everything added since `from` (an index count) on the far side of a line:
    /// what stays has `(p - a) . n <= 0`.
    fn cut(&mut self, from: usize, a: Pos2, n: Vec2) {
        let old = self.mesh.indices.split_off(from);
        for t in old.chunks_exact(3) {
            let v = [0, 1, 2].map(|i| self.mesh.vertices[t[i] as usize]);
            let d = v.map(|q| (q.pos - a).dot(n));
            if d.iter().all(|&x| x <= 0.0) {
                self.mesh.indices.extend_from_slice(t);
                continue;
            }
            let mut keep: Vec<u32> = Vec::with_capacity(4);
            for i in 0..3 {
                let j = (i + 1) % 3;
                if d[i] <= 0.0 {
                    keep.push(t[i]);
                }
                if (d[i] <= 0.0) != (d[j] <= 0.0) {
                    let k = d[i] / (d[i] - d[j]);
                    let c = v[i].color.lerp_to_gamma(v[j].color, k);
                    keep.push(self.vert(v[i].pos.lerp(v[j].pos, k), v[i].uv.lerp(v[j].uv, k), c));
                }
            }
            for i in 1..keep.len().saturating_sub(1) {
                self.mesh.indices.extend_from_slice(&[keep[0], keep[i], keep[i + 1]]);
            }
        }
    }
}

// ------------------------------------------------------------------ fireworks

/// One star of a burst: which way it flies, how fast, its own random number, its colour (first or
/// second), and which way its pieces go if it splits.
#[derive(Clone, Copy)]
struct Star {
    x: f32,
    y: f32,
    z: f32,
    sp: f32,
    s: f32,
    second: bool,
    cx: f32,
    cy: f32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Chrys,
    Peony,
    Saturn,
    Willow,
    Palm,
    Cross,
    Ring,
    Heart,
    Star,
    Spiral,
}

/// How a kind flies: number of stars, drag, fall, seconds it lasts, its trail (shortest,
/// longest, in seconds), line width, whether it glitters, when its stars split (0 = never).
#[derive(Clone, Copy)]
struct Flight {
    n: usize,
    k: f32,
    g: f32,
    life: f32,
    tail: [f32; 2],
    w: f32,
    glitter: bool,
    split: f32,
}
const fn flight(n: usize, k: f32, g: f32, life: f32, tail: [f32; 2]) -> Flight {
    Flight { n, k, g, life, tail, w: 1.0, glitter: false, split: 0.0 }
}

/// In the splash: big and quick.
fn near(kind: Kind) -> Flight {
    match kind {
        Kind::Chrys => flight(150, 3.0, 66.0, 1.9, [0.05, 0.60]),
        Kind::Saturn => flight(110, 3.4, 56.0, 1.6, [0.04, 0.30]),
        Kind::Willow => Flight { glitter: true, ..flight(132, 1.7, 66.0, 4.1, [0.10, 1.35]) },
        Kind::Palm => Flight { glitter: true, w: 2.1 / 1.55, ..flight(17, 2.5, 86.0, 1.9, [0.06, 0.62]) },
        Kind::Cross => Flight { split: 0.42, ..flight(96, 3.0, 52.0, 1.8, [0.05, 0.22]) },
        _ => flight(120, 3.6, 60.0, 1.5, [0.04, 0.24]),
    }
}
/// Over the city: small, far away and slow.
fn far(kind: Kind) -> Flight {
    match kind {
        Kind::Peony => flight(34, 1.75, 0.62, 3.0, [0.05, 0.34]),
        Kind::Chrys => flight(40, 1.6, 0.60, 3.4, [0.05, 0.75]),
        Kind::Willow => flight(26, 1.15, 0.58, 4.8, [0.1, 1.3]),
        Kind::Palm => Flight { w: 1.25, ..flight(14, 1.5, 0.75, 3.4, [0.05, 0.95]) },
        Kind::Saturn => flight(40, 1.7, 0.55, 3.1, [0.05, 0.3]),
        Kind::Ring => flight(20, 1.7, 0.5, 2.9, [0.04, 0.2]),
        Kind::Heart => flight(22, 1.7, 0.42, 3.0, [0.03, 0.12]),
        Kind::Star => flight(25, 1.7, 0.42, 2.9, [0.03, 0.12]),
        Kind::Spiral => flight(22, 1.6, 0.5, 3.0, [0.03, 0.22]),
        Kind::Cross => Flight { split: 0.8, ..flight(36, 1.6, 0.5, 3.2, [0.04, 0.25]) },
    }
}
const KINDS: [Kind; 10] = [Kind::Chrys, Kind::Peony, Kind::Saturn, Kind::Willow, Kind::Palm, Kind::Cross, Kind::Ring, Kind::Heart, Kind::Star, Kind::Spiral];
impl Kind {
    /// Only the star set's random seed depends on this.
    fn letters(self) -> u32 {
        match self {
            Kind::Palm | Kind::Ring | Kind::Star => 4,
            Kind::Chrys | Kind::Peony | Kind::Cross | Kind::Heart => 5,
            Kind::Saturn | Kind::Willow | Kind::Spiral => 6,
        }
    }
}

fn stars(kind: Kind, n: usize, seed: u32) -> Vec<Star> {
    const GOLDEN: f32 = 2.399_963;
    let mut r = Rng::new(seed);
    let mut out: Vec<Star> = Vec::with_capacity(n);
    let mut add = |r: &mut Rng, x: f32, y: f32, z: f32, sp: f32, second: bool| out.push(Star { x, y, z, sp, s: r.next(), second, cx: 0.0, cy: 0.0 });
    let part = |k: f32| (n as f32 * k).round() as usize;
    // stars spread evenly over a ball
    let ball = |r: &mut Rng, add: &mut dyn FnMut(&mut Rng, f32, f32, f32, f32, bool), m: usize, sp: f32, second: bool, jit: f32| {
        for i in 0..m {
            let z = 1.0 - 2.0 * (i as f32 + 0.5) / m as f32;
            let a = i as f32 * GOLDEN + r.next() * 0.3;
            let q = (1.0 - z * z).sqrt();
            let sp = sp * (1.0 + jit * (r.next() - 0.5));
            add(r, a.cos() * q, a.sin() * q, z, sp, second);
        }
    };
    let ring = |r: &mut Rng, add: &mut dyn FnMut(&mut Rng, f32, f32, f32, f32, bool), m: usize, sp: f32, second: bool, tilt: f32, flat: f32| {
        let (s, c) = tilt.sin_cos();
        for i in 0..m {
            let a = i as f32 / m as f32 * TAU;
            let (u, v) = (a.cos(), a.sin() * flat);
            add(r, u * c - v * s, u * s + v * c, a.sin(), sp, second);
        }
    };
    match kind {
        Kind::Cross => {
            let m = n / 4;
            for i in 0..m {
                let z = 1.0 - 2.0 * (i as f32 + 0.5) / m as f32;
                let a = i as f32 * GOLDEN;
                let q = (1.0 - z * z).sqrt();
                let h = r.next() * TAU;
                for j in 0..4 {
                    let d = h + j as f32 * TAU / 4.0;
                    out.push(Star { x: a.cos() * q, y: a.sin() * q, z, sp: 1.0, s: r.next(), second: j & 1 == 1, cx: d.cos() * 0.3, cy: d.sin() * 0.3 });
                }
            }
        }
        Kind::Palm => {
            for i in 0..n {
                let a = i as f32 / n as f32 * TAU + (r.next() - 0.5) * 0.25;
                let sp = 0.78 + 0.3 * r.next();
                add(&mut r, a.cos(), a.sin() * 0.86 - 0.14, 0.3, sp, i & 1 == 1);
            }
        }
        Kind::Saturn => {
            ball(&mut r, &mut add, part(0.66), 0.72, false, 0.06);
            ring(&mut r, &mut add, part(0.34), 1.22, true, -0.38, 0.3);
        }
        Kind::Ring => {
            let tilt = -0.5 + r.next();
            let flat = 0.5 + 0.5 * r.next();
            ring(&mut r, &mut add, n, 1.0, false, tilt, flat);
        }
        Kind::Heart => {
            for i in 0..n {
                let a = i as f32 / n as f32 * TAU;
                let y = 13.0 * a.cos() - 5.0 * (2.0 * a).cos() - 2.0 * (3.0 * a).cos() - (4.0 * a).cos();
                add(&mut r, 16.0 * a.sin().powi(3) / 17.0, -y / 17.0, 0.0, 1.0, false);
            }
        }
        Kind::Star => {
            for i in 0..n {
                let u = i as f32 / n as f32 * 5.0;
                let a = (u.floor() * 144.0 - 90.0).to_radians();
                let (p, q) = (Vec2::angled(a), Vec2::angled(a + 144_f32.to_radians()));
                add(&mut r, mix(p.x, q.x, u.fract()), mix(p.y, q.y, u.fract()), 0.0, 1.0, false);
            }
        }
        Kind::Spiral => {
            for i in 0..n {
                let u = i as f32 / n as f32;
                let a = u * TAU * 2.2;
                add(&mut r, a.cos(), a.sin() * 0.9, 0.0, 0.18 + 0.85 * u, i % 3 == 0);
            }
        }
        Kind::Willow => ball(&mut r, &mut add, n, 1.0, false, 0.34),
        Kind::Chrys | Kind::Peony => {
            ball(&mut r, &mut add, part(0.8), 1.0, false, 0.1);
            ball(&mut r, &mut add, part(0.2), 0.42, true, 0.1);
        }
    }
    out
}

/// Where a star is `q` seconds after its burst, from the burst's middle: the air slows it, then it falls.
fn fly(f: &Flight, g: f32, radius: f32, s: &Star, q: f32) -> Vec2 {
    let e = 1.0 - (-f.k * q).exp();
    let d = radius * e * s.sp * (1.0 + 0.16 * s.z);
    let mut p = vec2(s.x * d, s.y * d + f.g * g * (q - e / f.k));
    if f.split > 0.0 && q > f.split {
        p += vec2(s.cx, s.cy) * radius * (1.0 - (-3.4 * (q - f.split)).exp());
    }
    p
}

// ------------------------------------------------------------------ the splash's own show

struct Show {
    t: f32,
    at: Pos2,
    r: f32,
    kind: Kind,
    c: Rgb,
    c2: Rgb,
    a: f32,
    haze: Rgb,
    sway: f32,
    stars: Vec<Star>,
}

fn show() -> Vec<Show> {
    use Kind::{Chrys, Cross, Palm, Peony, Saturn, Willow};
    // seconds after the pop, place on the 1140 x 702 page, size, kind, colours, brightness:
    // big and quick for the pop, one behind the year as it lands, then slow gold while you read
    const LIST: [(f32, f32, f32, f32, Kind, Rgb, Rgb, f32); 18] = [
        (0.05, 206.0, 214.0, 190.0, Chrys, GOLD, CORAL, 1.0),
        (0.16, 952.0, 196.0, 205.0, Chrys, PINK, VIOLET, 1.0),
        (0.34, 74.0, 442.0, 62.0, Peony, AQUA, WHITE, 0.5),
        (0.44, 1072.0, 420.0, 70.0, Peony, GOLD, WHITE, 0.5),
        (0.56, 570.0, 128.0, 345.0, Chrys, GOLD, PINK, 0.9),
        (1.02, 150.0, 440.0, 128.0, Cross, CORAL, GOLD, 1.0),
        (1.24, 1000.0, 452.0, 138.0, Saturn, VIOLET, GOLD, 1.0),
        (1.52, 330.0, 92.0, 58.0, Peony, PINK, CREAM, 0.45),
        (1.70, 836.0, 84.0, 66.0, Peony, AQUA, CREAM, 0.45),
        (1.92, 196.0, 196.0, 208.0, Willow, GOLD, ORANGE, 1.0),
        (2.34, 950.0, 190.0, 170.0, Palm, ORANGE, GOLD, 1.0),
        (2.72, 90.0, 470.0, 96.0, Peony, PINK, GOLD, 0.8),
        (3.02, 1050.0, 470.0, 100.0, Chrys, AQUA, VIOLET, 0.8),
        (3.42, 944.0, 176.0, 214.0, Willow, GOLD, CORAL, 1.0),
        (3.92, 262.0, 420.0, 78.0, Saturn, CORAL, CREAM, 0.7),
        (4.42, 184.0, 178.0, 200.0, Willow, GOLD, PINK, 0.95),
        (4.84, 1040.0, 440.0, 88.0, Peony, VIOLET, CREAM, 0.65),
        (5.40, 916.0, 210.0, 176.0, Willow, GOLD, ORANGE, 0.85),
    ];
    LIST.iter()
        .enumerate()
        .map(|(i, &(t, x, y, r, kind, c, c2, a))| {
            let i = i as u32;
            let many = if r < 90.0 { 0.45 } else if r > 300.0 { 1.5 } else { 1.0 };
            let n = (near(kind).n as f32 * many).round() as usize;
            Show { t, at: pos2(x, y), r, kind, c, c2, a, haze: mixc(c2, [150.0, 96.0, 190.0], 0.7), sway: (Rng::new(41 + i * 13).next() - 0.5) * 70.0, stars: stars(kind, n, 900 + i * 37) }
        })
        .collect()
}

/// Design points (the 1140 x 702 page of the draft) to the window. The letters keep the size the
/// normal splash gives them and stay in the middle; the sky opens out with the window.
#[derive(Clone, Copy)]
struct View {
    mid: Pos2,
    k: f32,
    open: Vec2,
    round: f32,
}
impl View {
    fn new(screen: Rect) -> Self {
        let size = (screen.width() * 0.07).clamp(40.0, 84.0); // as in the normal splash
        let open = vec2(screen.width() / 1140.0, screen.height() / 702.0);
        Self { mid: screen.center(), k: size / FS, open, round: open.min_elem() }
    }
    fn at(&self, p: Pos2) -> Pos2 {
        self.mid + (p - MID) * self.k
    }
    fn sky(&self, p: Pos2) -> Pos2 {
        self.mid + (p - MID) * self.open
    }
}
const MID: Pos2 = pos2(570.0, 351.0);

fn paint_show(ink: &mut Ink, show: &[Show], v: &View, tau: f32, bottom: f32, dim: f32) {
    // behind the stars: each flash lights the haze, and a little smoke stays and drifts
    let place = |b: &Show| if b.r > 300.0 { (v.at(b.at), v.k) } else { (v.sky(b.at), v.round) };
    for b in show {
        let f = near(b.kind);
        let q = tau - b.t;
        if q < 0.0 || q > f.life + 1.4 {
            continue;
        }
        let (at, k) = place(b);
        let flash = (q / 0.05).min(1.0) * (-q * 3.2).exp() * b.a * dim;
        // (Gold light on a dark blue sky goes grey, so the haze takes a deeper shade of it.)
        ink.glow(at, b.r * 2.0 * k, mixc(b.c, ROSY, 0.55), 0.15 * flash);
        ink.glow(at, b.r * 0.9 * k, b.c, 0.16 * flash);
        let smoke = b.a * dim * 0.075 * sm(q / 0.5) * (1.0 - sm((q - 0.8) / (f.life + 0.6)));
        if smoke > 0.006 && b.r > 80.0 {
            for i in 0..2 {
                let (h, w) = (hash(b.at.x, i as f32), hash(b.at.y, i as f32 + 5.0));
                let r = b.r * (0.62 + 0.3 * h + 0.1 * q) * k;
                let off = vec2((h - 0.5) * b.r * 1.1 + 9.0 * q, (w - 0.4) * b.r * 0.9 + 7.0 * q) * k;
                ink.stamp(at + off, vec2(r, r * 0.8), GLOW, light(b.haze, smoke));
            }
        }
    }
    for b in show {
        let (at, k) = place(b);
        paint_burst(ink, b, at, k, tau, bottom, dim);
    }
}

fn paint_burst(ink: &mut Ink, b: &Show, at: Pos2, k: f32, tau: f32, bottom: f32, dim: f32) {
    let f = near(b.kind);
    let q = tau - b.t;
    let a = b.a * dim;
    if q < 0.0 {
        // the shell on its way up, shedding sparks
        let p = 1.0 + q / 0.55;
        if p <= 0.0 || tau < 0.05 || b.r > 300.0 {
            return;
        }
        let pos = |u: f32| pos2(at.x + b.sway * k * (1.0 - u), mix(bottom + 20.0, at.y, 1.0 - (1.0 - u).powf(2.2)));
        let trail: Vec<_> = (0..6)
            .map(|j| {
                let s = j as f32 / 5.0;
                (pos((p - s * 0.2).max(0.0)), (1.9 - 1.5 * s) * k, over(mixc(CREAM, GOLD, s), a * 0.8 * (1.0 - s)))
            })
            .collect();
        ink.line(&trail);
        return;
    }
    if q > f.life {
        return;
    }
    let u = q / f.life;
    let willow = b.kind == Kind::Willow;
    let big = (0.55 + b.r / 260.0).min(1.35) * k;
    let fade = (1.0 - sm((u - 0.45) / 0.55)) * a;
    let tail = f.tail[1].min(f.tail[0] + if willow { 0.7 } else { 0.85 } * q) * (1.0 - 0.6 * sm((u - 0.5) / 0.5));
    let heat = 1.0 - sm(q / 0.28);
    let turn = sm((u - 0.22) / 0.3) * if willow { 0.5 } else { 1.0 };
    let born = 0.3 + 0.7 * sm(q / 0.16);
    if q < 0.34 {
        // one flash of light, brightest in the first instant and gone before the stars are far out
        let w = (1.0 - q / 0.34).powi(3) * a;
        let r = b.r.min(170.0) * k;
        ink.stamp(at, Vec2::splat(r * (0.55 + q * 1.6)), GLOW, light(mixc(b.c, CREAM, 0.35), 0.55 * w));
        ink.stamp(at, Vec2::splat(r * (0.34 + q * 0.7)), CORE, light(CREAM, w));
    }
    // still packed together, the stars would add up to a flat white disc: each gives less light then
    let apart = sm((1.0 - (-f.k * q).exp()) * b.r / 90.0);
    for s in &b.stars {
        // stars wink out one by one
        if u >= 0.5 && hash(s.s, (q * 16.0).floor()) <= (u - 0.5) * 1.7 {
            continue;
        }
        // the half of the ball that faces us is brighter and thicker
        let front = s.z > 0.0;
        let size = 0.72 + 0.5 * hash(s.s, 9.0); // no two burn quite alike
        let (dep, w) = if front { (apart, 1.42 * f.w * big * size) } else { (0.5 * apart, 1.42 * f.w * big * size * 0.7) };
        let base = if s.second { b.c2 } else { mixc(b.c, b.c2, turn) };
        let col = mixc(base, WHITE, heat * 0.9);
        let end = mixc(col, if willow { ORANGE } else { base }, 0.5);
        const STEPS: usize = 6;
        let mut pts = [(Pos2::ZERO, 0.0, Color32::TRANSPARENT); STEPS + 1];
        for (j, p) in pts.iter_mut().enumerate() {
            let g = j as f32 / STEPS as f32;
            let dim = if willow { 1.0 - 0.95 * g * g.sqrt() } else { (1.0 - g) * (1.0 - 0.35 * g) };
            let when = (q - tail * g).max(0.0);
            *p = (at + fly(&f, 1.0, b.r, s, when) * k, w * (1.0 - 0.55 * g), over(mixc(col, end, g), fade * born * dep * dim));
        }
        ink.line(&pts);
        let head = pts[0].0;
        ink.stamp(head, Vec2::splat(12.5 * big * size), CORE, light(col, fade * dep * 0.5));
        ink.dot(head, 0.92 * w * (1.0 - 0.35 * u), over(mixc(col, WHITE, 0.82), fade * dep * born));
        if f.glitter && q > 0.35 {
            let tick = (q * 18.0).floor();
            for i in 0..3 {
                let i = i as f32;
                if hash(s.s + i, tick) < 0.72 {
                    continue;
                }
                let when = (q - tail * (0.15 + 0.85 * hash(s.s, i + 3.0))).max(0.0);
                let r = (0.6 + 1.1 * hash(s.s + i, tick + 1.0)) * k;
                ink.dot(at + fly(&f, 1.0, b.r, s, when) * k, r, over([255.0, 240.0, 205.0], (fade * 1.1).min(1.0) * dep));
            }
        }
    }
}

/// The fireworks that light the page right now: where, which colour, how strongly.
fn lamps(show: &[Show], v: &View, tau: f32) -> Vec<(Pos2, Rgb, f32)> {
    show.iter()
        .filter(|b| (0.0..=2.4).contains(&(tau - b.t)))
        .map(|b| {
            let q = tau - b.t;
            let at = if b.r > 300.0 { v.at(b.at) } else { v.sky(b.at) };
            (at, b.c, b.a * (b.r / 200.0).min(1.3) * (q / 0.06).min(1.0) * (-q * 1.9).exp())
        })
        .collect()
}
/// What they add up to at `p`, on a surface that faces `n` (none: any way): the colour, and how much.
fn lit(lamps: &[(Pos2, Rgb, f32)], p: Pos2, n: Option<Vec2>, k: f32) -> (Rgb, f32) {
    let (mut w, mut c) = (0.0, [0.0; 3]);
    for &(at, col, a) in lamps {
        let d = at - p;
        let far = d.length() / (430.0 * k);
        let face = n.map_or(0.6, |n| (n.dot(d.normalized()) * 1.15 - 0.15).max(0.0));
        let v = a * face * (-far * far).exp();
        w += v;
        for i in 0..3 {
            c[i] += col[i] * v;
        }
    }
    if w < 0.004 { (WHITE, 0.0) } else { (c.map(|x| x / w), w) }
}

// ------------------------------------------------------------------ the name: one lockup with its sun

const FS: f32 = 79.8; // the wordmark's size on the 1140 page
const ICON: f32 = FS * 1.52;
const GAP: f32 = FS / 3.0;
const CAP: f32 = glyphs::CAP * FS;
/// The middle of the sun, and of the capitals, where the normal splash puts them.
const SUN_Y: f32 = 351.0 - 0.04 * FS;
const WORD_Y: f32 = SUN_Y - 4.72;
/// How far the italics lean: 10 degrees.
const SHEAR: f32 = 0.176_327;
const UP: f32 = 64.0 * std::f32::consts::PI / 180.0;
const SUN_X: f32 = 486.0;
const DOWN: f32 = 176.0;

/// Measured from the outlines, once.
struct Name {
    width: f32,
    /// The upright word: where E ends, where G starts, how wide GX is.
    lume: f32,
    gx0: f32,
    gxw: f32,
    /// Where GX starts and ends lying flat.
    flat: [f32; 2],
}

struct Pose {
    sun: Pos2,
    word: Pos2,
    a: f32,
    k: f32,
}

/// A point of the word lying flat: x from the start of the L, y from the middle of the capitals.
fn flat(q: [f32; 2]) -> Vec2 {
    vec2(q[0] * FS, q[1] * FS + CAP / 2.0)
}

impl Name {
    fn new() -> Self {
        let span = |r: std::ops::Range<usize>, lean: f32| {
            glyphs::WORD[r].iter().flat_map(|o| o.pts).map(|&q| flat(q)).map(|p| p.x + lean * p.y).fold([f32::MAX, f32::MIN], |m, x| [m[0].min(x), m[1].max(x)])
        };
        let [gx0, gx1] = span(4..6, SHEAR);
        Self { width: (glyphs::W_L + glyphs::W_UME + glyphs::W_GX) * FS, lume: span(3..4, SHEAR)[1], gx0, gxw: gx1 - gx0, flat: span(4..6, 0.0) }
    }
    const CORK: f32 = 47.0;
    fn neck(&self) -> f32 {
        self.lume + 5.0
    }
    /// Standing up, the letters only lean toward a bottle: a little wider at the UM, narrowing
    /// through the E, GX small on top.
    fn wide(&self, u: f32) -> f32 {
        const SHAPE: [(f32, f32); 7] = [(0.0, 1.05), (0.10, 1.10), (0.38, 1.26), (0.60, 1.20), (0.80, 0.86), (0.92, 0.64), (1.0, 0.62)];
        if u > self.lume + 1.0 {
            return mix(0.60, 0.74, sm(((u - self.gx0) / self.gxw - 0.46) / 0.12));
        }
        let x = u / self.lume;
        let mut i = 0;
        while i < SHAPE.len() - 2 && x > SHAPE[i + 1].0 {
            i += 1;
        }
        mix(SHAPE[i].1, SHAPE[i + 1].1, sm((x - SHAPE[i].0) / (SHAPE[i + 1].0 - SHAPE[i].0)))
    }
    fn along(&self, u: f32) -> f32 {
        if u <= self.lume + 1.0 { u } else { self.neck() + (u - self.gx0) * Self::CORK / self.gxw }
    }
    /// The word part way (`m`, 0..1) between lying flat and standing up.
    fn bend(&self, q: [f32; 2], m: f32, nudge: f32) -> Vec2 {
        self.bend_at(flat(q), m, nudge)
    }
    fn bend_at(&self, p: Vec2, m: f32, nudge: f32) -> Vec2 {
        let u = p.x + SHEAR * p.y;
        let a = self.along(u) + if u > self.lume + 1.0 { nudge } else { 0.0 };
        vec2(mix(p.x, a, m), p.y * mix(1.0, self.wide(u), m))
    }
    fn standing(&self, t: f32, p: Vec2) -> f32 {
        let d = 0.2 * (p.x + SHEAR * p.y) / self.width;
        out_back(sm(seg(t, TURN + 0.10 + d, TURN + 0.55 + d)), 0.9)
    }
    fn pose(&self, t: f32) -> Pose {
        self.pose_from(t, self.width)
    }
    /// `width`: the lying word's, as the logo has just shown it.
    fn pose_from(&self, t: f32, width: f32) -> Pose {
        let left = 570.0 - (ICON + GAP + width + 0.14 * FS) / 2.0;
        let x = seg(t, TURN, TURN + 0.62);
        let g = sm(x);
        let d = sm(seg(t, TURN + 0.42, POP - 0.02)) * DOWN;
        let mut p = Pose {
            sun: pos2(mix(left + ICON / 2.0, SUN_X, g), SUN_Y + d),
            word: pos2(mix(left + ICON + GAP, SUN_X + 86.0, g), mix(WORD_Y, SUN_Y + 45.0, g) + d),
            a: -UP * out_back(g, 0.45),
            k: mix(1.0, 0.84, g),
        };
        let pt = t - POP;
        if pt > 0.0 {
            // a small kick as the cork goes
            let j = (-pt * 7.0).exp() * ((pt / 0.04).min(1.0) * TAU / 4.0).sin() * (pt * 18.0).cos();
            p.word -= Vec2::angled(p.a) * 8.0 * j;
            p.a += 0.03 * (-pt * 5.0).exp() * (pt * 16.0).sin();
        }
        p
    }
    fn mouth(&self, t: f32) -> Pos2 {
        let p = self.pose(t);
        p.word + Vec2::angled(p.a) * (self.lume + 2.0) * p.k
    }
}
/// Where the logo's text puts UME, GX and the end of the word, in design points.
fn as_set(painter: &Painter, k: f32) -> [f32; 3] {
    let family = crate::fonts::family(painter.ctx(), crate::fonts::WORDMARK);
    let size = FS * k;
    let w = ["L", "UME", "GX"].map(|s| painter.layout_job(crate::fonts::job(s, family.clone(), size, None, Color32::WHITE, -0.01 * size)).size().x / k);
    [w[0], w[0] + w[1], w[0] + w[1] + w[2]]
}
/// The cork lets go in two small steps.
fn nudge(t: f32) -> f32 {
    2.2 * sm(seg(t, POP - 0.34, POP - 0.29)) + 3.6 * sm(seg(t, POP - 0.14, POP - 0.08))
}
/// The soft light round LUME and round GX: their shapes, blurred once, in one small picture (LUME
/// above, GX below). It is laid over the word on a grid that bends as the letters do.
struct Halo {
    img: ColorImage,
    /// What each half shows, in the word's own space: x along it, y from the capitals' middle.
    area: [Rect; 2],
}
const HALO_REACH: f32 = 34.0;
const HALO: [usize; 2] = [144, 64];
impl Halo {
    fn new(n: &Name) -> Self {
        let tall = CAP / 2.0 + HALO_REACH;
        let area = [[0.0, n.lume], [n.gx0, n.gx0 + n.gxw]].map(|[a, b]| Rect::from_min_max(pos2(a - HALO_REACH, -tall), pos2(b + HALO_REACH, tall)));
        let [w, h] = HALO;
        let mut px = vec![Color32::TRANSPARENT; w * h * 2];
        for (half, (r, letters)) in area.iter().zip([0..4, 4..6]).enumerate() {
            let cell = r.size() / vec2(w as f32, h as f32);
            let mut on = vec![0.0_f32; w * h];
            for o in &glyphs::WORD[letters] {
                let p: Vec<Pos2> = o.pts.iter().map(|&q| flat(q)).map(|p| (pos2(p.x + SHEAR * p.y, p.y) - r.min).to_pos2()).map(|p| pos2(p.x / cell.x, p.y / cell.y)).collect();
                for t in o.tris.chunks_exact(3) {
                    let [a, b, c] = [0, 1, 2].map(|i| p[t[i] as usize]);
                    let side = |a: Pos2, b: Pos2, q: Pos2| (b.x - a.x) * (q.y - a.y) - (b.y - a.y) * (q.x - a.x);
                    let turn = side(a, b, c).signum();
                    let b4 = Rect::from_points(&[a, b, c]);
                    for y in b4.top().max(0.0) as usize..=(b4.bottom() as usize).min(h - 1) {
                        for x in b4.left().max(0.0) as usize..=(b4.right() as usize).min(w - 1) {
                            let q = pos2(x as f32 + 0.5, y as f32 + 0.5);
                            if side(a, b, q) * turn >= 0.0 && side(b, c, q) * turn >= 0.0 && side(c, a, q) * turn >= 0.0 {
                                on[y * w + x] = 1.0;
                            }
                        }
                    }
                }
            }
            let near = blurred(&on, w, h, vec2(3.4, 3.4) / cell);
            let wide = blurred(&on, w, h, vec2(11.0, 11.0) / cell);
            for i in 0..w * h {
                px[half * w * h + i] = Color32::from_white_alpha(((0.5 * near[i] + 0.8 * wide[i]).min(1.0) * 255.0).round() as u8);
            }
        }
        Self { img: ColorImage::new([w, h * 2], px), area }
    }
}
/// A soft blur, along and then across.
fn blurred(on: &[f32], w: usize, h: usize, s: Vec2) -> Vec<f32> {
    let pass = |from: &[f32], s: f32, across: bool| {
        let n = (s * 3.0).ceil() as isize;
        let k: Vec<f32> = (-n..=n).map(|i| (-0.5 * (i as f32 / s).powi(2)).exp()).collect();
        let all: f32 = k.iter().sum();
        let mut to = vec![0.0; w * h];
        for y in 0..h as isize {
            for x in 0..w as isize {
                to[(y * w as isize + x) as usize] = (-n..=n)
                    .zip(&k)
                    .map(|(i, g)| {
                        let (x, y) = if across { (x, y + i) } else { (x + i, y) };
                        if x < 0 || y < 0 || x >= w as isize || y >= h as isize { 0.0 } else { from[(y * w as isize + x) as usize] * g }
                    })
                    .sum::<f32>()
                    / all;
            }
        }
        to
    };
    pass(&pass(on, s.x, false), s.y, true)
}

/// How far the word has turned from the logo's light into its own.
fn turned_up(t: f32) -> f32 {
    sm(seg(t, TURN, TURN + 0.7))
}
/// A letter of LUME with all its light on, as the logo hands it over.
const LIT: light::Letter = light::Letter { lit: 1.0, flare: 0.0 };
/// Where the logo has L, U, M and E as it lights them: in design points from the word's start, y
/// from the capitals' middle.
fn cast_from(painter: &Painter, k: f32) -> [Rect; 4] {
    let family = crate::fonts::family(painter.ctx(), crate::fonts::WORDMARK);
    let size = FS * k;
    let [l, ume] = ["L", "UME"].map(|s| painter.layout_job(crate::fonts::job(s, family.clone(), size, None, Color32::WHITE, -0.01 * size)));
    let mut out = [Rect::from_min_size(pos2(0.0, -l.size().y / 2.0 / k), l.size() / k); 4];
    if let Some(row) = ume.rows.first() {
        for (r, g) in out[1..].iter_mut().zip(&row.row.glyphs) {
            *r = Rect::from_min_size(pos2((l.size().x + row.pos.x + g.pos.x) / k, -l.size().y / 2.0 / k), vec2(g.advance_width, l.size().y) / k);
        }
    }
    out
}
/// The opening's light, still settling as the logo hands over. It swells for a moment as the cork
/// goes and as the year lands.
fn sunlight(t: f32) -> Sunlight {
    const OPEN: f32 = 0.85; // the sun came out, as in the everyday opening
    let kick = |at: f32| if t > at { sm((t - at) / 0.06) * (-(t - at) * 2.4).exp() } else { 0.0 };
    let more = 0.42 * kick(POP) + 0.34 * kick(POP + 0.52);
    let mut l = Sunlight::at(t - OPEN);
    l.power = (l.power + more).min(1.0);
    l.heat = (l.heat + more * 0.7).min(1.0);
    l
}
fn rgb(c: Color32) -> Rgb {
    [c.r(), c.g(), c.b()].map(f32::from)
}
fn turned(v: Vec2, a: f32) -> Vec2 {
    let (s, c) = a.sin_cos();
    vec2(v.x * c - v.y * s, v.x * s + v.y * c)
}
fn gx_colour(x: f32, x0: f32, x1: f32) -> Rgb {
    mixc(PINK, ORANGE, ((x - x0) / (x1 - x0)).clamp(0.0, 1.0))
}

// ------------------------------------------------------------------ the words

const YEAR_FS: f32 = 150.0;
const YEAR_Y: f32 = 172.0;
/// The two lines of the greeting in one language, ready to draw. The first is about as wide as the
/// year above it, on the same slant, in four pieces: one to each bell.
pub struct Greeting {
    pub happy: &'static [Outline; 4],
    /// Left and right edge of the whole line, in the letters' own units.
    pub happy_x: [f32; 2],
    /// Its size, middle and baseline on the 1140 x 702 page.
    pub happy_at: (f32, f32, f32),
    pub peace: &'static Outline,
    pub peace_x: [f32; 2],
    pub peace_at: (f32, f32, f32),
    /// Read from right to left, and written that way.
    pub rtl: bool,
    /// Its readers count years in the Buddhist era, if their PC does too.
    pub buddhist: bool,
    /// The digits the year is written in: most write it as English does.
    pub digits: &'static Digits,
}
/// The ten digits, 0 first, and how wide each one is, in units of their size.
pub struct Digits {
    pub shapes: &'static [Outline; 10],
    pub widths: [f32; 10],
}
/// 0 to 9 in the logo's own lettering.
pub static USUAL_DIGITS: Digits = Digits { shapes: &glyphs::DIGITS, widths: glyphs::DIGIT_W };
impl Greeting {
    /// "Happy new year!" / "Peace be with you."
    pub const ENGLISH: Self = Self { happy: &glyphs::HAPPY, happy_x: glyphs::HAPPY_X, happy_at: (43.4, 566.0, 235.0), peace: &glyphs::PEACE, peace_x: glyphs::PEACE_X, peace_at: (47.0, 566.0, 285.0), rtl: false, buddhist: false, digits: &USUAL_DIGITS };
}

/// The year as the greeting's readers write it: 2570 for 2027 where the Buddhist era is in use.
fn year_shown(year: i32, words: &Greeting, buddhist_dates: impl FnOnce() -> bool) -> i32 {
    if words.buddhist && buddhist_dates() { year + BUDDHIST_ERA } else { year }
}

/// Four digits, set once: x of each on the page, and the box of the last two.
struct Year {
    set: &'static Digits,
    digits: [usize; 4],
    x: [f32; 4],
    last: Rect,
}
impl Year {
    fn new(year: i32, set: &'static Digits) -> Self {
        let y = year.clamp(0, 9999) as usize;
        let digits = [y / 1000, y / 100 % 10, y / 10 % 10, y % 10];
        let total: f32 = digits.iter().map(|&d| set.widths[d]).sum::<f32>() * YEAR_FS;
        let mut x = [570.0 - total / 2.0 - 4.0; 4];
        for i in 1..4 {
            x[i] = x[i - 1] + set.widths[digits[i - 1]] * YEAR_FS;
        }
        let mut last = Rect::NOTHING;
        for i in 2..4 {
            for q in set.shapes[digits[i]].pts {
                last.extend_with(pos2(x[i] + q[0] * YEAR_FS, YEAR_Y + q[1] * YEAR_FS));
            }
        }
        Self { set, digits, x, last }
    }
    fn place(&self, i: usize, q: [f32; 2]) -> Pos2 {
        pos2(self.x[i] + q[0] * YEAR_FS, YEAR_Y + q[1] * YEAR_FS)
    }
}

/// "Happy new year!", a word to a bell: each rises into its place, still bright from the light,
/// and settles to white.
fn happy(ink: &mut Ink, v: &View, words: &Greeting, lamps: &[(Pos2, Rgb, f32)], t: f32, dim: f32) {
    let (fs, cx, base) = words.happy_at;
    let x0 = cx - (words.happy_x[0] + words.happy_x[1]) / 2.0 * fs;
    for (o, from) in words.happy.iter().zip(HAPPY_WORDS) {
        let q = t - from;
        if q <= 0.0 {
            continue;
        }
        let up = (-q * 6.5).exp() * (1.0 - sm(q - 0.6)) * 20.0;
        let a = sm(q / 0.26) * dim;
        let warm = 0.85 * (-q * 2.6).exp();
        ink.fill(o, |g| {
            let p = v.at(pos2(x0 + g[0] * fs, base + g[1] * fs + up));
            // white above, the sun's warmth from below
            let c = mixc([255.0, 254.0, 252.0], [255.0, 226.0, 196.0], ((g[1] + 0.62) / 0.75).clamp(0.0, 1.0));
            let (fire, w) = lit(lamps, p, None, v.k);
            (p, over(mixc(mixc(c, fire, (w * 0.4).min(0.3)), GOLD, warm), a))
        });
    }
}

/// "Peace be with you.", written slowly in the direction it is read.
fn peace(ink: &mut Ink, v: &View, words: &Greeting, t: f32, dim: f32) {
    let p = seg(t, PEACE, PEACE + PEACE_LAST);
    if p <= 0.0 {
        return;
    }
    let (fs, cx, base) = words.peace_at;
    let [a, b] = words.peace_x;
    let x0 = cx - (a + b) / 2.0 * fs;
    const WET: f32 = 46.0; // how far behind the pen the ink is still coming up
    let pen = mix(-10.0, (b - a) * fs + WET + 14.0, sm(p) * 0.55 + p * 0.45); // from where the line starts
    ink.fill(words.peace, |g| {
        let (x, y) = (x0 + g[0] * fs, g[1] * fs);
        let along = if words.rtl { b - g[0] } else { g[0] - a } * fs;
        let slant = if words.rtl { -y } else { y } * 0.3;
        let wet = if p >= 1.0 { 1.0 } else { sm((pen - slant - along) / WET) };
        let c = mixc([255.0, 230.0, 204.0], [255.0, 200.0, 160.0], along / ((b - a) * fs));
        (v.at(pos2(x, base + y + 3.0 * (1.0 - wet))), over(mixc(c, GOLD, 0.7 * (1.0 - wet)), wet * dim))
    });
}

// ------------------------------------------------------------------ the bubbly

struct Bead {
    e: f32,
    sp: f32,
    v: f32,
    r: f32,
    c: Rgb,
    ring: bool,
    life: f32,
    off: f32,
}
struct Rising {
    e: f32,
    x: f32,
    v: f32,
    r: f32,
    p: f32,
}
/// A small clear bubble: a thin rim, hardly anything inside, one glint of the light above.
fn bubble(ink: &mut Ink, at: Pos2, r: f32, a: f32) {
    ink.dot(at, r, over(CREAM, 0.10 * a));
    ink.ring(at, r, 0.26 * r + 0.3 * ink.px, over(CREAM, 0.62 * a));
    ink.dot(at + vec2(-0.36, -0.38) * r, 0.24 * r, over(WHITE, a));
}
fn beads() -> (Vec<Bead>, Vec<Rising>) {
    let mut r = Rng::new(20_270_101);
    let fizz = (0..210)
        .map(|i| {
            let e = 0.8 * (i as f32 / 210.0).powf(1.7);
            let k = r.next();
            Bead {
                e,
                sp: r.gauss() * (0.44 + 0.22 * e),
                v: (590.0 * (-e / 0.35).exp() + 130.0) * (0.45 + 0.7 * r.next()),
                r: 0.8 + 3.0 * r.next().powf(2.6),
                c: if k < 0.55 { CREAM } else if k < 0.88 { [255.0, 222.0, 150.0] } else { GOLD },
                ring: r.next() < 0.3,
                life: 0.7 + 0.6 * r.next(),
                off: r.gauss() * 11.0,
            }
        })
        .collect();
    let rise = (0..16).map(|i| Rising { e: 0.5 + i as f32 * 0.17, x: r.gauss() * 9.0, v: 26.0 + 26.0 * r.next(), r: 1.2 + 2.0 * r.next(), p: r.next() * TAU }).collect();
    (fizz, rise)
}

// ------------------------------------------------------------------ the home page's two shows

/// The night page was drawn on a 1140-wide page; the art it is painted on is 1672 x 941.
const PAGE_K: f32 = 0.6275;
fn art(x: f32, y: f32) -> Vec2 {
    vec2((x - 90.25) / PAGE_K, (y + 8.25) / PAGE_K)
}

/// About ten shells a second over the city, most of them small.
const STEP: f64 = 0.1;
const CLIMB: f32 = 1.15;

struct Shell {
    t: f64,
    x: f32,
    y: f32,
    r: f32,
    kind: Kind,
    c: [Rgb; 2],
    a: f32,
    set: usize,
    sway: f32,
}

/// The `n`-th shell over the city, worked out from `n` alone: nothing is stored and it never ends.
fn shell(n: i64) -> Shell {
    use Kind::{Chrys, Cross, Heart, Palm, Peony, Ring, Saturn, Spiral, Star, Willow};
    const PAIRS: [[Rgb; 2]; 15] = [
        [GOLD, ORANGE], [PINK, GOLD], [RED, SILVER], [SKY, SILVER], [TEAL, LEMON], [GRAPE, PINK], [GREEN, GOLD], [AQUA, PINK],
        [ORANGE, RED], [SILVER, SKY], [PINK, GRAPE], [LEMON, GREEN], [RED, GOLD], [SKY, PINK], [GRAPE, TEAL],
    ];
    const SITES: [f32; 11] = [522.0, 566.0, 612.0, 672.0, 716.0, 758.0, 802.0, 846.0, 884.0, 932.0, 968.0];
    const SMALL: [Kind; 9] = [Peony, Peony, Chrys, Ring, Cross, Spiral, Saturn, Star, Heart];
    const TALL: [Kind; 7] = [Chrys, Willow, Saturn, Peony, Palm, Willow, Cross];
    let mut r = Rng::new((7001_i64.wrapping_add(n.wrapping_mul(7919))) as u32);
    r.next();
    r.next();
    let (act, beat) = (n.div_euclid(120), n.rem_euclid(120));
    let mood = act.rem_euclid(4);
    let mut t = (n as f64 + f64::from(r.next()) * 0.9) * STEP;
    let mut pair = PAIRS[r.pick(15)];
    let u = r.next();
    let (mut x, y, size, kind);
    if beat < 7 && mood != 2 {
        // a row, one after another along the shore
        let i = if mood == 1 { 6 - beat } else { beat };
        let arch = (i as f32 / 6.0 * std::f32::consts::PI).sin();
        t = (n - beat) as f64 * STEP + beat as f64 * 0.22;
        x = 560.0 + i as f32 * 62.0 + (r.next() - 0.5) * 8.0;
        size = 9.0 + 4.0 * arch;
        y = 196.0 - 26.0 * arch;
        kind = if mood == 3 { Palm } else { Peony };
        pair = PAIRS[(act * 5 + (i & 1) * 3).rem_euclid(15) as usize];
    } else {
        x = SITES[r.pick(11)] + (r.next() - 0.5) * 34.0;
        if u < 0.58 {
            size = 5.0 + 6.0 * r.next();
            y = 238.0 - 62.0 * r.next();
            kind = SMALL[r.pick(9)];
        } else if u < 0.89 {
            size = 11.0 + 7.0 * r.next();
            y = 192.0 - 70.0 * r.next();
            let i = r.pick(16);
            kind = if i < 9 { SMALL[i] } else { TALL[i - 9] };
        } else {
            size = 19.0 + 9.0 * r.next();
            y = 136.0 - 46.0 * r.next();
            kind = TALL[r.pick(7)];
        }
    }
    if matches!(kind, Willow | Palm) {
        pair = if r.next() < 0.6 { [GOLD, ORANGE] } else if r.next() < 0.5 { [SILVER, BLUE] } else { [LEMON, GOLD] };
    }
    if kind == Heart {
        pair = if r.next() < 0.5 { [PINK, PINK] } else { [RED, RED] };
    }
    if x > 880.0 && y < 170.0 {
        x -= 150.0; // the palms are in the way there
    }
    let a = 0.72 + 0.28 * r.next();
    let set = r.pick(3);
    Shell { t, x, y, r: size, kind, c: pair, a, set, sway: (r.next() - 0.5) * 14.0 }
}

/// Every shell that is in the air at `s`.
fn in_the_air(s: f64) -> Vec<Shell> {
    let first = ((s - 6.2) / STEP).floor() as i64 - 1;
    let last = (s / STEP).floor() as i64 + 14;
    (first..=last).map(shell).filter(|b| s > b.t - f64::from(CLIMB) && s < b.t + f64::from(far(b.kind).life)).collect()
}

/// One of the bursts right overhead, out of sight: only its light is seen, on the car and round it.
struct Flash {
    q: f32,
    v: f32,
    side: f32,
    c: [Rgb; 3],
    h: [f32; 4],
}
/// The show close to the car. It has its own time and its own colours.
fn flashes(s: f64) -> Vec<Flash> {
    const COLOURS: [[Rgb; 3]; 8] = [[AMBER, PINK, BLUE], [PINK, VIOLET, AMBER], [BLUE, MINT, PINK], [AMBER, RED, VIOLET], [VIOLET, BLUE, AMBER], [MINT, GOLD, PINK], [RED, AMBER, BLUE], [ROSE, AQUA, AMBER]];
    const EVERY: f64 = 1.45;
    let now = (s / EVERY).floor() as i64;
    (now - 3..=now)
        .filter_map(|n| {
            let mut r = Rng::new((333_i64.wrapping_add(n.wrapping_mul(104_729))) as u32);
            r.next();
            r.next();
            let q = (s - (n as f64 + 0.75 * f64::from(r.next())) * EVERY) as f32;
            if !(0.0..=4.0).contains(&q) {
                return None;
            }
            let v = sm(q / 0.22) * (0.55 * (-q * 1.2).exp() + 0.45 * (-q * 0.6).exp()) * (1.0 - sm((q - 2.6) / 1.4)) * (1.0 + 0.10 * (q * 11.0 + n as f32).sin() * (q * 6.3).sin());
            (v > 0.01).then(|| Flash { q, v: v * (0.62 + 0.38 * r.next()), side: r.next(), c: COLOURS[r.pick(8)], h: [r.next(), r.next(), r.next(), r.next()] })
        })
        .collect()
}

/// A soft pool of coloured light, in page points: colour, middle, reach, strength.
type Pool = (Rgb, Pos2, Vec2, f32);

/// All the light of `pools` that lands at `at`; none where that is nothing.
fn pooled(pools: &[Pool], at: Pos2) -> Option<Color32> {
    let mut c = [0.0; 3];
    for (col, mid, reach, v) in pools {
        let d = ((at - *mid) / *reach).length();
        if d < 1.0 {
            let k = glow_at(d) * v.min(1.0);
            for j in 0..3 {
                c[j] += col[j] * k;
            }
        }
    }
    (c[0] + c[1] + c[2] > 1.5).then(|| light(c, 1.0))
}

struct Pools {
    car: Vec<Pool>,
    ground: Vec<Pool>,
    trees: Vec<Pool>,
    water: Vec<Pool>,
}

fn pools(air: &[Shell], s: f64) -> Pools {
    let mut o = Pools { car: vec![], ground: vec![], trees: vec![], water: vec![] };
    for f in flashes(s) {
        let (v, c, h) = (f.v, f.c, f.h);
        let x = mix(540.0, 1060.0, f.side);
        let other = mix(1040.0, 560.0, f.side + 0.3 * (h[0] - 0.5));
        let d = 12.0 * f.q; // the light slides down as the sparks fall
        // the car: two colours at a time, one from each side
        o.car.push((c[0], pos2(x, 300.0 + d), vec2(250.0, 190.0), v * 1.25));
        o.car.push((c[1], pos2(other, 355.0 + d), vec2(210.0, 170.0), v * 0.95));
        o.car.push((c[2], pos2(mix(620.0, 980.0, h[1]), 440.0 + d), vec2(150.0, 100.0), v * 0.5));
        // the ground and the leaves: less of it, and not the same colours in the same places
        o.ground.push((c[1], pos2(mix(460.0, 700.0, h[2]), 462.0), vec2(210.0, 80.0), v * 0.95));
        o.ground.push((c[2], pos2(mix(760.0, 960.0, h[3]), 480.0), vec2(190.0, 70.0), v * 0.95));
        o.ground.push((c[0], pos2(mix(1000.0, 1120.0, h[0]), 420.0), vec2(170.0, 110.0), v * 0.85));
        o.ground.push((c[((h[1] * 3.0) as usize).min(2)], pos2(mix(400.0, 560.0, h[1]), 410.0), vec2(160.0, 80.0), v * 0.7));
        o.trees.push((c[0], pos2(mix(900.0, 1130.0, h[1]), 70.0), vec2(230.0, 220.0), v * 0.85));
        o.trees.push((c[1], pos2(mix(380.0, 560.0, h[2]), 90.0), vec2(240.0, 260.0), v * 0.75));
        o.trees.push((c[2], pos2(mix(560.0, 700.0, h[3]), 330.0), vec2(150.0, 120.0), v * 0.7));
        o.trees.push((c[2], pos2(1120.0, 240.0), vec2(120.0, 120.0), v * 0.55));
        o.water.push((c[1], pos2(other, 310.0), vec2(220.0, 60.0), v * 0.16));
    }
    // each far burst stands in the water under it
    for b in air {
        let q = (s - b.t) as f32;
        let v = b.a * (q / 0.15).min(1.0) * (-q * 1.1).exp() * b.r / 16.0;
        if q >= 0.0 && v > 0.02 {
            o.water.push((b.c[0], pos2(b.x, 312.0), vec2(13.0 + b.r * 0.7, 52.0), v * 0.85));
        }
    }
    o
}

/// A grid over a part of the art. Its points sway with the palms if `sway` is set.
struct Sheet {
    cols: usize,
    rows: usize,
    pts: Vec<Vec2>,
    sway: Vec<f32>,
    /// The part of the art that its picture covers.
    area: Rect,
}
impl Sheet {
    fn new(area: Rect, cell: Vec2, a: &HeroAssets, sways: bool) -> Self {
        let cols = (area.width() / cell.x).ceil() as usize + 1;
        let rows = (area.height() / cell.y).ceil() as usize + 1;
        let mut pts = Vec::with_capacity(cols * rows);
        for j in 0..rows {
            for i in 0..cols {
                pts.push(area.min.to_vec2() + vec2(area.width() * i as f32 / (cols - 1) as f32, area.height() * j as f32 / (rows - 1) as f32));
            }
        }
        let sway = match (&a.palms, sways) {
            (Some(m), true) => pts.iter().map(|&p| m.sample(p)).collect(),
            _ => vec![0.0; pts.len()],
        };
        Self { cols, rows, pts, sway, area }
    }
    /// The picture `tex` over it, each point in the colour `f` gives it (none: nothing there).
    fn paint(&self, p: &Painter, tex: TextureId, pl: Placement, (t, amp): (f32, f32), f: impl Fn(Vec2) -> Option<Color32>) {
        let mut mesh = Mesh::with_texture(tex);
        mesh.vertices.reserve(self.pts.len());
        let mut any = false;
        let mut lit = Vec::with_capacity(self.pts.len());
        for (&q, &w) in self.pts.iter().zip(&self.sway) {
            let color = f(q);
            any |= color.is_some();
            lit.push(color.is_some());
            let from = if w > 0.002 { q - motion::palm_offset(q, t, amp) * w } else { q };
            let u = ((from - self.area.min.to_vec2()) / self.area.size()).clamp(Vec2::ZERO, Vec2::splat(1.0));
            mesh.vertices.push(Vertex { pos: pl.to_screen(q), uv: u.to_pos2(), color: color.unwrap_or(Color32::TRANSPARENT) });
        }
        if !any {
            return;
        }
        for j in 0..self.rows - 1 {
            for i in 0..self.cols - 1 {
                let a = j * self.cols + i;
                let c = a + self.cols;
                if lit[a] || lit[a + 1] || lit[c] || lit[c + 1] {
                    let (a, c) = (a as u32, c as u32);
                    mesh.indices.extend_from_slice(&[a, a + 1, c, c, a + 1, c + 1]);
                }
            }
        }
        p.add(mesh);
    }
}

/// The four places that catch light, front to back on the page: their part of the art (as in
/// `night_art.py`), the grid's cell, and whether it sways.
const CATCH: [([f32; 4], [f32; 2], bool); 4] = [
    ([680.0, 470.0, 1672.0, 616.0], [12.0, 30.0], false), // water
    ([455.0, 0.0, 1672.0, 620.0], [22.0, 22.0], true),    // trees
    ([455.0, 560.0, 1672.0, 941.0], [44.0, 32.0], false), // ground
    ([660.0, 450.0, 1608.0, 790.0], [36.0, 30.0], false), // car
];
/// The skyline, the palms and the shore, cut out: what the far fireworks go off behind.
/// It starts where the page stops being dark: there are no fireworks left of there.
const FRONT: [f32; 4] = [455.0, 0.0, 1672.0, 470.0];
const HORIZON: f32 = 446.0;

fn rect4(r: [f32; 4]) -> Rect {
    Rect::from_min_max(pos2(r[0], r[1]), pos2(r[2], r[3]))
}

/// Where the plate lies on the night painting, in its own pixels.
const PLATE: [usize; 2] = [1080, 844];

struct Night {
    hero: HeroScene,
    sets: Vec<[Vec<Star>; 3]>,
    front: (Sheet, Rgba, Option<TextureHandle>),
    catch: Vec<(Sheet, Rgba, Option<TextureHandle>)>,
    clock: f64,
    last: Option<f64>,
    live: bool,
    amp: Tween,
}

fn picture(bytes: &[u8]) -> Result<Rgba, crate::AssetError> {
    let img = image::load_from_memory(bytes).map_err(|e| crate::AssetError::Image("new-year".into(), e))?.to_rgba8();
    Ok(Rgba { width: img.width() as usize, height: img.height() as usize, pixels: img.into_raw() })
}

impl Night {
    fn new(scrims: Scrims) -> Result<Self, crate::AssetError> {
        // The day's layers and masks, with the night painting under them: the palms still sway,
        // the water and the wet road still move, the car still idles.
        let day = HeroAssets::coast()?;
        let mut manifest = day.manifest.clone();
        manifest.name = "coast-night".into();
        manifest.birds.clear();
        manifest.glint = None;
        manifest.palm_shadows.clear();
        manifest.taillights = None;
        // The night painting, with the car's plate on it, as the coast has it at every other hour.
        let (mut base, plate) = (picture(include_bytes!("../assets/new-year/night_base.jpg"))?, picture(include_bytes!("../assets/new-year/night-plate.webp"))?);
        for (y, row) in plate.pixels.chunks_exact(plate.width * 4).enumerate() {
            let from = ((PLATE[1] + y) * base.width + PLATE[0]) * 4;
            for (under, on) in base.pixels[from..from + row.len()].chunks_exact_mut(4).zip(row.chunks_exact(4)) {
                for j in 0..3 {
                    under[j] = mix(f32::from(under[j]), f32::from(on[j]), f32::from(on[3]) / 255.0).round() as u8;
                }
            }
        }
        let assets = Arc::new(HeroAssets {
            manifest,
            base,
            palms: day.palms.clone(),
            clouds: day.clouds.clone(),
            water: day.water.clone(),
            road: day.road.clone(),
            car: day.car.clone(),
            taillights: None,
            birds: vec![],
        });
        let catch: [&[u8]; 4] = [
            include_bytes!("../assets/new-year/light_water.webp"),
            include_bytes!("../assets/new-year/light_trees.webp"),
            include_bytes!("../assets/new-year/light_ground.webp"),
            include_bytes!("../assets/new-year/light_car.webp"),
        ];
        let catch = catch
            .iter()
            .zip(CATCH)
            .map(|(bytes, (area, cell, sways))| {
                let mut img = picture(bytes)?;
                // stored as grey: how much light lands there. As a picture: white, that opaque.
                for px in img.pixels.chunks_exact_mut(4) {
                    px[3] = px[0];
                    px[..3].fill(255);
                }
                Ok((Sheet::new(rect4(area), vec2(cell[0], cell[1]), &assets, sways), img, None))
            })
            .collect::<Result<Vec<_>, crate::AssetError>>()?;
        let front = Sheet::new(rect4(FRONT), vec2(22.0, 22.0), &assets, true);
        let mut hero = HeroScene::new(assets);
        hero.scrims = scrims;
        hero.tuning.smoke = 0.7; // less of the exhaust is lit at night
        Ok(Self {
            hero,
            sets: far_sets(1.0),
            front: (front, picture(include_bytes!("../assets/new-year/night_front.webp"))?, None),
            catch,
            clock: 20.0,
            last: None,
            live: true,
            amp: Tween::at(1.0),
        })
    }

    fn paint(&mut self, ui: &Ui, rect: Rect, live: bool) {
        let ctx = ui.ctx();
        let now = ui.input(|i| i.time);
        // Not in use: time itself slows to a stop, as the hero's own motion does, and nothing
        // is repainted. The sky stays as it was at that moment.
        if live != self.live {
            self.live = live;
            let ease = if live { CubicBezier::EASE_OUT } else { CubicBezier::EASE_IN_OUT };
            self.amp.retarget(if live { 1.0 } else { 0.0 }, now, Timing::new(self.hero.tuning.fade_secs, 0.0, ease));
        }
        let amp = self.amp.value(now).clamp(0.0, 1.0);
        let dt = self.last.map_or(0.0, |l| (now - l).clamp(0.0, 0.1));
        self.last = Some(now);
        self.clock += dt * f64::from(amp);

        self.hero.set_motion(live, ctx);
        self.hero.paint(ui, rect);
        if !ui.is_rect_visible(rect) {
            return;
        }
        let pl = self.hero.placement(rect);
        let sway = (self.hero.time() as f32, amp * self.hero.tuning.intensity * self.hero.tuning.palms);
        let p = ui.painter_at(rect);
        let s = self.clock;
        let air = in_the_air(s);

        // 1. the city's show, in the sky only
        let sky = Rect::from_min_max(rect.min, pos2(rect.right(), pl.to_screen(vec2(0.0, HORIZON)).y)).intersect(rect);
        let mut ink = Ink::new(brush(ctx), ctx);
        self.city(&mut ink, pl, &air, s);
        p.with_clip_rect(sky.intersect(p.clip_rect())).add(ink.mesh);

        // 2. the skyline and the palms in front of it
        let load = |slot: &mut Option<TextureHandle>, img: &Rgba, name: String| slot.get_or_insert_with(|| ctx.load_texture(name, img.to_color_image(), TextureOptions::LINEAR)).id();
        let (sheet, img, tex) = &mut self.front;
        let id = load(tex, img, "lumegx_ny_front".into());
        sheet.paint(&p, id, pl, sway, |_| Some(Color32::WHITE));

        // 3. the light that lands on the water, the trees, the ground and the car
        let pools = pools(&air, s);
        for (i, ((sheet, img, tex), pool)) in self.catch.iter_mut().zip([&pools.water, &pools.trees, &pools.ground, &pools.car]).enumerate() {
            let id = load(tex, img, format!("lumegx_ny_light_{i}"));
            sheet.paint(&p, id, pl, sway, |q| pooled(pool, (q * PAGE_K + vec2(90.25, -8.25)).to_pos2()));
        }
    }

    fn city(&self, ink: &mut Ink, pl: Placement, air: &[Shell], s: f64) {
        let k = pl.scale / PAGE_K; // points per page point
        let at = |x: f32, y: f32| pl.to_screen(art(x, y));
        for b in air {
            let q = (s - b.t) as f32;
            let v = b.a * (q / 0.12).min(1.0) * (-q * 1.5).exp();
            if q >= 0.0 && v > 0.02 {
                ink.glow(at(b.x, b.y), b.r * 3.0 * k, b.c[0], 0.27 * v); // it lights the haze
            }
        }
        for b in air {
            burst(ink, &self.sets, b, s, k, &places::COAST, &at, &|_| 1.0);
        }
    }
}

/// The stars of every kind of far firework, three ways each; `more`: of how many times as many.
fn far_sets(more: f32) -> Vec<[Vec<Star>; 3]> {
    KINDS.iter().map(|&k| [0, 1, 2].map(|i| stars(k, (far(k).n as f32 * more) as usize, 77 + i * 19 + k.letters() * 7))).collect()
}

/// One far shell at `s`: its climb, then its sparks. `at`: from the shell's own places
/// to the window; `see`: how much of what is drawn at a point in the window is seen, 0 to 1.
#[allow(clippy::too_many_arguments)]
fn burst(ink: &mut Ink, sets: &[[Vec<Star>; 3]], b: &Shell, s: f64, k: f32, pace: &places::Pace, at: &dyn Fn(f32, f32) -> Pos2, see: &dyn Fn(Pos2) -> f32) {
    let q = (s - b.t) as f32;
    let f = far(b.kind);
    if q < 0.0 {
        let p = 1.0 + q / CLIMB;
        let pos = |u: f32| at(b.x + b.sway * (1.0 - u), mix(pace.from, b.y, 1.0 - (1.0 - u).powf(1.9)));
        let a = 0.34 * b.a * (1.0 - 0.5 * p);
        let (head, tail) = (pos(p), pos((p - 0.1).max(0.0)));
        ink.line(&[(head, 0.7 * k, light(LEMON, a * see(head))), (tail, 0.5 * k, light(LEMON, a * 0.3 * see(tail)))]);
        return;
    }
    let mid = at(b.x, b.y);
    let u = q / f.life;
    let early = mix(pace.early, 1.0, sm(q / 0.4));
    let fade = (1.0 - sm((u - 0.4) / 0.6)) * b.a * early;
    let heat = 1.0 - sm(q / 0.4);
    let turn = if matches!(b.kind, Kind::Chrys | Kind::Cross) { sm((u - 0.3) / 0.25) } else { 0.0 };
    let tail = f.tail[1].min(f.tail[0] + 0.6 * q) * (1.0 - 0.5 * u) * pace.trail;
    let w = (0.5 + b.r * 0.016) * f.w * k * pace.bold;
    if q < 0.3 {
        ink.stamp(mid, Vec2::splat(b.r * 0.7 * k), CORE, light(CREAM, (1.0 - q / 0.3) * b.a * early * see(mid)));
    }
    for o in &sets[KINDS.iter().position(|&x| x == b.kind).unwrap_or(0)][b.set] {
        if u >= 0.55 && hash(o.s, (q * 9.0).floor()) <= (u - 0.55) * 1.8 {
            continue;
        }
        let dep = if o.z > -0.15 { 1.0 } else { 0.6 };
        let col = mixc(if o.second { b.c[1] } else { mixc(b.c[0], b.c[1], turn) }, WHITE, 0.7 * heat);
        let pos = |when: f32| mid + fly(&f, b.r, b.r, o, when.max(0.0)) * k;
        let (head, half, end) = (pos(q), pos(q - tail * 0.5), pos(q - tail));
        let (seen, half_seen) = (see(head), see(half));
        if seen + half_seen <= 0.0 {
            continue;
        }
        ink.line(&[
            (head, w, light(col, fade * dep * 0.85 * seen)),
            (half, w * 0.85, light(col, fade * dep * 0.5 * half_seen)),
            (end, w * 0.7, light(col, 0.0)),
        ]);
        ink.dot(head, w * 0.72, light(mixc(col, WHITE, 0.12), fade * dep * seen));
    }
}

/// The brush's picture: made once, kept by the context.
fn brush(ctx: &egui::Context) -> TextureId {
    let key = egui::Id::unique("lumegx_new_year_brush");
    if let Some(t) = ctx.data(|d| d.get_temp::<TextureHandle>(key)) {
        return t.id();
    }
    let t = ctx.load_texture("lumegx_new_year_brush", atlas(), TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(key, t.clone()));
    t.id()
}

// ------------------------------------------------------------------ what the launcher holds

/// The New Year edition for one year. Make it when [`greeting_year`] gives one, and keep it.
pub struct NewYear {
    /// The common year it is made for, and the digits as they are shown.
    of: i32,
    year: Year,
    name: Name,
    show: Vec<Show>,
    beads: (Vec<Bead>, Vec<Rising>),
    halo: Halo,
    words: &'static Greeting,
    night: Option<Option<Night>>,
    /// The show over a theme's own place, with the place it is for.
    over: Option<(Place, Option<places::Over>)>,
    /// The coast's show has one clock, whether it is over the night painting or over the coast at another dark
    /// hour: the frame it last went on in, and what it says.
    clock: (u64, f64),
}

/// One of the two shows takes the clock over from where the other left it. In a frame in which both are seen, it
/// goes on only once.
fn goes_on(clock: &mut f64, last: &mut Option<f64>, (frame, at): (u64, f64), ui: &Ui) {
    *clock = at;
    if frame == ui.ctx().cumulative_frame_nr() {
        *last = Some(ui.input(|i| i.time));
    }
}

impl NewYear {
    /// Greets in another language from now on (English until then).
    pub fn greet_in(&mut self, words: &'static Greeting) {
        if !std::ptr::eq(self.words, words) {
            self.words = words;
            self.year = Year::new(year_shown(self.of, words, buddhist_dates), words.digits);
        }
    }

    pub fn new(year: i32) -> Self {
        let name = Name::new();
        Self { of: year, year: Year::new(year, &USUAL_DIGITS), halo: Halo::new(&name), name, show: show(), beads: beads(), words: &Greeting::ENGLISH, night: None, over: None, clock: (0, 20.0) }
    }

    /// The night's picture and where the whole of it lies in `rect`, as `HeroScene::picture`.
    pub fn home_picture(&self, rect: Rect) -> Option<(egui::TextureId, Rect)> {
        self.night.as_ref()?.as_ref()?.hero.picture(rect)
    }

    /// The night scene itself, made if it was not yet: the launcher shows it with its car in another paint
    /// (`HeroScene::set_picture`). None if its pictures could not be read.
    pub fn night(&mut self, scrims: Scrims) -> Option<&mut HeroScene> {
        self.night.get_or_insert_with(|| Night::new(scrims).ok()).as_mut().map(|n| &mut n.hero)
    }

    /// The home page's picture, at night: call it where `HeroScene::paint` was. `live` as for
    /// `HeroScene::set_motion`. False if its pictures could not be read; then paint the day's.
    pub fn paint_home(&mut self, ui: &Ui, rect: Rect, framing: Framing, scrims: Scrims, live: bool) -> bool {
        if self.over.as_ref().is_some_and(|(p, _)| *p != Place::Coast) {
            self.over = None;
        }
        match self.night.get_or_insert_with(|| Night::new(scrims).ok()) {
            Some(n) => {
                (n.hero.framing, n.hero.scrims) = (framing, scrims);
                goes_on(&mut n.clock, &mut n.last, self.clock, ui);
                n.paint(ui, rect, live);
                self.clock = (ui.ctx().cumulative_frame_nr(), n.clock);
                true
            }
            None => false,
        }
    }

    /// Fireworks over a theme's own picture, which has just been painted and lies in `whole` (its live scenes go
    /// on playing in it). `much`: how much of a show its sky is dark enough for, 0 to 1. `live` as for
    /// [`Self::paint_home`].
    pub fn paint_over(&mut self, ui: &Ui, rect: Rect, whole: Rect, place: Place, much: f32, live: bool) {
        if self.over.as_ref().is_none_or(|(p, _)| *p != place) {
            self.over = Some((place, places::Over::new(place)));
        }
        if let Some((_, Some(over))) = &mut self.over {
            goes_on(&mut over.clock, &mut over.last, self.clock, ui);
            over.paint(ui, rect, whole, much, live);
            self.clock = (ui.ctx().cumulative_frame_nr(), over.clock);
        }
    }

    /// The splash at `t` seconds, from [`TURN`] to [`END`], over the dark. Gives where its sun is and
    /// how strong its light, for the dark (`light::dawn`), which opens from there at [`LIFT`].
    pub fn paint_splash(&self, painter: &Painter, screen: Rect, t: f32) -> (Pos2, f32) {
        let ctx = painter.ctx();
        let v = View::new(screen);
        let tau = t - POP;
        let lamps = lamps(&self.show, &v, tau);
        let mut ink = Ink::new(brush(ctx), ctx);
        if tau > 0.0 {
            let dim = left(t, LEAVE.sky);
            paint_show(&mut ink, &self.show, &v, tau, screen.bottom(), dim);
            // quiet behind the words
            let hush = sm((tau - 0.85) / 0.7) * dim;
            let page = [16.0, 14.0, 25.0];
            ink.stamp(v.at(pos2(568.0, 205.0)), vec2(420.0, 250.0) * v.k, GLOW, over(page, 0.92 * hush));
            ink.stamp(v.at(pos2(568.0, 250.0)), vec2(290.0, 90.0) * v.k, GLOW, over(page, 0.7 * hush));
        }
        painter.add(ink.mesh);
        let set = as_set(painter, v.k);
        let pose = self.name.pose_from(t, set[2]);
        let sun = v.at(pose.sun);
        let l = sunlight(t);
        let dim = left(t, LEAVE.sun);
        light::paint_sun_lit(painter, Rect::from_center_size(sun, Vec2::splat(ICON * v.k)), dim, 1.0, &l);

        // LUME keeps the light that the logo has it cast, letter by letter; as the word tips up, its
        // own takes over, which bends with it
        let cast = 1.0 - turned_up(t);
        if cast > 0.0 {
            let boxes = cast_from(painter, v.k).map(|r| {
                let to = v.at(pose.word + turned(self.local(set, t, if r.left() > 0.0 { 1 } else { 0 }, vec2(r.center().x, 0.0)), pose.a) * pose.k);
                (Rect::from_center_size(to + vec2(0.0, 4.72 * v.k * cast), r.size() * v.k), LIT)
            });
            let mut p = painter.clone();
            p.set_opacity(cast);
            light::paint_cast(&p, &l, &boxes, FS * v.k);
        }
        self.glow_round(painter, &v, &pose, set, &lamps, t);
        let mut ink = Ink::new(brush(ctx), ctx);
        self.word(&mut ink, &v, &pose, set, &lamps, t, &l);
        if tau > 0.0 {
            let dim = left(t, LEAVE.year);
            self.bubbly(&mut ink, &v, tau, dim);
            self.first_digits(&mut ink, &v, &lamps, t, dim);
            self.cork(&mut ink, &v, tau, dim);
            happy(&mut ink, &v, self.words, &lamps, t, left(t, LEAVE.happy));
            peace(&mut ink, &v, self.words, t, left(t, LEAVE.peace));
        }
        painter.add(ink.mesh);
        (sun, l.power)
    }

    /// Where the word's own points are, letter by letter, and how far each has stood up.
    fn local(&self, set: [f32; 3], t: f32, i: usize, p: Vec2) -> Vec2 {
        // The logo sets L, UME and GX as three pieces of text, on whole pixels. Start from exactly
        // there, so nothing jumps as this takes over, and close up as the word stands.
        let (ume, gx) = (set[0] - glyphs::W_L * FS, set[1] - (glyphs::W_L + glyphs::W_UME) * FS);
        let m = self.name.standing(t, p);
        self.name.bend_at(p, m, nudge(t)) + vec2([0.0, ume, ume, ume, gx, gx][i] * (1.0 - m), 0.0)
    }

    /// The light the letters give off: warm by the sun, less of it farther out.
    fn glow_round(&self, painter: &Painter, v: &View, pose: &Pose, set: [f32; 3], lamps: &[(Pos2, Rgb, f32)], t: f32) {
        let key = egui::Id::unique("lumegx_new_year_halo");
        let ctx = painter.ctx();
        let tex = ctx.data(|d| d.get_temp::<TextureHandle>(key)).unwrap_or_else(|| {
            let tex = ctx.load_texture("lumegx_new_year_halo", self.halo.img.clone(), TextureOptions::LINEAR);
            ctx.data_mut(|d| d.insert_temp(key, tex.clone()));
            tex
        });
        let mut mesh = Mesh::with_texture(tex.id());
        let dim = left(t, LEAVE.name) * turned_up(t);
        let sun = v.at(pose.sun);
        for (half, r) in self.halo.area.iter().enumerate() {
            if half == 1 && t >= POP {
                break;
            }
            const N: [u32; 2] = [24, 6];
            let base = mesh.vertices.len() as u32;
            for j in 0..=N[1] {
                for i in 0..=N[0] {
                    let q = vec2(i as f32 / N[0] as f32, j as f32 / N[1] as f32);
                    let at = r.min + r.size() * q;
                    // the letters' own end, past which the bend would go on into the next piece
                    let inside = if half == 0 { at.x.min(self.name.lume) } else { at.x.max(self.name.gx0 + 0.1).max(self.name.lume + 1.1) };
                    let p = self.local(set, t, half * 4 + usize::from(half == 0 && inside > glyphs::W_L * FS), vec2(inside - SHEAR * at.y, at.y));
                    let place = v.at(pose.word + turned(p + vec2(at.x - inside, 0.0), pose.a) * pose.k);
                    let near = (-((place - sun).length() / v.k - 62.0).max(0.0) / 190.0).exp();
                    let c = mixc([255.0, 74.0, 96.0], [255.0, 140.0, 72.0], near);
                    let uv = pos2(q.x * (1.0 - 1.0 / HALO[0] as f32) + 0.5 / HALO[0] as f32, (half as f32 + 0.008 + q.y * 0.984) / 2.0);
                    mesh.vertices.push(Vertex { pos: place, uv, color: light(c, (0.26 + 0.38 * near) * dim) });
                }
            }
            for j in 0..N[1] {
                for i in 0..N[0] {
                    let a = base + j * (N[0] + 1) + i;
                    let c = a + N[0] + 1;
                    mesh.indices.extend_from_slice(&[a, a + 1, c, c, a + 1, c + 1]);
                }
            }
        }
        painter.add(mesh);
        // And farther out, the light LUME casts into the dark: a wide pool at each letter, warm, with
        // the fireworks' colour in it while they burn. A little more as the cork goes.
        let mut ink = Ink::new(brush(ctx), ctx);
        let kick = if t > POP { (-(t - POP) * 1.8).exp() * sm((t - POP) / 0.08) } else { 0.0 };
        for (i, u) in [(0, 0.10), (1, 0.34), (2, 0.62), (3, 0.88)] {
            let at = v.at(pose.word + turned(self.local(set, t, i, vec2(self.name.lume * u, 0.0)), pose.a) * pose.k);
            let (fire, w) = lit(lamps, at, None, v.k);
            let c = mixc([255.0, 168.0, 112.0], fire, (w * 0.8).min(0.5));
            ink.glow(at, 140.0 * v.k, c, (0.105 + 0.07 * kick + 0.05 * w.min(1.0)) * dim);
        }
        painter.add(ink.mesh);
    }

    #[allow(clippy::too_many_arguments)]
    fn word(&self, ink: &mut Ink, v: &View, pose: &Pose, set: [f32; 3], lamps: &[(Pos2, Rgb, f32)], t: f32, l: &Sunlight) {
        let dim = left(t, LEAVE.name);
        let place = |p: Vec2| v.at(pose.word + turned(p, pose.a) * pose.k);
        let sun = v.at(pose.sun);
        // As it tips up, the word turns into the light: warm white by the sun, cooler farther out.
        // It starts from the colours the logo has just shown it in.
        let turn = turned_up(t);
        let fs = FS * v.k;
        let span = (GAP + set[2] + 0.14 * FS - 0.02 * ICON) * v.k; // from the sun's edge to the word's end
        let off = |p: Pos2| ((p - sun).length() - 0.48 * ICON * v.k).max(0.0);
        let near = |p: Pos2| (-((p - sun).length() / v.k - 66.0).max(0.0) / 105.0).exp();
        let body = |p: Pos2, own: Rgb, white: bool| {
            let c = if white { mixc(rgb(light::letter_color(l, LIT, 1.0 - off(p) / span)), mixc([250.0, 230.0, 212.0], [255.0, 243.0, 222.0], near(p)), turn) } else { own };
            let (fire, w) = lit(lamps, p, None, v.k);
            over(mixc(c, fire, (w * 0.35).min(0.25)), dim)
        };
        let edge = |p: Pos2, n: Vec2| {
            let to = sun - p;
            let s = 0.8 * turn * near(p) * (n.dot(to.normalized()) * 1.2 - 0.2).max(0.0);
            let (fire, w) = lit(lamps, p, Some(n), v.k);
            let w = (w * 0.95).min(0.9);
            let all = (s + w).min(1.0);
            if all < 0.01 { Color32::TRANSPARENT } else { over(mixc(SUNLIGHT, fire, w / (s + w)), all * dim) }
        };
        if turn < 1.0 {
            // the logo's warm edge: the same letters under these, a hair toward the sun
            let edge = vec2(light::RIM_OFFSET[0], light::RIM_OFFSET[1]) * fs;
            for (i, o) in glyphs::WORD[..4].iter().enumerate() {
                ink.fill(o, |q| {
                    let p = place(self.local(set, t, i, flat(q)));
                    (p + turned(edge, pose.a), light::letter_rim(l, LIT, 1.0 - off(p) / span).gamma_multiply(1.0 - turn))
                });
            }
        }
        for (i, o) in glyphs::WORD[..if t < POP { 6 } else { 4 }].iter().enumerate() {
            let at = |q: [f32; 2]| place(self.local(set, t, i, flat(q)));
            if i < 4 {
                ink.fill(o, |q| (at(q), body(at(q), WHITE, true)));
            } else {
                // GX keeps its colours, from its left edge to its right
                let span = glyphs::WORD[4..].iter().flat_map(|o| o.pts).map(|&q| self.local(set, t, 4, flat(q)).x).fold([f32::MAX, f32::MIN], |m, x| [m[0].min(x), m[1].max(x)]);
                let whole = (glyphs::W_GX + 0.14) * FS;
                ink.fill(o, |q| {
                    let x = self.local(set, t, 4, flat(q)).x;
                    let as_logo = rgb(light::gx_color_k(1.0, (x - set[1]) / whole));
                    (at(q), body(at(q), mixc(as_logo, gx_colour(x, span[0], span[1]), turn), false))
                });
            }
            if turn > 0.0 {
                ink.rim(o, 4.2 * v.k * pose.k, at, edge);
            }
        }
    }

    /// GX in the air: it spins up out of the neck, turns over like a coin, and lands as the last
    /// two digits of the year.
    fn cork(&self, ink: &mut Ink, v: &View, tau: f32, dim: f32) {
        const FLIGHT: f32 = 0.56;
        let n = &self.name;
        let land = self.year.last.center();
        let start = { let p = n.pose(POP - 0.001); p.word + turned(vec2(n.neck() + Name::CORK / 2.0 + nudge(POP), 0.0), p.a) * p.k };
        let mut one = |q: f32, alpha: f32| {
            let p = (q / FLIGHT).clamp(0.0, 1.0);
            let e = 1.0 - (1.0 - p).powf(2.4);
            let arc = (std::f32::consts::PI * p).sin();
            let at = pos2(mix(start.x, land.x, sm(p) * 0.6 + e * 0.4) + 34.0 * arc, mix(start.y, land.y, e) - 26.0 * arc * p);
            let spin = -UP + (TAU + UP) * (1.0 - (1.0 - p).powf(1.9));
            let size = mix(0.84, YEAR_FS / FS, sm(p));
            let turn = sm(seg(p, 0.42, 0.96)) * std::f32::consts::PI;
            let squash = turn.cos().abs().max(0.03);
            let place = |l: Vec2| v.at(at + turned(vec2(l.x * squash, l.y), spin));
            if turn > std::f32::consts::FRAC_PI_2 {
                let s = size / (YEAR_FS / FS);
                for i in 2..4 {
                    ink.fill(&self.year.set.shapes[self.year.digits[i]], |q| { let g = self.year.place(i, q); (place((g - land) * s), over(gx_colour(g.x, self.year.last.left(), self.year.last.right()), alpha * dim)) });
                }
            } else {
                let m = 1.0 - sm(p / 0.45); // the bent letters straighten as they go
                let mid = mix((n.flat[0] + n.flat[1]) / 2.0, n.neck() + Name::CORK / 2.0, m);
                let local = |q: [f32; 2]| n.bend(q, m, 0.0) - vec2(mid, 0.0);
                let span = glyphs::WORD[4..].iter().flat_map(|o| o.pts).map(|&q| local(q).x).fold([f32::MAX, f32::MIN], |s, x| [s[0].min(x), s[1].max(x)]);
                for o in &glyphs::WORD[4..] {
                    ink.fill(o, |q| { let l = local(q); (place(l * size), over(gx_colour(l.x, span[0], span[1]), alpha * dim)) });
                }
            }
        };
        if tau < FLIGHT {
            // where it has just been, close enough together to read as one blur
            for i in (1..=8).rev() {
                let back = 0.0045 * i as f32;
                if tau > back {
                    one(tau - back, 0.17 * (1.0 - i as f32 / 9.0));
                }
            }
        }
        one(tau, 1.0);
    }

    /// The first two digits come out from behind the last two, as UME comes out from behind the L.
    fn first_digits(&self, ink: &mut Ink, v: &View, lamps: &[(Pos2, Rgb, f32)], t: f32, dim: f32) {
        let q = seg(t, YEAR, YEAR + 0.5);
        if q <= 0.0 {
            return;
        }
        let y = &self.year;
        let edge = y.last.left();
        let slide = (edge - y.x[0]) * (1.0 - CubicBezier::DRAWER_OPEN.eval(q));
        let a = sm(q * 7.0) * dim;
        let from = ink.mesh.indices.len();
        for i in 0..2 {
            ink.fill(&y.set.shapes[y.digits[i]], |g| {
                let p = v.at(y.place(i, g) + vec2(slide, 0.0));
                let (fire, w) = lit(lamps, p, None, v.k);
                // in the shadow of the last two as they come out from under them
                let shade = mix(0.45, 1.0, sm((edge + 6.0 - (y.place(i, g).x + slide)) / 60.0).max(sm((q - 0.5) / 0.5)));
                (p, over(mixc(WHITE, fire, (w * 0.5).min(0.36)).map(|x| x * shade), a))
            });
        }
        ink.cut(from, v.at(pos2(edge + 3.0, YEAR_Y)), vec2(1.0, SHEAR));
    }

    /// Clean round beads, no foam.
    fn bubbly(&self, ink: &mut Ink, v: &View, tau: f32, dim: f32) {
        let m = self.name.mouth(POP + tau.min(3.0));
        let up = Vec2::angled(-UP);
        if tau < 0.7 {
            // the breath out of the neck: a flash of light on it, then mist that spreads and is gone
            let q = tau / 0.7;
            let gone = (1.0 - q).powi(2);
            for (i, far) in [16.0_f32, 40.0, 70.0].into_iter().enumerate() {
                let r = 16.0 + 13.0 * i as f32 + 46.0 * q;
                ink.stamp(v.at(m + up * far * (0.4 + 1.1 * (1.0 - gone))), Vec2::splat(r * v.k), GLOW, light(CREAM, 0.17 * gone * sm(tau / 0.04) * dim));
            }
            ink.stamp(v.at(m + up * 6.0), Vec2::splat(58.0 * v.k), CORE, light(CREAM, 0.9 * (1.0 - tau / 0.7).powi(6) * dim));
        }
        for b in &self.beads.0 {
            let g = tau - b.e;
            if g < 0.0 || g > b.life {
                continue;
            }
            const K: f32 = 2.3;
            let place = |g: f32| {
                let e = (1.0 - (-K * g).exp()) / K;
                v.at(m + up.rot90() * -b.off + Vec2::angled(-UP + b.sp) * b.v * e + vec2(0.0, 430.0 / K * (g - e)))
            };
            let p = place(g);
            let a = (1.0 - sm((g / b.life - 0.5) / 0.5)) * dim;
            let r = b.r * (0.5 + 0.5 * sm(g / 0.12)) * v.k;
            if b.ring && b.r > 1.5 {
                bubble(ink, p, r * 1.35, a);
            } else {
                // a drop draws out along its way while it is fast
                ink.line(&[(p, r * 1.7, over(b.c, a * 0.95)), (place((g - 0.022).max(0.0)), r * 0.7, over(b.c, 0.0))]);
                ink.dot(p, r * 0.92, over(mixc(b.c, WHITE, 0.45), a));
            }
        }
        for b in &self.beads.1 {
            let g = tau - b.e;
            if !(0.0..=1.5).contains(&g) {
                continue;
            }
            let p = m + vec2(b.x + 4.0 * (g * 3.0 + b.p).sin() + 10.0 * g, -4.0 - b.v * g);
            bubble(ink, v.at(p), b.r * v.k, 0.8 * (std::f32::consts::PI * g / 1.5).sin() * dim);
        }
    }
}

// The short New Year's opening, for every start after the surprise (its own file).
#[path = "new_year_short.rs"]
mod short;
pub use short::{opening, Opening};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_comes_on_new_years_eve_and_goes_after_the_second_of_january() {
        assert_eq!(season((2026, 12, 30)), None);
        assert_eq!(season((2026, 12, 31)), Some(2027));
        assert_eq!(season((2027, 1, 1)), Some(2027));
        assert_eq!(season((2027, 1, 2)), Some(2027));
        assert_eq!(season((2027, 1, 3)), None);
        assert_eq!(season((2027, 1, 8)), None);
        assert_eq!(season((2027, 6, 1)), None);
        // The first day counts from noon; the last one to its end.
        assert_eq!(season_at((2026, 12, 31), 11), None);
        assert_eq!(season_at((2026, 12, 31), 12), Some(2027));
        assert_eq!(season_at((2026, 12, 31), 23), Some(2027));
        assert_eq!(season_at((2027, 1, 1), 0), Some(2027));
        assert_eq!(season_at((2027, 1, 2), 23), Some(2027));
        assert_eq!(season_at((2027, 1, 3), 0), None);
    }

    #[test]
    fn thai_counts_its_own_years_if_the_pc_does() {
        let thai = Greeting { buddhist: true, ..Greeting::ENGLISH };
        assert_eq!(year_shown(2027, &thai, || true), 2570);
        assert_eq!(year_shown(2027, &thai, || false), 2027);
        assert_eq!(year_shown(2027, &Greeting::ENGLISH, || true), 2027);
        assert_eq!(Year::new(2570, &USUAL_DIGITS).digits, [2, 5, 7, 0]);
    }

    #[test]
    fn days_become_dates() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(20_818), (2026, 12, 31));
        assert_eq!(civil(20_819), (2027, 1, 1));
        assert_eq!(civil(11_016), (2000, 2, 29));
    }

    #[test]
    fn the_splash_plays_once_a_year() {
        let f = std::env::temp_dir().join(format!("lumegx_ny_{}", std::process::id()));
        let shown = |f: &Path| std::fs::read_to_string(f).ok().and_then(|s| s.trim().parse::<i32>().ok());
        assert_eq!(shown(&f), None);
        mark_shown(&f, 2027).unwrap();
        assert_eq!(shown(&f), Some(2027));
        std::fs::remove_file(&f).unwrap();
    }

    #[test]
    fn the_city_never_runs_dry() {
        for i in 0..2000 {
            let s = i as f64 * 7.3;
            let n = in_the_air(s).len();
            assert!((12..80).contains(&n), "{n} shells at {s}");
        }
        // hours later it is still exact
        assert!(!in_the_air(400_000.0).is_empty());
    }

    #[test]
    fn letters_have_sound_outlines() {
        for o in glyphs::WORD.iter().chain(&glyphs::DIGITS).chain(&glyphs::HAPPY).chain([&glyphs::PEACE]) {
            assert_eq!(*o.rings.last().unwrap() as usize, o.pts.len());
            assert!(o.tris.len() % 3 == 0 && o.tris.iter().all(|&i| (i as usize) < o.pts.len()));
        }
    }
}
