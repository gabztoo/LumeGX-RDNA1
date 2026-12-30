//! The sky: one painting of the coast at any time of day. The sunset painting is split into maps
//! (`assets/sky`), and [`draw`] colors them for a moment from the table in `stages.json`.
//!
//! `u` is the place in the day, 0 to 16, and wraps: 0 Midday, 4 Classic sunset, 11 Moonlight,
//! 15 Morning. The slider holds them all, from the Small hours (12) round to Moonlight (11).
//! At 4 the painting shows as it is, and no map is read.
//!
//! It is drawn on the processor, a few rows on each core, on a thread of its own ([`Painter`]):
//! the same picture on every PC, whatever its graphics driver. The designer's `scene.glsl` is
//! what [`scene`] was made from; its names are kept.

use crate::paint::{self, Paint};
use crate::{coast, cyber_noir, icy};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::time::Duration;

type Rgb = [f32; 3];

/// A theme: its own place, painted at all sixteen times of day, with its own live scenes and its own accents
/// in the menus. The time of day is kept apart from it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Theme {
    /// The coast with the car, as the launcher has always had it.
    #[default]
    Original,
    CyberNoir,
    /// The mountain pass in winter.
    Icy,
}

impl Theme {
    pub const ALL: [Theme; 3] = [Theme::Original, Theme::CyberNoir, Theme::Icy];
    /// As the settings keep it.
    pub fn key(self) -> &'static str {
        ["original", "cyber-noir", "icy"][self as usize]
    }
    pub fn of(key: &str) -> Theme {
        Theme::ALL.into_iter().find(|t| t.key() == key).unwrap_or_default()
    }
    /// Its name, the same in every language.
    pub fn name(self) -> &'static str {
        ["Original", "Cyber noir", "Icy"][self as usize]
    }
    /// Its accent: the edge of its picture where it is the one chosen.
    pub fn accent(self) -> [u8; 3] {
        [[0xff, 0x7e, 0x50], [0xb0, 0x6c, 0xff], [0x5a, 0xc5, 0xff]][self as usize]
    }
    fn stages(self) -> &'static str {
        match self {
            Theme::Original => include_str!("../assets/sky/stages.json"),
            Theme::CyberNoir => include_str!("../assets/themes/cyber-noir/stages.json"),
            Theme::Icy => include_str!("../assets/themes/icy/stages.json"),
        }
    }
    /// The small pictures of its sixteen stages, four across and four down, Midday first.
    pub fn picks(self) -> &'static [u8] {
        match self {
            Theme::Original => include_bytes!("../assets/sky/picks.jpg"),
            Theme::CyberNoir => include_bytes!("../assets/themes/cyber-noir/picks.jpg"),
            Theme::Icy => include_bytes!("../assets/themes/icy/picks.jpg"),
        }
    }
}

/// The theme chosen: what [`at`], the slider's colors and the menus' glass are of.
#[cfg(not(test))]
static THEME: AtomicU8 = AtomicU8::new(0);
#[cfg(not(test))]
fn kept<R>(with: impl FnOnce(&AtomicU8) -> R) -> R {
    with(&THEME)
}
// (The tests run side by side, each with a window of its own.)
#[cfg(test)]
fn kept<R>(with: impl FnOnce(&AtomicU8) -> R) -> R {
    thread_local!(static THEME: AtomicU8 = const { AtomicU8::new(0) });
    THEME.with(with)
}
pub fn theme() -> Theme {
    Theme::ALL[usize::from(kept(|t| t.load(Ordering::Relaxed))) % 3]
}
pub fn set_theme(theme: Theme) {
    kept(|t| t.store(theme as u8, Ordering::Relaxed));
}

pub const STAGES: usize = 16;
/// The one the painting itself shows, and where the launcher begins.
pub const CLASSIC: f32 = 4.;
/// The New Year's page is the same coast at this stage.
pub const NIGHT: f32 = 10.;
/// The slider's ends: the Small hours at its left, Moonlight at its right, and the steps between.
pub const FIRST: f32 = 12.;
pub const LAST: f32 = 11.;
pub const STEPS: f32 = 15.;
/// Where `u` is on the slider, 0 to [`STEPS`]; and the place in the day there.
pub fn slider_place(u: f32) -> f32 {
    (u - FIRST).rem_euclid(N).min(STEPS)
}
pub fn slider_scene(place: f32) -> f32 {
    (FIRST + place.clamp(0., STEPS)).rem_euclid(N)
}
const N: f32 = STAGES as f32;
/// The painting, and each map.
const SIZE: [usize; 2] = [1672, 941];

#[cfg(test)]
const COLORS: [&str; 25] = ["TOP", "MID", "LOW", "HOR", "LEFT", "GLOW", "CSH", "CLT", "SUN1", "SUN2", "CTA", "CTB", "HAZE", "SHORE", "WTA", "WTB", "GLINT", "NFL", "NTI", "PFL", "PTI", "SHINE", "MOON", "SUN3", "GAR"];
#[cfg(test)]
const NUMBERS: [&str; 27] = ["LEFTA", "GLOWR", "GLOWA", "SUNX", "SUNY", "SUNR", "SUNA", "CSA", "CLA", "HAZEA", "WHOR", "GLINTA", "SHINEA", "LIGHTS", "STARS", "MOONX", "MOONY", "MOONR", "MOONA", "LAMP", "REDA", "REDW", "HALO", "BEAC", "CITYG", "LEFTX", "DAYA"];
macro_rules! places {
    ($($name:ident)*) => { places!(@ 0usize; $($name)*); };
    (@ $n:expr; $name:ident $($rest:ident)*) => { #[allow(dead_code)] const $name: usize = $n; places!(@ $n + 1; $($rest)*); };
    (@ $n:expr;) => {};
}
places!(TOP MID LOW HOR LEFT GLOW CSH CLT SUN1 SUN2 CTA CTB HAZE SHORE WTA WTB GLINT NFL NTI PFL PTI SHINE MOON SUN3 GAR);
places!(LEFTA GLOWR GLOWA SUNX SUNY SUNR SUNA CSA CLA HAZEA WHOR GLINTA SHINEA LIGHTS STARS MOONX MOONY MOONR MOONA LAMP REDA REDW HALO BEAC CITYG LEFTX DAYA);

/// The most colors and numbers a theme's table has (the Original's colors, Cyber noir's numbers).
const MOST_C: usize = 25;
const MOST_F: usize = 33;

/// What a scene is drawn from: its theme's colors and numbers, in the order of that theme's table, and how
/// much of it is the painting itself (the Original only: 1 at the classic sunset, 0 from under half a stage
/// away).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moment {
    pub theme: Theme,
    pub c: [Rgb; MOST_C],
    pub f: [f32; MOST_F],
    pub art: f32,
    /// The car's paint, and the light that falls on it.
    pub paint: Paint,
    pub light: Rgb,
}

/// The dark glass the menus have from the sunset to first light.
struct Glass {
    veil: Rgb,
    left: f32,
    glass: Rgb,
    gt: f32,
}
/// By day the glass takes a deep version of the sky's color: how deep behind the page and in a panel, how
/// much more at the left edge, and how much richer than the sky.
struct SkyGlass {
    deep: f32,
    glass: f32,
    left: f32,
    rich: f32,
}

struct Table {
    /// The names of its colors and numbers, in its order; and which of its colors the launcher's own parts
    /// take as the sky's top, middle and horizon and as the shine on near things.
    #[cfg_attr(not(test), allow(dead_code))]
    colors: Vec<String>,
    numbers: Vec<String>,
    roles: [usize; 4],
    stages: Vec<Moment>,
    /// The hour each stage has when the sun rises at 6:30 and sets at 18:00.
    hours: Vec<f32>,
    #[cfg_attr(not(test), allow(dead_code))]
    names: Vec<String>,
    dark: Glass,
    sky: SkyGlass,
    /// For each stage, how strong the page's shade is and a panel's glass.
    strength: Vec<[f32; 2]>,
    /// The scene's light on the leather and on the side panel.
    leather: f32,
    panel: f32,
}

/// The chosen theme's table.
fn table() -> &'static Table {
    table_of(theme())
}
/// A theme's `stages.json`, as the designer keeps it, read once.
fn table_of(theme: Theme) -> &'static Table {
    static TABLES: [OnceLock<Table>; 3] = [OnceLock::new(), OnceLock::new(), OnceLock::new()];
    TABLES[theme as usize].get_or_init(|| {
        let all: serde_json::Value = serde_json::from_str(theme.stages()).expect("stages.json");
        let num = |v: &serde_json::Value| v.as_f64().expect("a number") as f32;
        let hex = |v: &serde_json::Value| {
            let s = v.as_str().expect("a color");
            [1, 3, 5].map(|i| f32::from(u8::from_str_radix(&s[i..i + 2], 16).expect("a color")) / 255.)
        };
        let rgb = |v: &serde_json::Value| [0, 1, 2].map(|i| num(&v[i]) / 255.);
        let stages = all["stages"].as_array().expect("stages");
        // "6:30 PM"
        let hour = |v: &serde_json::Value| {
            let (time, half) = v.as_str().and_then(|s| s.split_once(' ')).expect("a time");
            let (h, m) = time.split_once(':').expect("a time");
            h.parse::<f32>().expect("an hour") % 12. + if half == "PM" { 12. } else { 0. } + m.parse::<f32>().expect("minutes") / 60.
        };
        let (menus, frame) = (&all["menus"], &all["frame_light"]);
        let names = |key: &str| -> Vec<String> { all[key].as_array().expect("names").iter().map(|n| n.as_str().expect("a name").to_owned()).collect() };
        let (colors, numbers) = (names("colors"), names("numbers"));
        assert!(colors.len() <= MOST_C && numbers.len() <= MOST_F, "a larger table than any before");
        // (The Original's roles are its own names.)
        let roles = ["TOP", "MID", "HOR", "SHINE"].map(|role| {
            let name = all["roles"][role].as_str().unwrap_or(role);
            colors.iter().position(|c| c == name).expect("a role's color")
        });
        Table {
            stages: stages.iter().map(|s| Moment { theme, c: std::array::from_fn(|i| colors.get(i).map_or([0.; 3], |n| hex(&s[n.as_str()]))), f: std::array::from_fn(|i| numbers.get(i).map_or(0., |n| num(&s[n.as_str()]))), art: 0., paint: Paint::Black, light: [0.; 3] }).collect(),
            colors,
            numbers,
            roles,
            hours: stages.iter().map(|s| hour(&s["time"])).collect(),
            names: stages.iter().map(|s| s["name"].as_str().expect("a name").to_owned()).collect(),
            dark: {
                let v = &menus["dark_glass"];
                Glass { veil: rgb(&v["veil"]), left: num(&v["left"]), glass: rgb(&v["glass"]), gt: num(&v["gt"]) }
            },
            sky: {
                let v = &menus["sky_glass"];
                SkyGlass { deep: num(&v["deep"]), glass: num(&v["glass"]), left: num(&v["left"]), rich: num(&v["rich"]) }
            },
            strength: (0..STAGES).map(|i| &menus["strength_by_stage"][i.to_string().as_str()]).map(|v| [num(&v["va"]), num(&v["ga"])]).collect(),
            leather: num(&frame["leather"]),
            panel: num(&frame["panel"]),
        }
    })
}

// ---- any moment of the day ----

/// The way from the classic sunset to `u`, the shorter way round.
fn from_classic(u: f32) -> f32 {
    (u - CLASSIC + N / 2.).rem_euclid(N) - N / 2.
}

/// The sun rests a moment where the painting has it.
fn rest(u: f32) -> f32 {
    let d = from_classic(u);
    let a = d.abs();
    if a >= 1. {
        return u;
    }
    CLASSIC + d.signum() * (0.06 * a + 0.94 * ((a - 0.44).max(0.) / 0.56).powf(1.15))
}

/// How much of the painting itself is in the scene at `u`.
pub fn art(u: f32) -> f32 {
    ss(1. - (from_classic(u).abs() - 0.02) / 0.44)
}

/// The stages of `theme` blended at `u`: smooth, and never past either of the two it is between.
fn raw(theme: Theme, u: f32) -> Moment {
    let s = &table_of(theme).stages;
    let i = (u.floor() as i32).rem_euclid(STAGES as i32) as usize;
    let t = u - u.floor();
    let (t2, t3) = (t * t, t * t * t);
    let near = [s[(i + STAGES - 1) % STAGES], s[i], s[(i + 1) % STAGES], s[(i + 2) % STAGES]];
    let slope = |x: f32, y: f32| if x * y > 0. { 2. * x * y / (x + y) } else { 0. };
    let one = |[a, b, c, d]: [f32; 4]| {
        let (m1, m2) = (slope(b - a, c - b), slope(c - b, d - c));
        (2. * t3 - 3. * t2 + 1.) * b + (t3 - 2. * t2 + t) * m1 + (3. * t2 - 2. * t3) * c + (t3 - t2) * m2
    };
    Moment { theme, c: std::array::from_fn(|k| std::array::from_fn(|j| one(near.map(|m| m.c[k][j])))), f: std::array::from_fn(|k| one(near.map(|m| m.f[k]))), art: 0., paint: Paint::Black, light: paint::light(theme, u) }
}

/// The chosen theme's moment at `u`.
pub fn at(u: f32) -> Moment {
    at_of(theme(), u)
}
/// A theme's moment at `u`. The Original's sun rests where its painting has it, and the painting shows
/// through near there; the others have no painting.
pub fn at_of(theme: Theme, u: f32) -> Moment {
    let mut m = raw(theme, u);
    if theme == Theme::Original {
        let sun = raw(theme, rest(u));
        for k in [SUNX, SUNY, SUNR] {
            m.f[k] = sun.f[k];
        }
        for k in [SUN1, SUN2] {
            m.c[k] = sun.c[k];
        }
        m.art = art(u);
    }
    m
}

impl Moment {
    /// Between this one and `to`: the way from a morning scene to where the slider was taken hold of.
    pub fn toward(&self, to: &Moment, k: f32) -> Moment {
        let mix = |a: f32, b: f32| a + (b - a) * k;
        if self.theme != to.theme {
            return *to;
        }
        Moment { theme: to.theme, c: std::array::from_fn(|i| mix3(self.c[i], to.c[i], k)), f: std::array::from_fn(|i| mix(self.f[i], to.f[i])), art: mix(self.art, to.art), paint: to.paint, light: mix3(self.light, to.light, k) }
    }
    /// The color the sky gives to what lies over it.
    fn sky(&self) -> Rgb {
        let [_, mid, hor, _] = table_of(self.theme).roles;
        mix3(self.c[mid], self.c[hor], 0.5)
    }
}

// ---- the clock ----

/// The day's fixed points: the hour on the clock, and the hour the table has for it. The night's
/// middle and noon stay; the rest moves with the sunrise and the sunset.
fn knots(rise: f32, set: f32) -> [(f32, f32); 7] {
    [(0., 0.), (rise - 1.5, 5.), (rise + 1., 7.5), (12., 12.), (set - 1.5, 16.5), (set + 2.5, 20.5), (24., 24.)]
}

/// The place in the day at `hour` (0 to 24) where the sun rises and sets at these hours.
pub fn place(hour: f32, rise: f32, set: f32) -> f32 {
    let (hour, keys) = (hour.rem_euclid(24.), &table().hours);
    let k = knots(rise, set);
    let i = (1..k.len()).find(|&i| hour <= k[i].0).unwrap_or(k.len() - 1);
    let (a, b) = (k[i - 1], k[i]);
    let told = a.1 + (hour - a.0) / (b.0 - a.0) * (b.1 - a.1);
    // From noon on, as the stages are.
    let past = |h: f32| (h - 12.).rem_euclid(24.);
    let x = past(told);
    (0..STAGES)
        .find_map(|i| {
            let (a, b) = (past(keys[i]), if i + 1 == STAGES { 24. } else { past(keys[i + 1]) });
            (x < b).then(|| i as f32 + (x - a) / (b - a))
        })
        .unwrap_or(0.)
}

/// The hours that can be chosen for the sunrise and for the sunset, half an hour apart.
pub const RISES: [f32; 2] = [4.5, 8.5];
pub const SETS: [f32; 2] = [16., 21.5];

/// An hour as the settings keep it, "6:30", within what can be chosen.
pub fn hour_of(text: &str, within: [f32; 2], usual: f32) -> f32 {
    text.split_once(':')
        .and_then(|(h, m)| Some(h.trim().parse::<u8>().ok()? as f32 + m.trim().parse::<u8>().ok().filter(|m| *m < 60)? as f32 / 60.))
        .filter(|h| (within[0]..=within[1]).contains(h))
        .unwrap_or(usual)
}
pub fn hour_text(hour: f32) -> String {
    let minutes = (hour * 60.).round() as u32;
    format!("{}:{:02}", minutes / 60 % 24, minutes % 60)
}

/// What the settings keep of the place chosen: anywhere on the slider. (Between its two ends, Moonlight and
/// the Small hours, it has no place: the nearer end.)
pub fn chosen(text: &str) -> f32 {
    match text.trim().parse::<f32>() {
        Ok(u) if u > LAST && u < FIRST => u.round(),
        Ok(u) if (0. ..N).contains(&u) => u,
        _ => CLASSIC,
    }
}
pub fn chosen_text(u: f32) -> String {
    let u = (u * 100.).round() / 100.;
    format!("{u}")
}
/// The stage nearest to `u`: the one it is called by.
pub fn stage(u: f32) -> usize {
    u.round() as usize % STAGES
}
/// The English names of the stages, as the themes' tables have them: the Original's sixteen, then the other
/// themes' own sunsets.
#[cfg(test)]
pub fn stage_name(i: usize) -> &'static str {
    match i {
        16 => &table_of(Theme::CyberNoir).names[4],
        17 => &table_of(Theme::Icy).names[4],
        _ => &table_of(Theme::Original).names[i],
    }
}

// ---- the menus over it ----

/// How far the glass has gone from the dark one to the sky's, 0 to 1: all of it up to Golden hour, none from
/// the Classic sunset to the Small hours, and back by Sunrise. It moves with the scene, so nothing is timed.
pub fn day(u: f32) -> f32 {
    let u = u.rem_euclid(N);
    if u < 8. { ss((4. - u) / 2.) } else { ss((u - 12.) / 2.) }
}

/// What lies over the blurred scene behind a page, and in its panels. Colors 0 to 1, not multiplied.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Menu {
    /// The page's shade: its color, how much of it there is, and how much more at the left edge.
    pub veil: Rgb,
    pub share: f32,
    pub left: f32,
    /// The glass of a panel over that.
    pub glass: Rgb,
    pub glass_share: f32,
}

/// The menus' ground at `u`: one glass the whole day, under light words.
pub fn menu(u: f32) -> Menu {
    let (t, r, sky) = (table(), day(u), at(u).sky());
    let (i, part) = (u.rem_euclid(N).floor() as usize % STAGES, u - u.floor());
    let [va, ga]: [f32; 2] = std::array::from_fn(|k| t.strength[i][k] + (t.strength[(i + 1) % STAGES][k] - t.strength[i][k]) * part);
    // The sky's color, richer and deep.
    let most = sky[0].max(sky[1]).max(sky[2]).max(1e-4);
    let deep = |by: f32| sky.map(|x| x * (x / most).powf(t.sky.rich) * by);
    Menu { veil: mix3(t.dark.veil, deep(t.sky.deep), r), share: va, left: t.dark.left + (t.sky.left - t.dark.left) * r, glass: mix3(mix3(t.dark.glass, sky, t.dark.gt), deep(t.sky.glass), r), glass_share: ga }
}

impl Menu {
    /// How much of the page is its shade `t` of the way across it, 0 to 1 from the left.
    pub fn shade(&self, t: f32) -> f32 {
        let more = (1. - t / 0.6).clamp(0., 1.) * self.left;
        1. - (1. - self.share) * (1. - more)
    }
    /// A panel's one color over the frosted scene, its middle `t` across the page: the page's shade and the glass in one.
    pub fn panel(&self, t: f32) -> (Rgb, f32) {
        let under = self.shade(t) * (1. - self.glass_share);
        let all = under + self.glass_share;
        (std::array::from_fn(|i| (self.veil[i] * under + self.glass[i] * self.glass_share) / all), all)
    }
}

/// How much of the scene's color the leather takes, and the side panel's metal and carbon.
pub fn leather() -> f32 {
    table().leather
}
pub fn panel_share() -> f32 {
    table().panel
}
/// The light on the side panel: in its upper part and in its lower one. It changes from the one
/// to the other between 300 and 560 points down the panel. Laid on at [`panel_share`] of the map
/// of where light lands.
pub fn panel_light(u: f32) -> [Rgb; 2] {
    let m = at(u);
    let [top, _, _, shine] = table().roles;
    [m.sky(), std::array::from_fn(|i| (m.c[top][i] * 0.6 + m.c[shine][i] * 0.25).min(1.))]
}
/// How much what lives in the painting suits the scene, 0 to 1: the birds, which are dark against
/// a lit sky; the warm glint on the water, which is the low sun's; and the day's light on the
/// exhaust and in the palms' shadows on the road.
pub fn life(u: f32) -> [f32; 3] {
    const BIRDS: [f32; STAGES] = [1., 1., 1., 1., 1., 0.8, 0., 0., 0., 0., 0., 0., 0., 0., 1., 1.];
    const GLINTS: [f32; STAGES] = [0., 0.3, 0.9, 1., 1., 0.7, 0., 0., 0., 0., 0., 0., 0., 0., 0.8, 0.3];
    const DAY: [f32; STAGES] = [1., 1., 1., 1., 1., 0.9, 0.7, 0.5, 0.4, 0.35, 0.3, 0.4, 0.35, 0.6, 0.9, 1.];
    let (i, t) = (u.floor().max(0.) as usize % STAGES, u - u.floor());
    [BIRDS, GLINTS, DAY].map(|k| k[i] + (k[(i + 1) % STAGES] - k[i]) * t)
}

/// The slider's colors, one for each of its stages, from its left end.
pub fn rail() -> [Rgb; STAGES] {
    std::array::from_fn(|i| {
        let (t, [_, mid, hor, _]) = (table(), table().roles);
        let s = &t.stages[(i + FIRST as usize) % STAGES];
        mix3(s.c[mid], s.c[hor], 0.45)
    })
}

// ---- drawing ----

/// A picture without transparency.
#[derive(Clone, Debug)]
pub struct Picture {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<u8>,
}

impl Picture {
    fn read(bytes: &[u8]) -> Option<Picture> {
        let im = image::load_from_memory(bytes).ok()?.into_rgb8();
        Some(Picture { w: im.width() as usize, h: im.height() as usize, rgb: im.into_raw() })
    }
    fn get(&self, i: usize) -> Rgb {
        let p = &self.rgb[i * 3..i * 3 + 3];
        [p[0], p[1], p[2]].map(|v| f32::from(v) * (1. / 255.))
    }
    /// Smaller: each pixel the mean of those it covers.
    fn shrunk(&self, w: usize, h: usize) -> Picture {
        let mut rgb = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            let (y0, y1) = (y * self.h / h, ((y + 1) * self.h / h).max(y * self.h / h + 1));
            for x in 0..w {
                let (x0, x1) = (x * self.w / w, ((x + 1) * self.w / w).max(x * self.w / w + 1));
                let mut sum = [0u32; 3];
                for row in y0..y1 {
                    for p in self.rgb[(row * self.w + x0) * 3..(row * self.w + x1) * 3].chunks_exact(3) {
                        for k in 0..3 {
                            sum[k] += u32::from(p[k]);
                        }
                    }
                }
                let n = ((y1 - y0) * (x1 - x0)) as u32;
                rgb.extend(sum.map(|s| ((s + n / 2) / n) as u8));
            }
        }
        Picture { w, h, rgb }
    }
    /// Out of focus: `sigma` in its own pixels.
    fn blurred(&self, sigma: f32) -> Picture {
        let reach = (sigma * 3.).ceil() as i32;
        let mut k: Vec<f32> = (-reach..=reach).map(|i| (-0.5 * (i as f32 / sigma).powi(2)).exp()).collect();
        let all: f32 = k.iter().sum();
        k.iter_mut().for_each(|v| *v /= all);
        let pass = |from: &[f32], w: usize, h: usize, across: bool| {
            let mut to = vec![0f32; from.len()];
            for y in 0..h {
                for x in 0..w {
                    let mut sum = [0f32; 3];
                    for (n, part) in k.iter().enumerate() {
                        let d = n as i32 - reach;
                        let (px, py) = if across { ((x as i32 + d).clamp(0, w as i32 - 1) as usize, y) } else { (x, (y as i32 + d).clamp(0, h as i32 - 1) as usize) };
                        let p = &from[(py * w + px) * 3..(py * w + px) * 3 + 3];
                        for c in 0..3 {
                            sum[c] += p[c] * part;
                        }
                    }
                    to[(y * w + x) * 3..(y * w + x) * 3 + 3].copy_from_slice(&sum);
                }
            }
            to
        };
        let whole: Vec<f32> = self.rgb.iter().map(|v| f32::from(*v)).collect();
        let done = pass(&pass(&whole, self.w, self.h, true), self.w, self.h, false);
        Picture { w: self.w, h: self.h, rgb: done.into_iter().map(|v| v.round().clamp(0., 255.) as u8).collect() }
    }
}

/// A theme's maps, unpacked, as its designer's own drawing takes them.
pub enum Maps {
    Coast(coast::Maps),
    Cyber(cyber_noir::Maps),
    Icy(Box<icy::Maps>),
}

fn rgb_of(bytes: &[u8], size: [usize; 2]) -> Option<Vec<u8>> {
    Picture::read(bytes).filter(|p| [p.w, p.h] == size).map(|p| p.rgb)
}
/// `files` unpacked on as many threads, each at its size; none where one cannot be read.
fn unpacked<const N: usize>(files: [(&'static [u8], [usize; 2]); N]) -> Option<[Vec<u8>; N]> {
    let all = std::thread::scope(|threads| files.map(|(bytes, size)| threads.spawn(move || rgb_of(bytes, size))).map(|t| t.join().ok().flatten()));
    if all.iter().any(Option::is_none) {
        return None;
    }
    Some(all.map(|one| one.unwrap_or_default()))
}

/// The maps of `theme`: shared by the thread that draws the still pictures and the one that plays the live
/// scenes, and let go once neither holds them. One theme's at a time.
pub fn maps(theme: Theme) -> Option<std::sync::Arc<Maps>> {
    static KEPT: std::sync::Mutex<(Theme, std::sync::Weak<Maps>)> = std::sync::Mutex::new((Theme::Original, std::sync::Weak::new()));
    let mut kept = KEPT.lock().ok()?;
    if let Some(maps) = kept.1.upgrade().filter(|_| kept.0 == theme) {
        return Some(maps);
    }
    let small = [280, 158];
    let maps = match theme {
        Theme::Original => {
            // The painting; R near things, G city and shore, B water (the rest is sky); R cloud body, G its lit
            // edge, B the city's shading; R shape, G shine, B the tail lights; R windows and stars, G the order
            // they switch on, B plants; R ripples, G the sun's glints, B where the daylight painting applies; R
            // the glow over the city, G the tail lights', B the city's lights in the water; the same view by day.
            let [art, parts, far, near, lights, water, soft, day] = unpacked([include_bytes!("../assets/sky/art.webp").as_slice(), include_bytes!("../assets/sky/parts.webp"), include_bytes!("../assets/sky/far.webp"), include_bytes!("../assets/sky/near.webp"), include_bytes!("../assets/sky/lights.webp"), include_bytes!("../assets/sky/water.webp"), include_bytes!("../assets/sky/soft.webp"), include_bytes!("../assets/sky/day.webp")].map(|b| (b, SIZE)))?;
            let map = |px| coast::Map { w: SIZE[0], h: SIZE[1], px };
            Maps::Coast(coast::Maps { art: map(art), parts: map(parts), far: map(far), near: map(near), lights: map(lights), water: map(water), soft: map(soft), day: map(day) })
        }
        Theme::CyberNoir => {
            let [form, city, glow, when_a, when_b, life] = unpacked([
                (include_bytes!("../assets/themes/cyber-noir/form.webp").as_slice(), SIZE),
                (include_bytes!("../assets/themes/cyber-noir/city.webp"), SIZE),
                (include_bytes!("../assets/themes/cyber-noir/glow.webp"), SIZE),
                (include_bytes!("../assets/themes/cyber-noir/when-a.webp"), SIZE),
                (include_bytes!("../assets/themes/cyber-noir/when-b.webp"), SIZE),
                (include_bytes!("../assets/themes/cyber-noir/life.webp"), [669, 335]),
            ])?;
            let map = |px| cyber_noir::Map { w: SIZE[0], h: SIZE[1], px };
            let city = map(city);
            let open = cyber_noir::Open::new(&city);
            Maps::Cyber(cyber_noir::Maps { form: map(form), city, glow: map(glow), when_a: map(when_a), when_b: map(when_b), life: cyber_noir::Map { w: 669, h: 335, px: life }, open })
        }
        Theme::Icy => {
            let [mount, near, light, mix, glow, aurora, soft, mount_blur, mix_blur, aurora_blur] = unpacked([
                (include_bytes!("../assets/themes/icy/mount.webp").as_slice(), SIZE),
                (include_bytes!("../assets/themes/icy/near.webp"), SIZE),
                (include_bytes!("../assets/themes/icy/light.webp"), SIZE),
                (include_bytes!("../assets/themes/icy/mix.webp"), SIZE),
                (include_bytes!("../assets/themes/icy/glow.webp"), SIZE),
                (include_bytes!("../assets/themes/icy/aurora.webp"), SIZE),
                (include_bytes!("../assets/themes/icy/soft.webp"), SIZE),
                (include_bytes!("../assets/themes/icy/mount-blur.webp"), small),
                (include_bytes!("../assets/themes/icy/mix-blur.webp"), small),
                (include_bytes!("../assets/themes/icy/aurora-blur.webp"), small),
            ])?;
            let (map, less) = (|px| icy::Map { w: SIZE[0], h: SIZE[1], px }, |px| icy::Map { w: small[0], h: small[1], px });
            Maps::Icy(Box::new(icy::Maps { mount: map(mount), near: map(near), light: map(light), mix: map(mix), glow: map(glow), aurora: map(aurora), soft: map(soft), mount_blur: less(mount_blur), mix_blur: less(mix_blur), aurora_blur: less(aurora_blur) }))
        }
    };
    let maps = std::sync::Arc::new(maps);
    *kept = (theme, std::sync::Arc::downgrade(&maps));
    Some(maps)
}

impl Moment {
    /// As each designer's drawing takes it.
    pub fn coast(&self) -> coast::Moment {
        coast::Moment { c: self.c, f: std::array::from_fn(|i| self.f[i]), art: self.art }
    }
    fn cyber(&self) -> cyber_noir::Moment {
        cyber_noir::Moment { c: std::array::from_fn(|i| self.c[i]), f: self.f }
    }
    fn icy(&self) -> icy::Moment {
        icy::Moment { c: std::array::from_fn(|i| self.c[i]), f: std::array::from_fn(|i| self.f[i]) }
    }
    /// For a picture the live scenes play on: without what they bring moving themselves, Cyber noir's rain and
    /// Icy's snowfall and northern lights. A picture that stands still keeps them.
    pub fn for_live(mut self) -> Moment {
        match self.theme {
            Theme::Original => {}
            Theme::CyberNoir => self.f[cyber_noir::RAIN_] = 0.,
            Theme::Icy => (self.f[icy::FLAKE], self.f[icy::AUR]) = (0., 0.),
        }
        self
    }
    /// How many numbers its theme has: those the live scenes switch by name.
    pub fn numbers(&mut self) -> &mut [f32] {
        let n = table_of(self.theme).numbers.len();
        &mut self.f[..n]
    }
}
/// The classic sunset's own colors: what the drawing misses of the painting is added near it.
fn classic() -> coast::Moment {
    table_of(Theme::Original).stages[CLASSIC as usize].coast()
}
/// A part of the picture of `m`, x, y, width and height in pixels: for lamps that switch.
pub fn draw_part(maps: &Maps, m: &Moment, r: [usize; 4]) -> Vec<u8> {
    let mut rgb = match maps {
        Maps::Coast(maps) => coast::draw_part(maps, &m.coast(), &classic(), r),
        Maps::Cyber(maps) => cyber_noir::draw_part(maps, &m.cyber(), r),
        Maps::Icy(maps) => icy::draw_part(maps, &m.icy(), r),
    };
    coat(&mut rgb, maps, m, r, 1);
    rgb
}
/// The car's paint on a picture just drawn, or on a part of one at `r`.
fn coat(rgb: &mut [u8], maps: &Maps, m: &Moment, r: [usize; 4], step: usize) {
    // What the car mirrors, as each theme's own map has it.
    let shine = match maps {
        Maps::Coast(maps) => (maps.near.px.as_slice(), 1),
        Maps::Cyber(maps) => (maps.city.px.as_slice(), 0),
        Maps::Icy(maps) => (maps.near.px.as_slice(), 1),
    };
    paint::coat(paint::Canvas { px: rgb, bytes: 3, w: r[2], row: r[2], h: r[3], at: [r[0], r[1]], step: step as f32 }, m.paint, m.light, Some(shine));
}

fn mix3(a: Rgb, b: Rgb, k: f32) -> Rgb {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * k)
}
fn add(to: &mut Rgb, c: Rgb, k: f32) {
    for i in 0..3 {
        to[i] += c[i] * k;
    }
}
fn ss(x: f32) -> f32 {
    let x = x.clamp(0., 1.);
    x * x * (3. - 2. * x)
}
fn fract(x: f32) -> f32 {
    x - x.floor()
}

/// The whole scene of `m`, its rows shared out among the processor's cores: at the maps' own size, or a quarter
/// of the work while it goes on changing.
pub fn draw(m: &Moment, maps: &Maps, half: bool) -> Picture {
    let step = if half { 2 } else { 1 };
    let (w, h) = (SIZE[0] / step, SIZE[1] / step);
    let mut rgb = vec![0u8; w * h * 3];
    let cores = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, 8);
    match maps {
        Maps::Coast(maps) => coast::draw(maps, &m.coast(), &classic(), &mut rgb, cores, step),
        Maps::Cyber(maps) => cyber_noir::draw(maps, &m.cyber(), &mut rgb, cores, step),
        Maps::Icy(maps) => icy::draw(maps, &m.icy(), &mut rgb, cores, step),
    }
    coat(&mut rgb, maps, m, [0, 0, w, h], step);
    Picture { w, h, rgb }
}

// ---- what the rest of the window takes from it ----

/// The scene out of focus behind the pages, softer still inside their panels, and its colors in a
/// few pixels, for the light on the leather.
#[derive(Clone, Debug)]
pub struct Blurs {
    pub far: Picture,
    pub frost: Picture,
    pub few: Picture,
}

fn blurs(scene: &Picture) -> Blurs {
    // The page's scene is blurred by 12 points, a panel's by 14 more, on a scene 1344 points wide drawn 1.06 as large.
    const POINT: f32 = 1. / (1344. * 1.06);
    let small = scene.shrunk(209, 117);
    let [far, frost] = [12., 12f32.hypot(14.)].map(|points| small.blurred(points * POINT * 209.));
    Blurs { far, frost, few: scene.shrunk(FEW[0], FEW[1]) }
}
const FEW: [usize; 2] = [64, 36];

impl Blurs {
    /// The scene's color at `x` across it, 0 to 1, over the heights from `y0` to `y1`: soft along the bar beside it.
    pub fn beside(&self, x: f32, y0: f32, y1: f32) -> Rgb {
        let (w, h) = (self.few.w, self.few.h);
        let rows = (y0 * h as f32).clamp(0., h as f32 - 1.) as usize..=(y1 * h as f32).clamp(0., h as f32 - 1.) as usize;
        let n = rows.clone().count() as f32;
        let column = |c: i32| {
            let c = c.clamp(0, w as i32 - 1) as usize;
            let mut sum = [0f32; 3];
            for y in rows.clone() {
                add(&mut sum, self.few.get(y * w + c), 1. / n);
            }
            sum
        };
        let soft = |c: i32| {
            let mut sum = column(c).map(|v| v * 0.5);
            add(&mut sum, column(c - 1), 0.25);
            add(&mut sum, column(c + 1), 0.25);
            sum
        };
        let p = x * w as f32 - 0.5;
        mix3(soft(p.floor() as i32), soft(p.floor() as i32 + 1), fract(p))
    }
}

/// A scene as it comes from the [`Painter`].
pub struct Drawn {
    /// The one asked for, by its number.
    pub number: u64,
    pub scene: Option<Picture>,
    /// What it was drawn from, and its place in the day.
    pub moment: Moment,
    pub u: f32,
    pub blurs: Blurs,
}

struct Order {
    number: u64,
    moment: Moment,
    u: f32,
    half: bool,
    live: bool,
}

/// Draws scenes on a thread of its own, the newest asked for only. The maps are unpacked with the
/// first one that needs them, and let go with the thread once nothing was asked for a while.
#[derive(Default)]
pub struct Painter {
    orders: Option<Sender<Order>>,
    done: Option<Receiver<Drawn>>,
    number: u64,
    waiting: bool,
    /// One that was done just as its thread was asked after ([`Painter::lost`]).
    early: Option<Drawn>,
}

/// How long the maps are kept after the last scene: the slider may be taken up again.
const KEEP: Duration = Duration::from_secs(3);

impl Painter {
    /// Asks for the scene of `moment`, at half its size while it goes on changing. `ready` is called as each is done.
    /// `live`: the live scenes will play on it.
    pub fn ask(&mut self, moment: Moment, u: f32, half: bool, live: bool, ready: impl Fn() + Send + 'static) {
        self.number += 1;
        let mut order = Order { number: self.number, moment, u, half, live };
        self.waiting = true;
        if let Some(orders) = &self.orders {
            match orders.send(order) {
                Ok(()) => return,
                Err(back) => order = back.0,
            }
        }
        let ((orders, from), (to, done)) = (channel(), channel());
        let _ = orders.send(order);
        (self.orders, self.done) = (Some(orders), Some(done));
        std::thread::spawn(move || work(&from, &to, &ready));
    }
    /// The newest scene done, if there is one; with `wait`, the one asked for last, waited for up to that long.
    pub fn take(&mut self, wait: Option<Duration>) -> Option<Drawn> {
        let done = self.done.as_ref()?;
        let mut newest: Option<Drawn> = done.try_iter().last().or(self.early.take());
        self.early = None;
        if let Some(wait) = wait.filter(|_| self.waiting) {
            let until = std::time::Instant::now() + wait;
            while newest.as_ref().is_none_or(|d| d.number != self.number) {
                match done.recv_timeout(until.saturating_duration_since(std::time::Instant::now())) {
                    Ok(d) => newest = Some(d),
                    Err(_) => break,
                }
            }
        }
        if newest.as_ref().is_some_and(|d| d.number == self.number) {
            self.waiting = false;
        }
        newest
    }
}

impl Painter {
    /// A scene was asked for and is not done yet.
    pub fn waiting(&self) -> bool {
        self.waiting
    }
    /// Its thread ended without the scene asked for: it had just gone to rest, or a map cannot be read.
    pub fn lost(&mut self) -> bool {
        let lost = self.waiting
            && match self.done.as_ref().map(|d| d.try_recv()) {
                Some(Ok(drawn)) => {
                    self.early = Some(drawn);
                    false
                }
                Some(Err(TryRecvError::Disconnected)) => self.early.is_none(),
                _ => false,
            };
        if lost {
            *self = Painter { number: self.number, ..Painter::default() };
        }
        lost
    }
}

fn work(from: &Receiver<Order>, to: &Sender<Drawn>, ready: &dyn Fn()) {
    let mut maps: Option<(Theme, std::sync::Arc<Maps>)> = None;
    // The last picture before its paint, and what it was drawn from: another paint on it is only the car's.
    let mut bare: Option<(Moment, Picture)> = None;
    loop {
        let mut order = match from.recv_timeout(KEEP) {
            Ok(order) => order,
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return,
        };
        while let Ok(newer) = from.try_recv() {
            order = newer;
        }
        let theme = order.moment.theme;
        if maps.as_ref().is_none_or(|(of, _)| *of != theme) {
            // (The other theme's go first: one theme's maps at a time.)
            drop(maps.take());
            maps = self::maps(theme).map(|m| (theme, m));
        }
        let Some((_, all)) = &maps else { return };
        let moment = if order.live { order.moment.for_live() } else { order.moment };
        let plain = Moment { paint: Paint::Black, ..moment };
        let step = if order.half { 2 } else { 1 };
        let mut scene = match &bare {
            Some((of, kept)) if *of == plain && kept.w == SIZE[0] / step => kept.clone(),
            _ => {
                let drawn = draw(&plain, all, order.half);
                bare.insert((plain, drawn)).1.clone()
            }
        };
        coat(&mut scene.rgb, all, &moment, [0, 0, scene.w, scene.h], step);
        let drawn = Drawn { number: order.number, blurs: blurs(&scene), scene: Some(scene), moment, u: order.u };
        if to.send(drawn).is_err() {
            return;
        }
        ready();
        // A picture the live scenes will not play on gets its plate from the window, the small ones to choose by too: what
        // that needs is read here, once.
        for theme in [theme].into_iter().chain(Theme::ALL) {
            crate::alive::warm(theme);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_is_read_in_the_order_it_is_drawn_from() {
        let all: serde_json::Value = serde_json::from_str(include_str!("../assets/sky/stages.json")).unwrap();
        let names = |k: &str| all[k].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_owned()).collect::<Vec<_>>();
        assert_eq!(names("colors"), COLORS);
        assert_eq!(names("numbers"), NUMBERS);
        assert_eq!((COLORS[MOON], COLORS[GLOW], NUMBERS[LEFTX], NUMBERS[LIGHTS]), ("MOON", "GLOW", "LEFTX", "LIGHTS"));
        assert_eq!(all["classic"].as_f64(), Some(f64::from(CLASSIC)));
        let t = table_of(Theme::Original);
        assert_eq!((t.stages.len(), &t.colors[..], &t.numbers[..], t.roles), (STAGES, &COLORS.map(str::to_owned)[..], &NUMBERS.map(str::to_owned)[..], [TOP, MID, HOR, SHINE]));
        assert_eq!((t.names[4].as_str(), t.names[15].as_str()), ("Classic sunset", "Morning"));
        // The other themes have their own tables, of the same day: their own sunset, and the roles they name.
        let (cyber, icy) = (table_of(Theme::CyberNoir), table_of(Theme::Icy));
        assert_eq!((cyber.colors.len(), cyber.numbers.len(), cyber.names[4].as_str()), (cyber_noir::NC, cyber_noir::NF, "Red sunset"));
        assert_eq!((icy.colors.len(), icy.numbers.len(), icy.names[4].as_str()), (icy::NC, icy::NF, "Alpine sunset"));
        assert_eq!((cyber.numbers[cyber_noir::RAIN_].as_str(), icy.numbers[icy::FLAKE].as_str(), icy.numbers[icy::AUR].as_str()), ("RAIN", "FLAKE", "AUR"));
        assert_eq!(cyber.roles.map(|i| cyber.colors[i].as_str()), ["TOP", "SMOG", "HOR", "NLT"]);
        assert_eq!((cyber.hours.clone(), icy.hours.clone()), (t.hours.clone(), t.hours.clone()));
        for theme in Theme::ALL {
            assert_eq!(Theme::of(theme.key()), theme);
        }
    }

    /// Against the designer's own sums (the page of the package, run in node; the haze of the day's stages, which
    /// the designer changed since, is what this gives).
    #[test]
    fn a_moment_is_blended_as_the_designer_does() {
        // The designer's own blending, from the same table, at every twentieth of a stage.
        let stages: Vec<coast::Moment> = table_of(Theme::Original).stages.iter().map(Moment::coast).collect();
        for step in 0..STAGES * 20 {
            let u = step as f32 / 20.;
            let (m, want) = (at(u), coast::at(&stages, u));
            let near = |a: f32, b: f32, what: &str| assert!((a - b).abs() < 1e-4 * b.abs().max(1.), "{u} {what}: {a} {b}");
            for k in 0..COLORS.len() {
                for j in 0..3 {
                    near(m.c[k][j], want.c[k][j], COLORS[k]);
                }
            }
            for k in 0..NUMBERS.len() {
                near(m.f[k], want.f[k], NUMBERS[k]);
            }
            near(m.art, want.art, "art");
        }
        // Round the day, and each stage is itself.
        assert_eq!(at(16.), at(0.));
        for (i, s) in table().stages.iter().enumerate() {
            assert_eq!(at(i as f32).c, s.c, "{i}");
        }
    }

    #[test]
    fn the_clock_finds_its_place() {
        let want: [(f32, f32, f32, f32); 30] = [
            (0., 6.5, 18., 11.),
            (3., 6.5, 18., 11.75),
            (6.5, 6.5, 18., 14.),
            (8., 6.5, 18., 14.75),
            (12., 6.5, 18., 0.),
            (15., 6.5, 18., 0.85714),
            (18., 6.5, 18., 4.),
            (18.5, 6.5, 18., 5.),
            (20., 6.5, 18., 8.5),
            (23.5, 6.5, 18., 10.8),
            (0., 5.5, 20.5, 11.),
            (3., 5.5, 20.5, 11.9375),
            (5.5, 5.5, 20.5, 14.),
            (7., 5.5, 20.5, 14.70455),
            (12., 5.5, 20.5, 0.),
            (15., 5.5, 20.5, 0.55102),
            (20.5, 5.5, 20.5, 4.),
            (21., 5.5, 20.5, 5.),
            (22.5, 5.5, 20.5, 8.5),
            (23.5, 5.5, 20.5, 10.3),
            (0., 8., 16.5, 11.),
            (3., 8., 16.5, 11.57692),
            (8., 8., 16.5, 14.),
            (9.5, 8., 16.5, 14.875),
            (12., 8., 16.5, 0.),
            (15., 8., 16.5, 1.57143),
            (16.5, 8., 16.5, 4.),
            (17., 8., 16.5, 5.),
            (18.5, 8., 16.5, 8.5),
            (23.5, 8., 16.5, 10.86),
        ];
        for (hour, rise, set, u) in want {
            assert!((place(hour, rise, set) - u).abs() < 2e-3, "{hour} {rise} {set}: {} {u}", place(hour, rise, set));
        }
        // On through the day, never back, whatever is chosen.
        for rise in RISES {
            for set in SETS {
                let all: Vec<f32> = (0..24 * 60).map(|m| place(12. + m as f32 / 60., rise, set)).collect();
                assert!(all.windows(2).all(|w| w[1] >= w[0]), "{rise} {set}");
            }
        }
    }

    #[test]
    fn hours_are_kept_as_they_are_read() {
        for (text, h) in [("6:30", 6.5), ("5:00", 5.), ("4:30", 4.5), ("8:30", 8.5)] {
            assert_eq!((hour_of(text, RISES, 6.5), hour_text(h)), (h, text.to_owned()));
        }
        for wrong in ["", "x", "3:00", "9:00", "6:75", "-6:30", "630"] {
            assert_eq!(hour_of(wrong, RISES, 6.5), 6.5, "{wrong}");
        }
        assert_eq!(hour_of("21:30", SETS, 18.), 21.5);
    }

    #[test]
    fn the_place_chosen_is_kept_and_only_the_slider_has_a_knob() {
        for (text, u) in [("4", 4.), ("0", 0.), ("11", 11.), ("7.25", 7.25), ("13", 13.), ("12.4", 12.4), ("11.2", 11.), ("11.7", 12.), ("15.9", 15.9), ("16", 4.), ("-1", 4.), ("", 4.), ("NaN", 4.)] {
            assert_eq!(chosen(text), u, "{text}");
            assert_eq!(chosen(&chosen_text(chosen(text))), u);
        }
        assert_eq!([12., 15., 0., 4., 11.].map(slider_place), [0., 3., 4., 8., 15.]);
        assert!((0..16).all(|i| slider_scene(slider_place(i as f32)) == i as f32));
        assert_eq!((stage(3.4), stage(3.6), stage(15.8)), (3, 4, 0));
    }

    #[test]
    fn the_glass_is_the_dark_one_at_night_and_the_skys_by_day() {
        for (u, d) in [(0., 1.), (2., 1.), (3., 0.5), (4., 0.), (11., 0.), (12., 0.), (13., 0.5), (14., 1.), (15.99, 1.)] {
            assert!((day(u) - d).abs() < 1e-6, "{u}");
        }
        let dark = menu(4.);
        assert!((dark.shade(1.) - 0.56).abs() < 1e-6 && (dark.shade(0.) - (1. - 0.44 * 0.47)).abs() < 1e-6 && (dark.glass_share - 0.62).abs() < 1e-6);
        assert_eq!(dark.veil, [12. / 255., 11. / 255., 15. / 255.]);
        // Midday: a deep blue, and more of the scene through it.
        let noon = menu(0.);
        assert!(noon.veil[2] > 2. * noon.veil[0] && noon.veil[2] < 0.3 && (noon.share - 0.59).abs() < 1e-6 && (noon.glass_share - 0.25).abs() < 1e-6 && (noon.left - 0.3).abs() < 1e-6, "{noon:?}");
        let between = menu(3.5);
        assert!((between.share - 0.58).abs() < 1e-6 && (between.glass_share - 0.475).abs() < 1e-6);
    }

    /// A scene done between the look for it and the one at its thread is there at the next look.
    #[test]
    fn a_scene_done_a_moment_late_is_not_thrown_away() {
        let mut p = Painter::default();
        p.ask(at(8.), 8., true, false, || {});
        let until = std::time::Instant::now() + Duration::from_secs(60);
        while p.early.is_none() {
            assert!(!p.lost() && std::time::Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(p.take(None).unwrap().number, 1);
        assert!(!p.waiting() && p.take(None).is_none());
    }

    #[test]
    fn the_classic_sunset_is_the_painting_itself() {
        let mut p = Painter::default();
        p.ask(at(CLASSIC), CLASSIC, false, false, || {});
        let d = p.take(Some(Duration::from_secs(60))).unwrap();
        assert!(d.scene.as_ref().is_some_and(|s| matches!(&*maps(Theme::Original).unwrap(), Maps::Coast(m) if m.art.px == s.rgb)) && d.number == 1 && !p.waiting);
        // Changing: only the last one asked for is waited for, whole.
        for i in 0..5 {
            p.ask(at(8. + i as f32 / 10.), 8., true, false, || {});
        }
        p.ask(at(10.), 10., false, false, || {});
        let d = p.take(Some(Duration::from_secs(60))).unwrap();
        let scene = d.scene.unwrap();
        assert_eq!(([scene.w, scene.h], d.number), (SIZE, 7));
        // By night the sky over the page is darker than by day, and so is what the leather takes.
        p.ask(at(0.), 0., true, false, || {});
        let day = p.take(Some(Duration::from_secs(60))).unwrap();
        assert_eq!(day.scene.as_ref().unwrap().w, SIZE[0] / 2);
        let sum = |c: Rgb| c.iter().sum::<f32>();
        assert!(sum(day.blurs.beside(0.5, 0., 0.05)) > sum(d.blurs.beside(0.5, 0., 0.05)) + 1.);
    }

    /// What a scene costs from the asking to the picture, and the memory held meanwhile and after.
    #[test]
    #[ignore = "measures"]
    fn the_cost() {
        let held = || {
            let ask = format!("(Get-Process -Id {}).PrivateMemorySize64 / 1MB", std::process::id());
            let out = std::process::Command::new("powershell").args(["-NoProfile", "-Command", &ask]).output().unwrap().stdout;
            String::from_utf8_lossy(&out).trim().to_owned()
        };
        table();
        println!("memory before: {} MB", held());
        let mut p = Painter::default();
        let mut one = |name: &str, u: f32, half: bool| {
            let t = std::time::Instant::now();
            p.ask(at(u), u, half, false, || {});
            let d = p.take(Some(Duration::from_secs(60))).unwrap();
            println!("{name}: {:?}", t.elapsed());
            d
        };
        drop(one("the sunset, from nothing", 4., false));
        drop(one("the first other one, whole", 8., false));
        drop(one("the first at half", 8.1, true));
        for i in 0..5 {
            drop(one("dragged", 6. + i as f32 * 0.3, true));
        }
        drop(one("dragged near the sunset", 4.1, true));
        drop(one("let go", 9., false));
        println!("memory with the maps: {} MB", held());
        std::thread::sleep(KEEP + Duration::from_secs(1));
        println!("memory after: {} MB", held());
    }

    /// The small pictures the scenes are picked by, the designer's, are each theme's stages as the launcher draws
    /// them.
    /// The pictures kept as WebP are, to the pixel, the PNGs they were made from: read as the launcher reads them
    /// (three colors, with what is see-through, and as a light with it). `LUMEGX_OLD_PICTURES` names a folder that
    /// holds the PNGs under the same path from the repository's top.
    #[test]
    #[ignore = "compares with the PNGs of before, given in LUMEGX_OLD_PICTURES"]
    fn the_smaller_pictures_are_the_same_pictures() {
        let old = std::path::PathBuf::from(std::env::var("LUMEGX_OLD_PICTURES").expect("LUMEGX_OLD_PICTURES"));
        let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(|p| p.parent()).unwrap();
        let mut folders: Vec<_> = ["apps/larp-launcher/assets/sky", "apps/larp-launcher/assets/themes", "apps/larp-launcher/assets/controls", "apps/larp-launcher/assets/trim", "crates/lumegx-hero/assets/new-year"].map(|f| here.join(f)).into();
        let (mut seen, mut took) = (0, [std::time::Duration::ZERO; 2]);
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if path.extension().is_some_and(|e| e == "webp") {
                    let was = old.join(path.strip_prefix(here).unwrap()).with_extension("png");
                    let (new, was) = (std::fs::read(&path).unwrap(), std::fs::read(&was).unwrap_or_else(|e| panic!("{}: {e}", was.display())));
                    let at = std::time::Instant::now();
                    let new = image::load_from_memory(&new).unwrap();
                    took[0] += at.elapsed();
                    let at = std::time::Instant::now();
                    let was = image::load_from_memory(&was).unwrap();
                    took[1] += at.elapsed();
                    assert_eq!((new.width(), new.height()), (was.width(), was.height()), "{}", path.display());
                    assert!(new.to_rgb8().as_raw() == was.to_rgb8().as_raw(), "{}: its colors", path.display());
                    assert!(new.to_rgba8().as_raw() == was.to_rgba8().as_raw(), "{}: what is see-through", path.display());
                    assert!(new.to_luma_alpha8().as_raw() == was.to_luma_alpha8().as_raw(), "{}: as a light", path.display());
                    seen += 1;
                }
            }
        }
        println!("read on one thread: all as WebP {:?}, all as PNG {:?}", took[0], took[1]);
        assert_eq!(seen, 38 + 15);
    }

    #[test]
    fn the_picks_show_the_stages_as_they_are() {
        for theme in Theme::ALL {
            let (maps, kept) = (maps(theme).unwrap(), Picture::read(theme.picks()).unwrap());
            let (w, h) = (kept.w / 4, kept.h / 4);
            assert_eq!((w, h), (320, 180));
            let mut off = 0.;
            for i in 0..STAGES {
                let one = draw(&at_of(theme, i as f32), &maps, true).shrunk(w, h);
                for y in 0..h {
                    let from = ((i / 4 * h + y) * w * 4 + i % 4 * w) * 3;
                    off += one.rgb[y * w * 3..(y + 1) * w * 3].iter().zip(&kept.rgb[from..from + w * 3]).map(|(a, b)| f64::from(a.abs_diff(*b))).sum::<f64>();
                }
            }
            let off = off / kept.rgb.len() as f64;
            // (Made smaller another way than here: a wrong stage is some thirty off.)
            assert!(off < 9., "{}: {off}", theme.name());
        }
    }

    /// `LUMEGX_STAGES=<a theme, as the settings name it>;<its designer's reference/stages>;<folder to write to>`: every
    /// stage drawn, compared, and timed.
    #[test]
    #[ignore = "writes pictures, to be looked at beside the designer's"]
    fn every_stage() {
        let both = std::env::var("LUMEGX_STAGES").unwrap();
        let (theme, both) = both.split_once(';').unwrap();
        let theme = Theme::of(theme);
        let (from, to) = both.split_once(';').unwrap();
        let mut files: Vec<_> = std::fs::read_dir(from).unwrap().map(|f| f.unwrap().path()).collect();
        files.sort();
        let t = std::time::Instant::now();
        let maps = maps(theme).unwrap();
        println!("maps read in {:?}", t.elapsed());
        for (i, file) in files.iter().enumerate() {
            let m = at_of(theme, i as f32);
            let t = std::time::Instant::now();
            let p = draw(&m, &maps, false);
            let whole = t.elapsed();
            let t = std::time::Instant::now();
            draw(&m, &maps, true);
            let small = t.elapsed();
            let t = std::time::Instant::now();
            blurs(&p);
            let blur = t.elapsed();
            let want = image::open(file).unwrap().into_rgb8();
            let want = image::imageops::resize(&want, SIZE[0] as u32, SIZE[1] as u32, image::imageops::FilterType::Triangle).into_raw();
            let mut off: Vec<u8> = p.rgb.iter().zip(&want).map(|(a, b)| a.abs_diff(*b)).collect();
            let mean = off.iter().map(|v| f64::from(*v)).sum::<f64>() / off.len() as f64;
            let shift: Vec<f64> = (0..3).map(|c| p.rgb.iter().zip(&want).skip(c).step_by(3).map(|(a, b)| f64::from(*a) - f64::from(*b)).sum::<f64>() / (off.len() / 3) as f64).collect();
            off.sort_unstable();
            println!("{:2} {:15} mean {mean:.2} of 255, 99th {}, shift {:.2} {:.2} {:.2}; drawn {whole:?}, half {small:?}, blurs {blur:?}", i + 1, table_of(theme).names[i], off[off.len() * 99 / 100], shift[0], shift[1], shift[2]);
            image::save_buffer(std::path::Path::new(to).join(file.with_extension("png").file_name().unwrap()), &p.rgb, SIZE[0] as u32, SIZE[1] as u32, image::ColorType::Rgb8).unwrap();
        }
    }
}
