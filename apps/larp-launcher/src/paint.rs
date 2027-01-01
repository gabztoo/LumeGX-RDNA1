//! The car's paint, and the dashboard that goes with it: the leather, the brushed metal, the carbon fibre and the
//! thread of the window's case.
//!
//! The car stands at the same place in every picture (the three themes and New Year's night), so one small map
//! (`assets/sky/paint.webp`) serves them all: how much of a pixel is painted, and how much light its panel gets.
//! Glass, tyres, rims, lights, grille, exhausts and the number plate are not in it. [`coat`] lays the paint on a
//! finished picture, once per picture. Black is the painting as it is: nothing is read and nothing is changed.

use crate::sky::Theme;
use std::sync::OnceLock;

type Rgb = [f32; 3];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Paint {
    #[default]
    Black,
    White,
    Silver,
    Red,
    Green,
    Blue,
}

/// What the window's case is made of beside a paint. `leather` and `thread` are as by day.
pub struct Dash {
    pub leather: [u8; 3],
    pub metal: [u8; 3],
    /// Laid on the pale weave.
    pub carbon: [u8; 3],
    /// Laid on the pale thread.
    pub thread: [u8; 3],
}

impl Paint {
    pub const ALL: [Paint; 6] = [Paint::Black, Paint::White, Paint::Silver, Paint::Red, Paint::Green, Paint::Blue];
    /// As the settings keep it.
    pub fn key(self) -> &'static str {
        ["black", "white", "silver", "red", "green", "blue"][self as usize]
    }
    pub fn of(key: &str) -> Paint {
        Paint::ALL.into_iter().find(|p| p.key() == key).unwrap_or_default()
    }
    /// The sample's color on the menus.
    fn sample(self) -> [u8; 3] {
        [[30, 30, 34], [232, 230, 223], [158, 163, 170], [176, 14, 24], [16, 78, 50], [22, 58, 150]][self as usize]
    }
    /// What the paint gives back of the light on it, and how much of a metallic it is. None: the car as it is painted.
    fn body(self) -> Option<(Rgb, f32)> {
        Some(match self {
            Paint::Black => return None,
            Paint::White => ([0.93, 0.92, 0.89], 0.),
            Paint::Silver => ([0.40, 0.42, 0.45], 1.),
            Paint::Red => ([0.60, 0.012, 0.03], 0.),
            Paint::Green => ([0.012, 0.175, 0.062], 0.),
            Paint::Blue => ([0.008, 0.135, 0.37], 0.),
        })
    }
    /// None: the case as it always was.
    pub fn dash(self) -> Option<Dash> {
        let dash = |leather, metal, carbon, thread| Some(Dash { leather, metal, carbon, thread });
        match self {
            Paint::Black => None,
            Paint::White => dash([80, 47, 27], [58, 53, 48], [143, 135, 125], [226, 204, 170]),
            Paint::Silver => dash([36, 39, 44], [66, 69, 75], [227, 235, 247], [205, 212, 222]),
            Paint::Red => dash([30, 11, 12], [56, 46, 46], [214, 66, 69], [205, 44, 48]),
            Paint::Green => dash([94, 64, 37], [48, 54, 48], [89, 153, 117], [232, 208, 164]),
            Paint::Blue => dash([16, 25, 43], [43, 51, 65], [89, 125, 209], [138, 168, 220]),
        }
    }
}
/// The pale weave is this much brighter than the black one ([`Dash::carbon`] brings it back).
pub const PALE_WEAVE: f32 = 2.;
/// And the pale thread than the grey one.
pub const PALE_THREAD: f32 = 2.6;

/// How much darker colored leather and thread are at each of the sixteen stages, Midday first: they do not glow at night.
const DIM: [f32; 16] = [0., 0., 0., 0.05, 0.12, 0.20, 0.30, 0.36, 0.42, 0.45, 0.45, 0.45, 0.45, 0.40, 0.20, 0.05];
impl Dash {
    /// Between this and `to`, `x` of the way.
    pub fn toward(&self, to: &Dash, x: f32) -> Dash {
        let mix = |a: [u8; 3], b: [u8; 3]| std::array::from_fn(|i| (f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * x).round() as u8);
        Dash { leather: mix(self.leather, to.leather), metal: mix(self.metal, to.metal), carbon: mix(self.carbon, to.carbon), thread: mix(self.thread, to.thread) }
    }
    /// The leather and the thread at `u` in the day. Dark leather stays nearly as it is, pale leather dims most.
    pub fn at(&self, u: f32) -> [[u8; 3]; 2] {
        let dim = between(&DIM.map(|d| [d; 3]), u)[0];
        let most = f32::from(self.leather.into_iter().max().unwrap_or(0)) / 255.;
        let (hide, thread) = (1. - dim * (most * 2.2).min(1.), 1. - dim * 0.6);
        [self.leather.map(|v| (f32::from(v) * hide).round() as u8), self.thread.map(|v| (f32::from(v) * thread).round() as u8)]
    }
}

/// `all`, one for each stage of the day, at `u`.
fn between(all: &[Rgb; 16], u: f32) -> Rgb {
    let u = u.rem_euclid(16.);
    let (i, k) = (u as usize % 16, u.fract());
    std::array::from_fn(|c| all[i][c] + (all[(i + 1) % 16][c] - all[i][c]) * k)
}

/// The light that falls on the car at each stage of each theme, in 200ths: the sky it mirrors and the scene's own tone.
const LIGHT: [[[u8; 3]; 16]; 3] = [
    [[179, 196, 203], [190, 191, 189], [201, 173, 147], [197, 143, 138], [192, 94, 104], [183, 96, 125], [145, 80, 124], [107, 73, 123], [79, 86, 129], [71, 73, 116], [67, 60, 101], [97, 110, 143], [70, 94, 113], [134, 128, 149], [195, 169, 168], [195, 197, 197]],
    [[166, 168, 169], [165, 160, 153], [169, 156, 139], [157, 132, 123], [148, 116, 115], [139, 123, 130], [131, 130, 138], [126, 135, 146], [125, 141, 153], [123, 140, 149], [120, 137, 144], [117, 133, 143], [96, 120, 122], [123, 132, 142], [161, 153, 153], [179, 178, 177]],
    [[165, 184, 205], [165, 177, 192], [162, 157, 165], [144, 127, 143], [127, 109, 135], [101, 92, 123], [94, 87, 119], [84, 81, 116], [86, 102, 138], [94, 111, 138], [102, 122, 141], [116, 131, 156], [91, 115, 119], [115, 122, 152], [152, 149, 163], [165, 180, 197]],
];
/// The same on New Year's night, whose picture is another one.
pub const NEW_YEAR: Rgb = [0.300, 0.260, 0.450];
pub fn light(theme: Theme, u: f32) -> Rgb {
    between(&LIGHT[theme as usize].map(|l| l.map(|v| f32::from(v) / 200.)), u)
}

/// Where the map lies on the scene, which is 1672 x 941, and its size.
const AT: [usize; 2] = [656, 448];
const SIZE: [usize; 2] = [956, 336];
const SCENE: usize = 1672;

/// Two bytes a pixel: how much paint, and how light the panel is (255 is 1.1).
fn map() -> &'static [u8] {
    static MAP: OnceLock<Vec<u8>> = OnceLock::new();
    MAP.get_or_init(|| {
        let im = image::load_from_memory(include_bytes!("../assets/sky/paint.webp")).map(|im| im.into_luma_alpha8()).unwrap_or_default();
        if im.dimensions() == (SIZE[0] as u32, SIZE[1] as u32) { im.into_raw() } else { Vec::new() }
    })
}
fn texel(map: &[u8], x: i32, y: i32) -> [f32; 2] {
    let (x, y) = (x - AT[0] as i32, y - AT[1] as i32);
    if x < 0 || y < 0 || x >= SIZE[0] as i32 || y >= SIZE[1] as i32 {
        return [0.; 2];
    }
    let i = (y as usize * SIZE[0] + x as usize) * 2;
    [f32::from(map[i]) / 255., f32::from(map[i + 1]) * (1.1 / 255.)]
}

/// A picture, or a part of one, to lay the paint on.
pub struct Canvas<'a> {
    pub px: &'a mut [u8],
    /// Bytes a pixel has: 3, or 4 with an opacity, which stays.
    pub bytes: usize,
    pub w: usize,
    /// Pixels from one row to the next.
    pub row: usize,
    pub h: usize,
    /// Where its first pixel is on the scene, and how many of the scene's pixels one of its own is.
    pub at: [usize; 2],
    pub step: f32,
}

/// Lays `paint` on the car in `on`, in the light `light`. `shine`: a theme's map of what the car mirrors, RGB at the
/// scene's size, and which of its three it is; without it the reflections are taken as part of the picture.
pub fn coat(on: Canvas, paint: Paint, light: Rgb, shine: Option<(&[u8], usize)>) {
    let (Some((body, metallic)), map) = (paint.body(), map()) else { return };
    if map.is_empty() {
        return;
    }
    let Canvas { px, bytes, w, row, h, at, step } = on;
    let whole = step.fract() == 0. && step <= 2.;
    let bright = body.into_iter().fold(0f32, f32::max);
    let lit: Rgb = std::array::from_fn(|c| body[c] * light[c]);
    // Only the rows and columns the car is in.
    let span = |from: usize, map_at: usize, map_len: usize, n: usize| {
        let first = ((map_at as f32 - from as f32) / step - 1.).max(0.) as usize;
        let last = (((map_at + map_len) as f32 - from as f32) / step + 1.).max(0.) as usize;
        first.min(n)..last.min(n)
    };
    let across = span(at[0], AT[0], SIZE[0], w);
    for y in span(at[1], AT[1], SIZE[1], h) {
        for x in across.clone() {
            let (sx, sy) = (at[0] as f32 + x as f32 * step, at[1] as f32 + y as f32 * step);
            let [cover, shade] = if whole {
                texel(map, sx as i32, sy as i32)
            } else if step > 1. {
                // Much smaller: the mean of what one of its pixels covers, every second one of them.
                let n = (step / 2.).ceil() as i32;
                let mut sum = [0f32; 2];
                for j in 0..n {
                    for i in 0..n {
                        let [c, s] = texel(map, sx as i32 + i * 2, sy as i32 + j * 2);
                        (sum[0], sum[1]) = (sum[0] + c, sum[1] + s * c);
                    }
                }
                [sum[0] / (n * n) as f32, if sum[0] > 0. { sum[1] / sum[0] } else { 0. }]
            } else {
                // Larger: between the four around it.
                let (fx, fy) = (sx + step / 2. - 0.5, sy + step / 2. - 0.5);
                let (x0, y0, kx, ky) = (fx.floor() as i32, fy.floor() as i32, fx - fx.floor(), fy - fy.floor());
                let mut sum = [0f32; 2];
                for (dx, dy, k) in [(0, 0, (1. - kx) * (1. - ky)), (1, 0, kx * (1. - ky)), (0, 1, (1. - kx) * ky), (1, 1, kx * ky)] {
                    let t = texel(map, x0 + dx, y0 + dy);
                    (sum[0], sum[1]) = (sum[0] + t[0] * k, sum[1] + t[1] * k);
                }
                sum
            };
            if cover < 0.004 {
                continue;
            }
            let g = match shine {
                Some((map, c)) if whole => map.get((sy as usize * SCENE + sx as usize) * 3 + c).map_or(0., |v| f32::from(*v) / 255.),
                _ => 0.,
            };
            // Under clear coat the old black goes, and what it mirrors softens: less on a metallic.
            let keep = 1. - 0.55 * bright * (1. - g) - (0.26 + 0.34 * bright - 0.30 * metallic) * g;
            let give = shade * (1. - 0.35 * g);
            let gleam = 1. + metallic * 0.35 * ((shade - 0.78) / 0.24).clamp(-1., 1.);
            let i = (y * row + x) * bytes;
            for (c, v) in px[i..i + 3].iter_mut().enumerate() {
                let old = f32::from(*v) / 255.;
                let mut new = (old * keep + lit[c] * give) * gleam;
                // The highlights bend toward white rather than stop at it.
                if new > 0.8 {
                    new = 0.8 + 0.2 * bend((new - 0.8) / 0.2);
                }
                *v = ((old + (new - old) * cover).clamp(0., 1.) * 255. + 0.5) as u8;
            }
        }
    }
}

/// Near enough to the hyperbolic tangent, from 0 up, and much quicker.
fn bend(x: f32) -> f32 {
    let x = x.min(3.);
    x * (27. + x * x) / (27. + 9. * x * x)
}

/// The side of a sample's picture.
pub const DROP: usize = 96;
/// The sample of a paint on the menus: a small dome of it, lit from above, with the sky on its clear coat. RGBA.
pub fn drop_of(paint: Paint) -> Vec<u8> {
    let step = |a: f32, b: f32, v: f32| {
        let t = ((v - a) / (b - a)).clamp(0., 1.);
        t * t * (3. - 2. * t)
    };
    let rgb = paint.sample().map(|v| f32::from(v) / 255.);
    let mut px = Vec::with_capacity(DROP * DROP * 4);
    for y in 0..DROP {
        for x in 0..DROP {
            let [u, v] = [x, y].map(|n| (n as f32 + 0.5) / DROP as f32 * 2. - 1.);
            let d = u.hypot(v);
            let z = (1. - d * d).max(0.).sqrt();
            let shade = 0.30 + 0.86 * (-0.32 * u - 0.62 * v + 0.72 * z).max(0.);
            let q = (u / 0.66).hypot((v + 0.42) / 0.36);
            let sky = (1. - step(0.86, 1., q)) * (0.50 - 0.42 * (v + 0.78).clamp(0., 1.));
            let spot = (1. - step(0.02, 0.17, (u + 0.30).hypot(v + 0.50))) * 0.55;
            let low = step(0.72, 0.97, d) * step(0.15, 0.9, v) * 0.22;
            for c in rgb {
                let o = c * shade * (1. - 0.5 * sky) + sky * 0.62 + spot + low * (0.35 + 0.65 * c);
                px.push((o.clamp(0., 1.) * 255.) as u8);
            }
            px.push(((1. - step(0.965, 1., d)) * 255.) as u8);
        }
    }
    px
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas(px: &mut [u8], w: usize, h: usize, at: [usize; 2], step: f32) -> Canvas<'_> {
        Canvas { bytes: px.len() / (w * h), px, w, row: w, h, at, step }
    }

    #[test]
    fn keys_are_read_as_they_are_kept() {
        for paint in Paint::ALL {
            assert_eq!(Paint::of(paint.key()), paint);
            assert_eq!(paint.body().is_none(), paint == Paint::Black);
            assert_eq!(paint.dash().is_none(), paint == Paint::Black);
        }
        assert_eq!(Paint::of("orange"), Paint::Black);
    }

    #[test]
    fn black_changes_nothing_and_a_color_only_the_car() {
        assert_eq!(map().len(), SIZE[0] * SIZE[1] * 2);
        let was: Vec<u8> = (0..SCENE * 941 * 3).map(|i| (i * 7 % 200) as u8).collect();
        let mut now = was.clone();
        coat(canvas(&mut now, SCENE, 941, [0, 0], 1.), Paint::Black, [1.; 3], None);
        assert_eq!(now, was);
        coat(canvas(&mut now, SCENE, 941, [0, 0], 1.), Paint::Red, [1.; 3], None);
        let changed = |x: usize, y: usize| now[(y * SCENE + x) * 3..][..3] != was[(y * SCENE + x) * 3..][..3];
        // Its door and its roof's pillar; not a tail light, a tyre, the door's window, the plate or the road.
        assert!(changed(1420, 590) && changed(1150, 510));
        for (x, y) in [(1040, 590), (1255, 750), (1350, 520), (900, 690), (900, 800), (200, 200)] {
            assert!(!changed(x, y), "{x} {y}");
        }
    }

    /// A lamp that switches is drawn again as a part of the picture: its car is the whole picture's.
    #[test]
    fn a_part_is_painted_as_the_whole_is() {
        let was: Vec<u8> = (0..SCENE * 941 * 3).map(|i| (i * 13 % 180) as u8).collect();
        let light = light(Theme::Icy, 9.4);
        let mut all = was.clone();
        coat(canvas(&mut all, SCENE, 941, [0, 0], 1.), Paint::Silver, light, Some((&was, 1)));
        let [x, y, w, h] = [600usize, 500usize, 420usize, 260usize];
        let cut = |from: &[u8]| (y..y + h).flat_map(|r| from[(r * SCENE + x) * 3..(r * SCENE + x + w) * 3].to_vec()).collect::<Vec<u8>>();
        let mut part = cut(&was);
        coat(canvas(&mut part, w, h, [x, y], 1.), Paint::Silver, light, Some((&was, 1)));
        assert_eq!(part, cut(&all));
    }

    #[test]
    fn the_day_goes_round() {
        for theme in Theme::ALL {
            assert_eq!(light(theme, 0.), light(theme, 16.));
            assert_eq!(light(theme, 15.5)[0], (light(theme, 15.)[0] + light(theme, 0.)[0]) / 2.);
        }
        let green = Paint::Green.dash().unwrap();
        assert_eq!(green.at(0.)[0], green.leather);
        assert!(green.at(10.)[0][0] < green.leather[0]);
    }

    #[test]
    #[ignore = "timing"]
    fn the_cost() {
        let was: Vec<u8> = (0..SCENE * 941 * 3).map(|i| (i * 7 % 200) as u8).collect();
        let _ = map();
        let mut now = was.clone();
        let mut all: Vec<f64> = (0..100)
            .map(|_| {
                now.copy_from_slice(&was);
                let t = std::time::Instant::now();
                coat(canvas(&mut now, SCENE, 941, [0, 0], 1.), Paint::Silver, [0.9; 3], Some((&was, 1)));
                t.elapsed().as_secs_f64() * 1000.
            })
            .collect();
        all.sort_by(f64::total_cmp);
        println!("the car's paint: {:.2} ms, the middle of 100", all[50]);
        let mut night = vec![90u8; 2098 * 1181 * 4];
        let t = std::time::Instant::now();
        coat(canvas(&mut night, 2098, 1181, [0, 0], SCENE as f32 / 2098.), Paint::Silver, NEW_YEAR, None);
        println!("on New Year's night: {:.2} ms", t.elapsed().as_secs_f64() * 1000.);
        let mut small = vec![90u8; 320 * 180 * 3];
        let t = std::time::Instant::now();
        for _ in 0..48 {
            coat(canvas(&mut small, 320, 180, [0, 0], SCENE as f32 / 320.), Paint::Silver, [0.9; 3], None);
        }
        println!("the 48 small pictures: {:.2} ms", t.elapsed().as_secs_f64() * 1000.);
    }
}
