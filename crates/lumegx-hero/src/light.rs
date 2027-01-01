//! The opening's light, shared by the opening in `vista.rs` and the New Year's splash.
//!
//! The logo's sun is the one light in the dark. Its light spreads with a soft falloff (gold-white
//! at the sun, coral, then the brand's rose far out), the sun runs hotter (up its own ramp toward
//! white-gold, never pale pink), and LUME, dark before the sun opens, is lit from the sun's side
//! letter by letter, with a warm edge toward the sun, and keeps the light. At the lift the dark
//! opens outward from the sun.
//!
//! Every light here is added to what is under it (premultiplied colour with no alpha), so it only
//! brightens, like light, and never lays a grey film. Cost: plain meshes built on the CPU while
//! the opening runs; no textures, no shaders.

use egui::epaint::Mesh;
use egui::{pos2, vec2, Color32, Painter, Pos2, Rect, Vec2};

use crate::logo::colors;

pub fn smoothstep(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// How LUME comes on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Take {
    /// The sun's light sweeps across the word from the sun's side.
    Sweep,
    /// Each letter catches the light in turn, flares a little past its brightness, settles, and
    /// throws warm light round itself and onto GX.
    Catch,
    /// The sun's light runs into L and the letters fill with it from inside, ember to amber to
    /// warm white, like a lamp warming up; their glow grows until sun and word light the space.
    /// The default.
    #[default]
    Within,
}

/// How much light there is at one moment of the opening.
#[derive(Clone, Copy, Debug)]
pub struct Sunlight {
    /// How LUME comes on.
    pub take: Take,
    /// Seconds since the sun began to open (the opening's 0.85 s).
    pub t: f32,
    /// The sun's own light, 0..1 (also how far its light reaches).
    pub power: f32,
    /// How hot the sun runs: 0 its brand colours, 1 gold-white at the top.
    pub heat: f32,
}

impl Sunlight {
    /// Shaped on the intro sound (Low Glide brightens from the open, is brightest 0.45 to 1.0 s
    /// after it, then warms down): the light rises, peaks, then settles to a steady glow.
    pub fn at(t: f32) -> Self {
        let rise = smoothstep((t - 0.05) / 0.5);
        let settle = smoothstep((t - 1.05) / 0.5);
        let power = rise * (1.0 - 0.38 * settle);
        let heat = smoothstep((t - 0.15) / 0.45) * (1.0 - 0.55 * settle);
        Self { take: Take::Within, t, power, heat }
    }
    /// The same moment, with LUME coming on as `take`.
    pub fn with(t: f32, take: Take) -> Self {
        Self { take, ..Self::at(t) }
    }
    /// How lit a letter is at `d` points right of the sun's edge, 0..1: a soft front that leaves
    /// the sun 0.12 s after it opens and crosses the word in about half a second. 1 everywhere
    /// from about 0.9 s after the open.
    pub fn reach(&self, d: f32, fs: f32) -> f32 {
        let front = (self.t - 0.12) * fs * 7.5;
        smoothstep((front - d) / (fs * 0.9))
    }
}

/// A soft round light, added to what is under it. `profile(r)` (r 0..1 of `radius`) gives each
/// ring's colour (0..1 per channel); the rings are close enough that no step shows.
pub fn light_disc(painter: &Painter, c: Pos2, radius: Vec2, rings: usize, profile: impl Fn(f32) -> [f32; 3]) {
    let n = 64;
    let mut mesh = Mesh::default();
    mesh.colored_vertex(c, added(profile(0.0)));
    for k in 1..=rings {
        // rings closer together near the middle, where the light changes fastest
        let r = (k as f32 / rings as f32).powf(1.6);
        let cc = added(profile(r));
        for i in 0..n {
            let ang = std::f32::consts::TAU * i as f32 / n as f32;
            mesh.colored_vertex(c + vec2(ang.cos() * radius.x, ang.sin() * radius.y) * r, cc);
        }
    }
    let n32 = n as u32;
    for i in 0..n32 {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n32);
    }
    for k in 0..(rings as u32 - 1) {
        let (a, b) = (1 + k * n32, 1 + (k + 1) * n32);
        for i in 0..n32 {
            let j = (i + 1) % n32;
            mesh.add_triangle(a + i, b + i, a + j);
            mesh.add_triangle(a + j, b + i, b + j);
        }
    }
    painter.add(mesh);
}

/// A colour that adds light: premultiplied, with no alpha.
pub fn added(rgb: [f32; 3]) -> Color32 {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgba_premultiplied(q(rgb[0]), q(rgb[1]), q(rgb[2]), 0)
}

/// Light from a small bright source: a hot middle and a long soft tail, reaching 0 at r = 1.
fn falloff(r: f32, core: f32) -> f32 {
    let x = r / core;
    let tail = 1.0 / (1.0 + x * x);
    tail * (1.0 - smoothstep((r - 0.55) / 0.45))
}

/// The sun in `icon` (the logo's square), lit: the light it gives off (held low behind the sun,
/// so its gaps stay dark), a faint warm glow in the gaps, and the sun itself running hot. `opacity` and `scale`
/// are the sun's own (1 and 1 once it is out).
pub fn paint_sun_lit(painter: &Painter, icon: Rect, opacity: f32, scale: f32, l: &Sunlight) {
    let u = icon.width() / 100.0;
    let c = icon.center();
    let p = l.power * opacity;
    if p > 0.003 {
        let reach = 50.0 * u * (2.6 + 2.6 * l.power);
        // Behind the sun itself the light is held low, so the gaps between its bands stay darker
        // than the bands (the logo's stripes never turn into bright lines); it is full from the
        // sun's edge out.
        let sun_r = 48.0 * u * scale / reach;
        light_disc(painter, c, Vec2::splat(reach), 28, |rr| {
            let behind = 0.12 + 0.88 * smoothstep((rr - 0.92 * sun_r) / (0.12 * sun_r));
            let f = falloff(rr, 0.16) * p * 0.62 * behind;
            // white-gold at the sun, then coral, then the brand's rose
            let w1 = smoothstep(rr / 0.22);
            let w2 = smoothstep((rr - 0.18) / 0.5);
            [f * (1.0 - 0.1 * w2), f * (0.88 - 0.36 * w1 - 0.34 * w2), f * (0.66 - 0.34 * w1 + 0.06 * w2)]
        });
        // At most a faint warm glow in the gaps.
        light_disc(painter, c, Vec2::splat(42.0 * u), 12, |rr| {
            let f = (1.0 - smoothstep(rr)) * l.heat * opacity;
            [f * 0.16, f * 0.07, f * 0.03]
        });
    }
    if opacity > 0.003 {
        paint_sun_hot(painter, icon, opacity, scale, l.heat);
    }
}

/// Gaps in the sun (as in logo.rs): y and height in the 0..100 box.
const SUN_GAPS: [(f32, f32); 5] = [(44.6, 2.3), (55.1, 3.1), (65.6, 3.9), (76.0, 4.7), (86.5, 5.5)];

fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

/// The sun running hot: its bands shift up the brand's own ramp (rose to coral, coral to gold,
/// gold to white-gold), so it gets brighter without washing out to pink. `heat` 0 is the logo's
/// own sun, with soft edges.
pub fn paint_sun_hot(painter: &Painter, r: Rect, opacity: f32, scale: f32, heat: f32) {
    let u = r.width() / 100.0;
    let at = |x: f32, y: f32| pos2(r.left() + x * u, r.top() + y * u);
    let rad = 48.0 * scale;
    let (top, bot) = (50.0 - rad, 50.0 + rad);
    let hot_top = Color32::from_rgb(255, 247, 222);
    let ramp = |k: f32| if k < 0.5 { lerp(colors::SUN_TOP, colors::SUN_MID, k * 2.0) } else { lerp(colors::SUN_MID, colors::SUN_BOTTOM, k * 2.0 - 1.0) };
    // Each band runs down its right side and back up its left. Its colour goes by the height alone.
    let color = |y: f32| {
        let shifted = (y - top) / (bot - top) - 0.42 * heat;
        let col = if shifted < 0.0 { lerp(colors::SUN_TOP, hot_top, (-shifted / 0.42).min(1.0)) } else { ramp(shifted) };
        col.gamma_multiply(opacity)
    };
    let mut mesh = Mesh::default();
    let mut from = top;
    for (gap, tall) in SUN_GAPS.into_iter().chain([(bot, 0.0)]) {
        let (y0, y1) = (from.max(top), gap.min(bot));
        from = gap + tall;
        if y1 - y0 < 0.01 {
            continue;
        }
        let [a0, a1] = [y0, y1].map(|y| ((y - 50.0) / rad).clamp(-0.9995, 0.9995).asin());
        let rows = (((a1 - a0) * 26.0).ceil() as usize).max(3);
        let side = |k: usize, way: f32| {
            let a = a0 + (a1 - a0) * k as f32 / rows as f32;
            let y = 50.0 + rad * a.sin();
            (at(50.0 + way * rad * a.cos(), y), color(y))
        };
        let p: Vec<(Pos2, Color32)> = (0..=rows).map(|k| side(k, 1.0)).chain((0..=rows).rev().map(|k| side(k, -1.0))).collect();
        soft_band(&mut mesh, &p, 1.0 / painter.pixels_per_point());
    }
    painter.add(mesh);
}

/// A filled band whose edge is one pixel soft (`px`, in points): egui's glow painter does not
/// smooth the edges of a plain mesh. `p` runs down its right side and back up its left, as many
/// points on each.
fn soft_band(mesh: &mut Mesh, p: &[(Pos2, Color32)], px: f32) {
    let n = p.len();
    let base = mesh.vertices.len() as u32;
    let out: Vec<Vec2> = (0..n)
        .map(|i| {
            let (a, q, b) = (p[(i + n - 1) % n].0, p[i].0, p[(i + 1) % n].0);
            let (u, v) = ((q - a).normalized(), (b - q).normalized());
            // outward, and as far as the corner needs for both edges to move by the same
            let m = (u + v).rot90();
            m * (2.0 / m.length_sq().max(0.8)) * (px * 0.5)
        })
        .collect();
    for (&(q, c), &d) in p.iter().zip(&out) {
        mesh.colored_vertex(q - d, c);
    }
    for (&(q, _), &d) in p.iter().zip(&out) {
        mesh.colored_vertex(q + d, Color32::TRANSPARENT);
    }
    let n = n as u32;
    for i in 0..n / 2 - 1 {
        let (a, b) = (base + i, base + n - 1 - i);
        mesh.add_triangle(a, a + 1, b);
        mesh.add_triangle(b, a + 1, b - 1);
    }
    for i in 0..n {
        let j = (i + 1) % n;
        mesh.add_triangle(base + i, base + n + i, base + j);
        mesh.add_triangle(base + j, base + n + i, base + n + j);
    }
}

// ---------------------------------------------------------------------- the word's colours
// `d`: points right of the sun's edge; `span`: from the sun's edge to the end of the word.

/// Where the warm edge sits: the letters again, this far toward the sun (times the font size).
pub const RIM_OFFSET: [f32; 2] = [-0.024, -0.004];

/// L and UME: dark and cool before the light reaches them, then warm white near the sun, whiter
/// further off.
pub fn lume_color(l: &Sunlight, d: f32, span: f32, fs: f32) -> Color32 {
    let dark = [0.20, 0.18, 0.27];
    let k = l.reach(d, fs);
    let warmth = (1.0 - d / span.max(1.0)).clamp(0.0, 1.0) * (0.35 + 0.4 * l.heat);
    let on = [1.0, 1.0 - 0.10 * warmth, 1.0 - 0.26 * warmth];
    let q = |i: usize| ((dark[i] + (on[i] - dark[i]) * k).clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgb(q(0), q(1), q(2))
}

/// The warm edge, painted under the letters at [`RIM_OFFSET`].
pub fn rim_color(l: &Sunlight, d: f32, span: f32, fs: f32) -> Color32 {
    let k = l.reach(d, fs) * (0.45 + 0.4 * l.heat) * (1.0 - 0.55 * (d / span.max(1.0)).clamp(0.0, 1.0));
    let q = |v: f32| (v * k).round() as u8;
    Color32::from_rgba_premultiplied(q(255.0), q(178.0), q(92.0), q(255.0))
}

/// GX: in the dark it keeps its rose, cooling to violet (a dimmed orange would turn brown); the
/// light brings its orange in. `across`: 0 at G's left, 1 at X's right.
pub fn gx_color(l: &Sunlight, d: f32, across: f32, fs: f32) -> Color32 {
    let k = l.reach(d, fs);
    let (from, to) = (colors::GX_FROM_ECLIPSE, colors::GX_TO);
    let m = |c: Color32, f: f32| Color32::from_rgb((c.r() as f32 * f) as u8, (c.g() as f32 * f) as u8, (c.b() as f32 * f) as u8);
    let unlit = m(lerp(from, Color32::from_rgb(0x7A, 0x2E, 0xA0), across), 0.5);
    lerp(unlit, lerp(from, to, across), k)
}

/// The light LUME keeps: a soft warm glow behind the letters from `left` to `right`, centred on
/// `mid_y`. `held`: how far the light has reached them (0..1).
pub fn paint_held_glow(painter: &Painter, left: f32, right: f32, mid_y: f32, fs: f32, l: &Sunlight, held: f32) {
    if held <= 0.003 {
        return;
    }
    let centre = pos2((left + right) * 0.5, mid_y);
    let rx = (right - left) * 0.5 + fs * 1.1;
    let s = held * (0.55 + 0.45 * l.power);
    light_disc(painter, centre, vec2(rx, fs * 1.15), 16, |rr| {
        let f = (1.0 - smoothstep(rr)).powf(1.6) * s;
        [f * 0.26, f * 0.16, f * 0.10]
    });
}

// ---------------------------------------------------------------------- the dark, and its haze

/// Rays from `sun` to the edge of the window (a rect with round corners): direction and length.
fn rays(win: Rect, round: f32, sun: Pos2) -> (Vec<(Vec2, f32)>, f32) {
    let inside = |q: Pos2| {
        let c = win.center();
        let h = win.size() * 0.5 - vec2(round, round);
        let d = vec2((q.x - c.x).abs() - h.x, (q.y - c.y).abs() - h.y);
        vec2(d.x.max(0.0), d.y.max(0.0)).length() + d.x.max(d.y).min(0.0) - round <= 0.0
    };
    let far = win.size().length() * 1.05;
    let n = 192;
    let edge: Vec<(Vec2, f32)> = (0..n)
        .map(|i| {
            let ang = std::f32::consts::TAU * i as f32 / n as f32;
            let dir = vec2(ang.cos(), ang.sin());
            let (mut lo, mut hi) = (0.0, far);
            for _ in 0..22 {
                let mid = (lo + hi) * 0.5;
                if inside(sun + dir * mid) { lo = mid } else { hi = mid }
            }
            (dir, lo)
        })
        .collect();
    let reach = edge.iter().map(|e| e.1).fold(1.0, f32::max);
    (edge, reach)
}

/// Round rings about the sun, each cut off where it meets the window's edge, coloured by the
/// distance from the sun. Round rings keep every step of colour round (no squares in the dark).
fn fan(sun: Pos2, edge: &[(Vec2, f32)], reach: f32, color_at: &dyn Fn(f32) -> Color32) -> Mesh {
    let rings = 28;
    let n = edge.len() as u32;
    let mut m = Mesh::default();
    m.colored_vertex(sun, color_at(0.0));
    for k in 1..=rings {
        let rho = reach * (k as f32 / rings as f32).powf(1.4);
        for &(dir, len) in edge {
            let r = rho.min(len);
            m.colored_vertex(sun + dir * r, color_at(r));
        }
    }
    for i in 0..n {
        m.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    for k in 0..(rings as u32 - 1) {
        let (a, b) = (1 + k * n, 1 + (k + 1) * n);
        for i in 0..n {
            let j = (i + 1) % n;
            m.add_triangle(a + i, b + i, a + j);
            m.add_triangle(a + j, b + i, b + j);
        }
    }
    m
}

/// The opening's dark and the sun's light in it, over the whole window.
///
/// `win`, `round`: the window's shape (a rounded window's inner rect and its corner radius, or
/// the screen and 0). `sun`: the logo's sun, where the light comes from. `light`: the sun's light,
/// usually `Sunlight::at(t - 0.85).power` times the logo's entrance. `open_q`: how far the dark
/// has opened, 0 (closed) to 1 (gone); the opening's own lift sets it. `page`: the dark's colour.
///
/// Closed, the dark is one flat cover; `closed` paints it (pass the launcher's own `veil`, so a
/// rounded window keeps its shape exactly). Opening, the dark thins from the sun outward, so the
/// page is uncovered from where the light comes from; the light swells once as it does, rides
/// out with the edge, and fades.
#[allow(clippy::too_many_arguments)]
pub fn dawn(p: &Painter, win: Rect, round: f32, sun: Pos2, light: f32, open_q: f32, page: Color32, closed: impl FnOnce(Color32)) {
    let (edge, reach) = rays(win, round, sun);
    if open_q <= 0.0 {
        closed(page);
    } else if open_q < 1.0 {
        let soft = 0.5 * reach;
        let front = open_q * (reach + soft);
        p.add(fan(sun, &edge, reach, &|r| page.gamma_multiply(smoothstep((r - front + soft) / soft))));
    }
    let fade = 1.0 - smoothstep((open_q - 0.35) / 0.65);
    let glow = (light + 0.35 * (std::f32::consts::PI * open_q.clamp(0.0, 1.0)).sin()) * fade;
    haze_in(p, sun, &edge, reach, glow, open_q);
}

/// Only the sun's light in the dark, for a splash that paints its own dark (the New Year's,
/// after the turn): the same light `dawn` adds while the dark is closed.
pub fn haze(p: &Painter, win: Rect, round: f32, sun: Pos2, light: f32) {
    let (edge, reach) = rays(win, round, sun);
    haze_in(p, sun, &edge, reach, light, 0.0);
}

fn haze_in(p: &Painter, sun: Pos2, edge: &[(Vec2, f32)], reach: f32, glow: f32, open_q: f32) {
    if glow <= 0.003 {
        return;
    }
    let core = 0.07 * reach;
    let front = open_q * reach * 1.25;
    p.add(fan(sun, edge, reach, &|r| {
        let x = r / core;
        let tail = 1.0 / (1.0 + x * x) * (1.0 - smoothstep((r / reach - 0.5) / 0.5));
        let band = if open_q > 0.0 { 0.5 * (-((r - front) / (0.16 * reach)).powi(2)).exp() * open_q } else { 0.0 };
        let f = (tail * 0.34 + band * 0.10) * glow;
        // gold at the sun, coral, then the brand's rose far out
        let w = smoothstep(r / (0.45 * reach));
        added([f * (1.0 - 0.12 * w), f * (0.56 - 0.40 * w), f * (0.42 - 0.02 * w)])
    }));
}

// ---------------------------------------------------------------------- LUME's own light (Catch and Within)

/// One letter's light at this moment.
#[derive(Clone, Copy, Debug, Default)]
pub struct Letter {
    /// 0 dark .. 1 lit.
    pub lit: f32,
    /// A short flare past its brightness as it catches (Catch only).
    pub flare: f32,
}

/// Letter `i` of L, U, M, E. `out`: seconds after the open when the letter is (mostly) out from
/// behind L; 0 for L. Before it is out, a letter stays dark.
pub fn letter(l: &Sunlight, i: usize, out: f32) -> Letter {
    match l.take {
        Take::Sweep => Letter::default(),
        Take::Catch => {
            let at = out.max(0.10 + 0.09 * i as f32);
            let x = l.t - at;
            Letter { lit: smoothstep(x / 0.10), flare: smoothstep(x / 0.06) * (-(x - 0.06).max(0.0) / 0.30).exp() }
        }
        Take::Within => {
            let at = out.max(0.20 + 0.06 * i as f32);
            Letter { lit: smoothstep((l.t - at) / 0.75), flare: 0.0 }
        }
    }
}

/// A letter's colour. `near`: 1 next to the sun, 0 at the far end of the word.
pub fn letter_color(l: &Sunlight, c: Letter, near: f32) -> Color32 {
    let dark = [0.12, 0.10, 0.18];
    let rgb = match l.take {
        Take::Within => {
            // ember, amber, warm white: a lamp warming up
            let w = c.lit;
            let ramp = [(0.0, dark), (0.30, [0.50, 0.15, 0.12]), (0.62, [1.0, 0.56, 0.24]), (1.0, [1.0, 0.93, 0.82])];
            let mut out = dark;
            for k in 0..3 {
                let ((a, ca), (b, cb)) = (ramp[k], ramp[k + 1]);
                if w >= a {
                    let f = ((w - a) / (b - a)).clamp(0.0, 1.0);
                    for j in 0..3 {
                        out[j] = ca[j] + (cb[j] - ca[j]) * f;
                    }
                }
            }
            out
        }
        _ => {
            let warm = near * 0.5;
            let on = [0.98, 0.93 - 0.06 * warm, 0.85 - 0.14 * warm];
            let hot = [1.0, 0.99, 0.95];
            // it catches warm (never through grey), then goes past its brightness and settles
            let mid = [0.95, 0.55, 0.28];
            let mut out = [0.0; 3];
            for j in 0..3 {
                let base = if c.lit < 0.45 { dark[j] + (mid[j] - dark[j]) * (c.lit / 0.45) } else { mid[j] + (on[j] - mid[j]) * ((c.lit - 0.45) / 0.55) };
                out[j] = base + (hot[j] - on[j]) * c.flare.min(1.0);
            }
            out
        }
    };
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgb(q(rgb[0]), q(rgb[1]), q(rgb[2]))
}

/// The warm edge toward the sun. In the dark it is the only thing that shows a letter: the sun
/// catching its edge. Within, it fades as the letter lights from inside.
pub fn letter_rim(l: &Sunlight, c: Letter, near: f32) -> Color32 {
    let sun = l.power * (0.35 + 0.65 * near);
    let k = match l.take {
        Take::Within => sun * (0.55 - 0.45 * c.lit),
        _ => sun * (0.55 + 0.25 * c.lit) * (0.6 + 0.4 * c.lit.max(0.3)),
    };
    let q = |v: f32| (v * k.clamp(0.0, 1.0)).round() as u8;
    Color32::from_rgba_premultiplied(q(255.0), q(178.0), q(92.0), q(255.0))
}

/// How lit GX is: it takes the light LUME throws, once E is lit.
pub fn gx_lit(l: &Sunlight, e: Letter, e_out: f32) -> f32 {
    match l.take {
        Take::Sweep => 0.0,
        Take::Catch => smoothstep((l.t - e_out.max(0.10 + 0.27) - 0.04) / 0.18),
        Take::Within => e.lit,
    }
}

/// GX's colour at `across` (0 at G's left, 1 at X's right), lit `k`.
pub fn gx_color_k(k: f32, across: f32) -> Color32 {
    let (from, to) = (colors::GX_FROM_ECLIPSE, colors::GX_TO);
    let m = |c: Color32, f: f32| Color32::from_rgb((c.r() as f32 * f) as u8, (c.g() as f32 * f) as u8, (c.b() as f32 * f) as u8);
    let unlit = m(lerp(from, Color32::from_rgb(0x7A, 0x2E, 0xA0), across), 0.42);
    lerp(unlit, lerp(from, to, across), k)
}

/// The light LUME throws: a soft warm pool round each letter (strongest at the flare), and one
/// wide, faint one round the word that reaches the dark below it and GX. All added light, no
/// edge; less bright than the sun's. `letters`: each letter's box and light; `fs`: font size.
pub fn paint_cast(painter: &Painter, l: &Sunlight, letters: &[(Rect, Letter)], fs: f32) {
    if letters.is_empty() {
        return;
    }
    let warmth = |c: Letter| -> [f32; 3] {
        match l.take {
            Take::Within => {
                let w = c.lit;
                [1.0, 0.36 + 0.34 * w, 0.18 + 0.22 * w]
            }
            _ => [1.0, 0.70 + 0.12 * c.flare.min(1.0), 0.44 + 0.2 * c.flare.min(1.0)],
        }
    };
    let mut sum = 0.0;
    for &(r, c) in letters {
        let s = match l.take {
            Take::Within => 0.30 * c.lit.powf(1.3),
            _ => 0.32 * c.lit + 0.36 * c.flare,
        };
        sum += match l.take {
            Take::Within => c.lit.powf(1.3),
            _ => c.lit,
        };
        if s <= 0.003 {
            continue;
        }
        let grow = if l.take == Take::Within { 0.75 + 0.45 * c.lit } else { 1.0 };
        let col = warmth(c);
        light_disc(painter, r.center() + vec2(0.0, 0.08 * fs), vec2(0.95 * fs, 1.0 * fs) * grow, 14, |rr| {
            let f = (1.0 - smoothstep(rr)).powf(1.8) * s;
            [f * col[0], f * col[1], f * col[2]]
        });
    }
    let avg = sum / letters.len() as f32;
    if avg > 0.003 {
        let (x0, x1) = (letters[0].0.left(), letters[letters.len() - 1].0.right());
        let y = letters[0].0.center().y + 0.25 * fs;
        let grow = if l.take == Take::Within { 0.7 + 0.6 * avg } else { 1.0 };
        let s = avg * if l.take == Take::Within { 0.16 } else { 0.12 };
        let col = warmth(letters[letters.len() - 1].1);
        light_disc(painter, pos2((x0 + x1) * 0.5, y), vec2((x1 - x0) * 0.5 + 2.2 * fs, 2.4 * fs) * grow, 18, |rr| {
            let f = (1.0 - smoothstep(rr)).powf(2.2) * s;
            [f * col[0], f * col[1], f * col[2]]
        });
    }
}

/// Within: the sun's light running from the sun's edge into L, 0.06 to 0.22 s after the open.
pub fn paint_spark(painter: &Painter, l: &Sunlight, from_x: f32, to_x: f32, y: f32, fs: f32) {
    if l.take != Take::Within {
        return;
    }
    let k = (l.t - 0.06) / 0.16;
    if !(0.0..1.15).contains(&k) {
        return;
    }
    let x = from_x + (to_x - from_x) * smoothstep(k);
    let s = 0.9 * (1.0 - smoothstep((k - 0.85) / 0.3));
    light_disc(painter, pos2(x, y), vec2(0.55 * fs, 0.16 * fs), 10, |rr| {
        let f = (1.0 - smoothstep(rr)).powf(1.5) * s;
        [f, f * 0.72, f * 0.42]
    });
}
