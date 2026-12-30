// LumeGX live scenes, drawn on the CPU. Plain Rust, no crates. It plays the scenes in live.json over the finished picture of the hour.
// The picture of the hour ("base") is drawn once and kept. Each frame only the small areas where something moves are put back and drawn again.
#![allow(dead_code, clippy::all)]
use std::collections::HashMap;
pub const W: usize = 1672;
pub const H: usize = 941;

// ---------------------------------------------------------------- a small JSON reader, so that this file stands alone. Use serde_json if you have it
#[derive(Clone, Debug)] pub enum J { Null, Num(f32), Str(String), Arr(Vec<J>), Obj(Vec<(String, J)>) }
impl J {
    pub fn parse(s: &str) -> J { let b: Vec<char> = s.chars().collect(); let mut i = 0; J::val(&b, &mut i) }
    fn sp(b: &[char], i: &mut usize) { while *i < b.len() && (b[*i].is_whitespace() || b[*i] == ',' || b[*i] == ':') { *i += 1; } }
    fn val(b: &[char], i: &mut usize) -> J {
        J::sp(b, i); match b[*i] {
            '{' => { *i += 1; let mut o = vec![]; loop { J::sp(b, i); if b[*i] == '}' { *i += 1; return J::Obj(o); } if let J::Str(k) = J::val(b, i) { let v = J::val(b, i); o.push((k, v)); } } }
            '[' => { *i += 1; let mut a = vec![]; loop { J::sp(b, i); if b[*i] == ']' { *i += 1; return J::Arr(a); } a.push(J::val(b, i)); } }
            '"' => { *i += 1; let mut s = String::new(); while b[*i] != '"' { if b[*i] == '\\' { *i += 1; if b[*i] == 'u' { let h: String = b[*i + 1..*i + 5].iter().collect(); s.push(char::from_u32(u32::from_str_radix(&h, 16).unwrap_or(63)).unwrap_or('?')); *i += 5; continue; } } s.push(b[*i]); *i += 1; } *i += 1; J::Str(s) }
            c if c == '-' || c.is_ascii_digit() => { let a = *i; while *i < b.len() && matches!(b[*i], '-' | '+' | '.' | 'e' | 'E' | '0'..='9') { *i += 1; } J::Num(b[a..*i].iter().collect::<String>().parse().unwrap_or(0.0)) }
            c => { while *i < b.len() && b[*i].is_alphabetic() { *i += 1; } if c == 't' { J::Num(1.0) } else { J::Null } }
        }
    }
    pub fn get(&self, k: &str) -> &J { if let J::Obj(o) = self { for (n, v) in o { if n == k { return v; } } } &J::Null }
    pub fn n(&self, d: f32) -> f32 { if let J::Num(x) = self { *x } else { d } }
    pub fn a(&self) -> &[J] { if let J::Arr(a) = self { a } else { &[] } }
    pub fn s(&self) -> &str { if let J::Str(s) = self { s } else { "" } }
    pub fn o(&self) -> &[(String, J)] { if let J::Obj(o) = self { o } else { &[] } }
    pub fn v(&self) -> Vec<f32> { self.a().iter().map(|x| x.n(0.0)).collect() }
    fn v3(&self, d: f32) -> [f32; 3] { let v = self.v(); if v.len() == 3 { [v[0], v[1], v[2]] } else { [d; 3] } }
}

// ---------------------------------------------------------------- the data
pub struct Sprite { pub bx: [f32; 4], pub fps: f32, pub frames: Vec<[f32; 4]> }
/// One row of leaves that move in the breeze: where it starts, and for each pixel how far it goes, two parts of a wave.
struct Leaves { y: usize, x: usize, d: Vec<[f32; 2]> }
/// paint is RGBA, not premultiplied. light is RGB. mask is RGB and 1672 x 941: R the far city, G the near houses and the street, B the car.
pub struct Sheet { leaves: Vec<Leaves>, areas: Vec<[usize; 4]>, pub w: usize, pub h: usize, pub paint: Vec<u8>, pub light: Vec<u8>, pub mask: Vec<u8>, pub sprites: Vec<Sprite>, names: HashMap<String, usize> }
#[derive(Clone, Copy, PartialEq, Debug)] pub enum Mode { Paint, Light, Lift, Smoke, Vapor }
struct Part { s: usize, l: u8, m: Mode, k: Vec<[f32; 6]>, sm: bool, fl: bool, fps: f32, off: f32, hz: f32, clip: Option<[f32; 4]>, wet: bool, mir: Option<f32>, bob: Option<[f32; 2]>, pulse: Option<[f32; 2]>, flick: Option<[f32; 2]>, blink: Option<[f32; 2]>, c: [f32; 3], still: Option<usize>, fixed: bool, sun: bool, z: f32, yaw: Vec<[f32; 2]>, wide: Vec<[f32; 2]>, dz: Option<[f32; 4]> }
struct Switch { rect: [f32; 4], f: f32, set: Vec<(String, f32)>, k: Vec<[f32; 2]> }
struct Variant { len: f32, parts: Vec<Part>, swap: Vec<Switch>, breeze: Vec<[f32; 2]>, snow: Vec<[f32; 2]>, lights: Vec<[f32; 2]> }
/// Short sparks on the water, below the sun or the moon. With x they lie anywhere between the two, as on fresh snow.
struct Glints { n: f32, x: Option<[f32; 2]>, y: [f32; 2], life: f32, s: usize }
/// What never stops: the exhaust of the idling car, the smoke of a chimney. The hour says how much of it there is, and its color.
struct Always { id: String, s: usize, back: bool, at: Vec<[f32; 2]>, n: usize, step: f32, life: f32, peak: f32, a: f32, w: f32, h: f32, lift: f32, wind: f32, r: f32, grow: f32, l: u8, z: f32 }
struct Snow { max: f32, size: [f32; 2], speed: [f32; 2], alpha: f32, gust: f32, s: usize }
struct Event { id: String, name: String, lane: usize, hours: Vec<[f32; 2]>, w: f32, need: Vec<(String, f32, f32)>, cool: f32, vary: Option<[f32; 2]>, vars: Vec<Variant> }
struct Rain { max: f32, len: [f32; 2], speed: [f32; 2], slant: f32, alpha: [f32; 2], width: f32, splash: f32, ground: [f32; 2], drop: usize, ring: usize }
/// How the hour lights the things that move.
#[derive(Clone)] pub struct Look { pub shade: [f32; 3], pub lit: [f32; 3], pub haze: [f32; 3], pub drop: [f32; 3], pub glow: f32, pub mono: f32, pub wet: f32, pub rain: f32, pub fog: f32, pub sun: f32, pub street: f32, pub glint: f32, pub gx: f32, pub n: Vec<(String, f32)>, pub snow: f32, pub spark: [f32; 3], pub lights: f32, pub ice: [f32; 3], pub icek: [f32; 3], pub lamp: [f32; 3], pub air: [f32; 3], pub amb: Vec<(String, Air)> }
/// Smoke or vapor at an hour: how much, how big, its color once it has spread and its color at the start.
#[derive(Clone, Copy)] pub struct Air { pub a: f32, pub k: f32, pub c: [f32; 3], pub c0: [f32; 3] }
pub struct Live { events: Vec<Event>, lanes: Vec<[f32; 2]>, looks: Vec<Look>, rain: Option<Rain>, glints: Option<Glints>, mirror: Option<[f32; 4]>, always: Vec<Always>, snow: Option<Snow> }

fn two(j: &J) -> Option<[f32; 2]> { let v = j.v(); if v.len() == 2 { Some([v[0], v[1]]) } else { None } }
impl Sheet {
    /// sway: RGB, 1672 x 941. R how much a leaf moves, G and B when. It is read once and not kept.
    pub fn new(live: &J, paint: Vec<u8>, light: Vec<u8>, mask: Vec<u8>, sway: &[u8]) -> Sheet {
        let (mut leaves, mut areas) = (vec![], vec![]); if sway.len() == W * H * 3 {
            for y in 0..H { let mut x = 0; while x < W { if sway[(y * W + x) * 3] < 3 { x += 1; continue; } let x0 = x; let mut d = vec![]; while x < W && sway[(y * W + x) * 3] >= 3 { let p = &sway[(y * W + x) * 3..]; let w = p[0] as f32 / 255.0; d.push([w * (p[1] as f32 / 127.5 - 1.0), w * (p[2] as f32 / 127.5 - 1.0)]); x += 1; } leaves.push(Leaves { y, x: x0, d }); } }
            for b in (0..H).step_by(32) { for side in [0, W / 2] { let (mut a, mut c) = (W, 0); for l in leaves.iter().filter(|l: &&Leaves| l.y / 32 == b / 32 && (l.x >= W / 2) == (side > 0)) { a = a.min(l.x); c = c.max(l.x + l.d.len()); } if a < c { areas.push([a, b, c - a, 32.min(H - b)]); } } }
        }
        let s = live.get("sheet"); let (mut sprites, mut names) = (vec![], HashMap::new());
        for (n, q) in s.get("sprites").o() { names.insert(n.clone(), sprites.len()); let b = q.get("box").v(); sprites.push(Sprite { bx: [b[0], b[1], b[2], b[3]], fps: q.get("fps").n(0.0), frames: q.get("frames").a().iter().map(|f| { let f = f.v(); [f[0], f[1], f[2], f[3]] }).collect() }); }
        Sheet { w: s.get("w").n(0.0) as usize, h: s.get("h").n(0.0) as usize, paint, light, mask, sprites, names, leaves, areas }
    }
}
impl Live {
    fn looks(j: &J) -> Vec<Look> {
        j.get("look").a().iter().map(|l| Look { shade: l.get("shade").v3(0.0), lit: l.get("lit").v3(1.0), haze: l.get("haze").v3(1.0), drop: l.get("drop").v3(1.0), glow: l.get("glow").n(1.0), mono: l.get("mono").n(0.0), wet: l.get("wet").n(0.0), rain: l.get("rain").n(0.0), fog: l.get("fog").n(0.0), sun: l.get("sun").n(0.0), street: l.get("street").n(1.0), glint: l.get("glint").n(0.0), gx: l.get("gx").n(0.0), n: l.get("n").o().iter().map(|(k, v)| (k.clone(), v.n(0.0))).collect(), snow: l.get("snow").n(0.0), spark: if l.get("spark").a().is_empty() { l.get("drop").v3(1.0) } else { l.get("spark").v3(1.0) }, lights: l.get("aur").n(0.0), ice: l.get("ice").get("c").v3(0.0), icek: l.get("ice").get("k").v3(0.0), lamp: l.get("plate").get("lamp").v3(1.0), air: l.get("plate").get("air").v3(0.0), amb: l.get("amb").o().iter().map(|(k, v)| (k.clone(), Air { a: v.get("a").n(0.0), k: v.get("k").n(1.0), c: v.get("c").v3(1.0), c0: v.get("c0").v3(1.0) })).collect() }).collect()
    }
    /// Only the looks through the day, for the plate on a picture that is not played on.
    pub fn looks_only(j: &J) -> Live {
        Live { events: vec![], lanes: vec![], looks: Live::looks(j), rain: None, glints: None, mirror: None, always: vec![], snow: None }
    }
    pub fn new(j: &J, sheet: &Sheet) -> Live {
        let lanes = j.get("lanes").o(); let id = |s: &str| sheet.names[s];
        let part = |p: &J| { let sn = p.get("s").s(); let c = p.get("clip").v(); Part { s: id(sn), l: p.get("l").n(2.0) as u8, m: match p.get("m").s() { "a" => Mode::Light, "m" => Mode::Lift, "s" => Mode::Smoke, "v" => Mode::Vapor, _ => Mode::Paint },
            k: p.get("k").a().iter().map(|q| { let q = q.v(); let d = [0.0, 0.0, 0.0, 1.0, 1.0, 0.0]; std::array::from_fn(|i| q.get(i).copied().unwrap_or(d[i])) }).collect(), sm: p.get("sm").n(0.0) > 0.0, fl: p.get("fl").n(0.0) > 0.0, fps: p.get("fps").n(sheet.sprites[id(sn)].fps), off: p.get("off").n(0.0), hz: p.get("hz").n(0.0),
            clip: if c.len() == 4 { Some([c[0], c[1], c[2], c[3]]) } else { None }, wet: p.get("wet").n(0.0) > 0.0, mir: if let J::Num(y) = p.get("mir") { Some(*y) } else { None }, bob: two(p.get("bob")), pulse: two(p.get("pulse")), flick: two(p.get("flick")), blink: two(p.get("blink")), c: p.get("c").v3(1.0), still: if let J::Num(y) = p.get("still") { Some(*y as usize) } else { None }, fixed: sn == "SKYFLASH" || c.len() == 4 || p.get("rail").n(0.0) > 0.0, sun: p.get("sun").n(0.0) > 0.0, z: p.get("z").n(0.0), yaw: p.get("yaw").a().iter().map(|q| two(q).unwrap()).collect(), wide: p.get("wide").a().iter().map(|q| two(q).unwrap()).collect(), dz: { let v = p.get("dz").v(); if v.len() == 4 { Some([v[0], v[1], v[2], v[3]]) } else { None } } } };
        let events = j.get("events").a().iter().map(|e| Event { id: e.get("id").s().into(), name: e.get("name").s().into(), lane: lanes.iter().position(|l| l.0 == e.get("lane").s()).unwrap(), hours: e.get("hours").a().iter().map(|h| two(h).unwrap()).collect(), w: e.get("w").n(1.0), need: e.get("need").o().iter().map(|(k, v)| { let q = two(v).unwrap(); (k.clone(), q[0], q[1]) }).collect(), cool: e.get("cool").n(0.0), vary: two(e.get("vary").get("y")),
            vars: e.get("vars").a().iter().map(|v| Variant { len: v.get("len").n(1.0), parts: v.get("parts").a().iter().map(|p| part(p)).collect(), swap: v.get("swap").a().iter().map(|s| { let r = s.get("rect").v(); Switch { rect: [r[0], r[1], r[2], r[3]], f: s.get("f").n(10.0), set: s.get("set").o().iter().map(|(k, v)| (k.clone(), v.n(0.0))).collect(), k: s.get("k").a().iter().map(|q| two(q).unwrap()).collect() } }).collect(), breeze: v.get("warp").get("k").a().iter().map(|q| two(q).unwrap()).collect(), snow: v.get("snow").get("k").a().iter().map(|q| two(q).unwrap()).collect(), lights: v.get("aur").get("k").a().iter().map(|q| two(q).unwrap()).collect() }).collect() }).collect();
        let looks = Live::looks(j);
        let r = j.get("rain"); let rain = if let J::Obj(_) = r { let t = |k: &str| two(r.get(k)).unwrap(); Some(Rain { max: r.get("max").n(0.0), len: t("len"), speed: t("speed"), slant: r.get("slant").n(0.0), alpha: t("alpha"), width: r.get("width").n(1.0), splash: r.get("splash").n(0.0), ground: t("ground"), drop: id("DROP"), ring: id("SPLASH") }) } else { None };
        let g = j.get("glints"); let glints = if let J::Obj(_) = g { { let x = two(g.get("x")); Some(Glints { n: g.get("n").n(0.0), y: two(g.get("y")).unwrap(), life: g.get("life").n(1.0), s: id(if x.is_some() { "SPARK" } else { "GLINT" }), x }) } } else { None }; let q = j.get("mirror").v();
        let always = j.get("always").a().iter().map(|e| { let n = |k: &str, d: f32| e.get(k).n(d); Always { id: e.get("id").s().into(), s: id(e.get("s").s()), back: e.get("kind").s() == "back", at: e.get("at").a().iter().map(|q| two(q).unwrap()).collect(), n: n("n", 0.0) as usize, step: n("step", 0.0), life: n("life", 1.0), peak: n("peak", 0.2), a: n("a", 1.0), w: n("w", 1.0), h: n("h", 1.0), lift: n("lift", 0.0), wind: n("wind", 0.0), r: n("r", 0.0), grow: n("grow", 0.0), l: n("l", 2.0) as u8, z: n("z", 0.0) } }).collect();
        let w = j.get("snow"); let snow = if let J::Obj(_) = w { Some(Snow { max: w.get("max").n(0.0), size: two(w.get("size")).unwrap(), speed: two(w.get("speed")).unwrap(), alpha: w.get("alpha").n(1.0), gust: w.get("gust").n(0.0), s: id("FLAKE") }) } else { None };
        Live { events, lanes: lanes.iter().map(|l| two(&l.1).unwrap()).collect(), looks, rain, glints, mirror: if q.len() == 4 { Some([q[0], q[1], q[2], q[3]]) } else { None }, always, snow }
    }
    pub fn look(&self, u: f32) -> Look {
        let i = u.floor(); let t = u - i; let n = self.looks.len() as f32; let (a, b) = (&self.looks[i.rem_euclid(n) as usize], &self.looks[(i + 1.0).rem_euclid(n) as usize]); let m = |x: f32, y: f32| x + (y - x) * t; let v = |x: [f32; 3], y: [f32; 3]| [m(x[0], y[0]), m(x[1], y[1]), m(x[2], y[2])];
        Look { shade: v(a.shade, b.shade), lit: v(a.lit, b.lit), haze: v(a.haze, b.haze), drop: v(a.drop, b.drop), glow: m(a.glow, b.glow), mono: m(a.mono, b.mono), wet: m(a.wet, b.wet), rain: m(a.rain, b.rain), fog: m(a.fog, b.fog), sun: m(a.sun, b.sun), street: m(a.street, b.street), glint: m(a.glint, b.glint), gx: m(a.gx, b.gx), n: a.n.iter().zip(&b.n).map(|(x, y)| (x.0.clone(), m(x.1, y.1))).collect(), snow: m(a.snow, b.snow), spark: v(a.spark, b.spark), lights: m(a.lights, b.lights), ice: v(a.ice, b.ice), icek: v(a.icek, b.icek), lamp: v(a.lamp, b.lamp), air: v(a.air, b.air), amb: a.amb.iter().zip(&b.amb).map(|(x, y)| (x.0.clone(), Air { a: m(x.1.a, y.1.a), k: m(x.1.k, y.1.k), c: v(x.1.c, y.1.c), c0: v(x.1.c0, y.1.c0) })).collect() }
    }
}

// ---------------------------------------------------------------- the director: what plays, when, and where each thing is
#[derive(Clone, Debug)] pub struct Draw { pub s: usize, pub f: usize, pub l: u8, pub m: Mode, pub x: f32, pub y: f32, pub sx: f32, pub sy: f32, pub a: f32, pub r: f32, pub fl: bool, pub hz: f32, pub c: [f32; 3], pub clip: Option<[f32; 4]>, pub w: u8, pub z: f32 }
/// A part of the picture to show with other numbers. Draw it once with draw_part and keep it under its key until u changes.
#[derive(Clone, Debug)] pub struct Swap { pub key: (usize, usize, usize), pub rect: [f32; 4], pub f: f32, pub set: Vec<(String, f32)>, pub a: f32 }
/// breeze: how far the leaves move now, in pixels. flare: 0 calm northern lights, 1 a storm. t: the clock of the director.
#[derive(Default)] pub struct Frame { pub draws: Vec<Draw>, pub swaps: Vec<Swap>, pub now: Vec<String>, pub breeze: f32, pub flare: f32, pub t: f64 }
/// The numbers of a moment with a lamp or a sign switched. names: "numbers" in stages.json. A name with + in front adds to the number it has.
pub fn switch(names: &[String], f: &mut [f32], set: &[(String, f32)]) { for (n, v) in set { let plus = n.starts_with('+'); if let Some(i) = names.iter().position(|x| x == n.trim_start_matches('+')) { f[i] = if plus { (f[i] + v).max(0.0).min(1.05) } else { *v }; } } }
struct Cur { e: usize, v: usize, t: f32, sp: f32, dy: f32, fade: f32, off: f32, forced: bool }
struct Lane { cur: Option<Cur>, wait: f32, gone: Vec<usize> }
pub struct Director { t: f64, wind: f64, lanes: Vec<Lane>, last: Vec<f64>, lastv: Vec<usize>, seed: u64 }
fn hash(n: f32) -> f32 { let x = ((n as f64 * 127.1 + 311.7).sin() * 43758.5453).fract(); (if x < 0.0 { x + 1.0 } else { x }) as f32 }
/// The ease the launcher gives its exhaust: cubic-bezier(0, 0, .58, 1)
fn ease(u: f32) -> f32 { let mut s = u; for _ in 0..4 { let x = 1.74 * (1.0 - s) * s * s + s * s * s; let d = 3.48 * s - 5.22 * s * s + 3.0 * s * s; s -= (x - u) / d.max(0.05); } let s = s.clamp(0.0, 1.0); 3.0 * (1.0 - s) * s * s + s * s * s }
/// 0 the sky, 1 in front of what is far, 4 behind the poles by the road, 2 the street, 3 in front of all
fn depth(l: u8) -> u8 { match l { 0 => 0, 1 => 1, 4 => 2, 2 => 3, _ => 4 } }
fn inside(h: &[[f32; 2]], u: f32, pad: f32) -> bool { h.iter().any(|q| u >= q[0] - pad && u <= q[1] + pad) }
fn key(k: &[[f32; 6]], t: f32, sm: bool) -> Option<[f32; 5]> {
    let n = k.len(); if t < k[0][0] || t > k[n - 1][0] { return None; } let mut i = 0; while i + 2 < n && t > k[i + 1][0] { i += 1; }
    let p = |j: isize| &k[j.clamp(0, n as isize - 1) as usize]; let i = i as isize; let (a, b) = (p(i)[0], p(i + 1)[0]); let s = if b > a { (t - a) / (b - a) } else { 0.0 };
    Some(std::array::from_fn(|j| { let j = j + 1; let (p1, p2) = (p(i)[j], p(i + 1)[j]); if sm && j != 4 { let (p0, p3) = (p(i - 1)[j], p(i + 2)[j]); 0.5 * (2.0 * p1 + (p2 - p0) * s + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * s * s + (3.0 * p1 - p0 - 3.0 * p2 + p3) * s * s * s) } else { p1 + (p2 - p1) * s } }))
}
fn curve(k: &[[f32; 2]], t: f32) -> f32 { if t <= k[0][0] { return k[0][1]; } for i in 1..k.len() { if t <= k[i][0] { let (a, c) = (k[i - 1], k[i]); return a[1] + (c[1] - a[1]) * if c[0] > a[0] { (t - a[0]) / (c[0] - a[0]) } else { 1.0 }; } } k[k.len() - 1][1] }
impl Director {
    /// seed: anything that differs from start to start, such as the clock
    pub fn new(live: &Live, seed: u64) -> Director { let mut d = Director { t: 0.0, wind: 0.0, lanes: vec![], last: vec![-1e9; live.events.len()], lastv: vec![9999; live.events.len()], seed: seed | 1 }; for g in &live.lanes { let w = d.rnd() * g[0] * 0.8; d.lanes.push(Lane { cur: None, wait: w, gone: vec![] }); } d }
    fn rnd(&mut self) -> f32 { self.seed ^= self.seed << 13; self.seed ^= self.seed >> 7; self.seed ^= self.seed << 17; (self.seed >> 40) as f32 / 16777216.0 }
    fn ok(e: &Event, u: f32, l: &Look) -> bool { inside(&e.hours, u, 0.0) && e.need.iter().all(|(k, a, b)| l.n.iter().any(|(n, x)| n == k && x >= a && x <= b)) }
    fn choose(&mut self, live: &Live, lane: usize, u: f32, look: &Look) -> Option<usize> {
        let q: Vec<usize> = (0..live.events.len()).filter(|&i| { let e = &live.events[i]; e.lane == lane && Director::ok(e, u, look) && self.t - self.last[i] >= e.cool as f64 }).collect(); if q.is_empty() { return None; }
        // the last few do not come again while something else fits
        let g = &self.lanes[lane].gone; let keep = g.len().min((q.len() as f32 * 0.6) as usize); let old = &g[g.len() - keep..]; let p: Vec<usize> = q.iter().copied().filter(|i| !old.contains(i)).collect(); let a = if p.is_empty() { q } else { p };
        let mut r = self.rnd() * a.iter().map(|&i| live.events[i].w).sum::<f32>(); for &i in &a { r -= live.events[i].w; if r <= 0.0 { return Some(i); } } a.last().copied()
    }
    fn start(&mut self, live: &Live, e: usize) {
        let ev = &live.events[e]; let n = ev.vars.len(); let mut v = (self.rnd() * n as f32) as usize % n; if n > 1 && v == self.lastv[e] { v = (v + 1) % n; } self.lastv[e] = v;
        let dy = if let Some(y) = ev.vary { y[0] + self.rnd() * (y[1] - y[0]) } else { 0.0 }; let (sp, off) = (0.92 + self.rnd() * 0.18, self.rnd() * 9.0); self.last[e] = self.t; let l = &mut self.lanes[ev.lane]; l.cur = Some(Cur { e, v, t: 0.0, sp, dy, fade: 1.0, off, forced: false }); l.gone.push(e); if l.gone.len() > 12 { l.gone.remove(0); }
    }
    /// Starts one scene now, whatever the hour. For trying things out. v: which of its versions.
    pub fn play(&mut self, live: &Live, id: &str, v: usize) -> bool { let Some(e) = live.events.iter().position(|e| e.id == id) else { return false }; let v = v % live.events[e].vars.len(); self.last[e] = self.t; self.lastv[e] = v; self.lanes[live.events[e].lane].cur = Some(Cur { e, v, t: 0.0, sp: 1.0, dy: 0.0, fade: 1.0, off: 1.0, forced: true }); true }
    /// Lets nothing new begin for so many seconds.
    pub fn rest(&mut self, seconds: f32) { for l in &mut self.lanes { l.wait = seconds; } }
    /// dt in seconds, u the place in the day, 0 to 16. Call it about 30 times a second, and not at all while the window is hidden or the game runs.
    pub fn step(&mut self, live: &Live, sheet: &Sheet, dt: f32, u: f32, look: &Look) -> Frame {
        let dt = dt.min(0.1); self.t += dt as f64; let mut f = Frame::default(); let mut snow = look.snow;
        for lane in 0..self.lanes.len() {
            let g = live.lanes[lane]; if self.lanes[lane].cur.is_none() { self.lanes[lane].wait -= dt; if self.lanes[lane].wait <= 0.0 { match self.choose(live, lane, u, look) { Some(e) => self.start(live, e), None => self.lanes[lane].wait = 1.5 } } }
            let Some(mut c) = self.lanes[lane].cur.take() else { continue }; let e = &live.events[c.e]; c.t += dt * c.sp;
            // the slider has moved on: what no longer fits fades away
            if !c.forced && !Director::ok(e, u, look) && ![u, u + 16.0, u - 16.0].iter().any(|&x| inside(&e.hours, x, 0.35)) { c.fade -= dt / 0.8; }
            if c.t > e.vars[c.v].len || c.fade <= 0.0 { let r = self.rnd(); self.lanes[lane].wait = g[0] + r * (g[1] - g[0]); continue; }
            f.now.push(e.id.clone()); if !e.vars[c.v].lights.is_empty() { f.flare = f.flare.max(curve(&e.vars[c.v].lights, c.t) * c.fade.max(0.0)); } if !e.vars[c.v].snow.is_empty() { snow += curve(&e.vars[c.v].snow, c.t) * c.fade.max(0.0); } if !e.vars[c.v].breeze.is_empty() { f.breeze = f.breeze.max(curve(&e.vars[c.v].breeze, c.t) * c.fade.max(0.0)); } for p in &e.vars[c.v].parts { self.part(p, &c, live, sheet, look, &mut f.draws); }
            for (i, w) in e.vars[c.v].swap.iter().enumerate() { f.swaps.push(Swap { key: (c.e, c.v, i), rect: w.rect, f: w.f, set: w.set.clone(), a: curve(&w.k, c.t) * c.fade.max(0.0) }); }
            self.lanes[lane].cur = Some(c);
        }
        self.wind += dt as f64 * (10.0 + f.breeze * live.snow.as_ref().map_or(0.0, |s| s.gust)) as f64; if let Some(s) = &live.snow { self.snowfall(s, snow, look, &mut f.draws); } self.always(live, look, &mut f.draws);
        if let Some(r) = &live.rain { self.rain(r, look, &mut f.draws); } if let Some(g) = &live.glints { self.glints(g, look, &mut f.draws); } f.t = self.t;
        // what is nearer is drawn later
        f.draws.sort_by(|a, b| depth(a.l).cmp(&depth(b.l)).then(a.z.total_cmp(&b.z))); f
    }
    fn always(&self, live: &Live, look: &Look, out: &mut Vec<Draw>) {
        for e in &live.always { let Some((_, a)) = look.amb.iter().find(|x| x.0 == e.id) else { continue }; if a.a < 0.01 { continue; }
            for (i, p) in e.at.iter().enumerate() { for j in 0..e.n {
                let (fi, fj) = (i as f32, j as f32); let t = (self.t + 60.0 - (fi * e.step * 0.49 + fj * e.life / e.n as f32) as f64) / e.life as f64; let cy = t.floor(); let u = (t - cy) as f32; let cy = cy as f32; let (r1, r2) = (hash(fi * 7.0 + fj + cy * 1.37), hash(fi * 5.0 + fj * 3.0 + cy * 2.11 + 0.5)); let q = ease(u);
                let al = if u < e.peak { u / e.peak } else { 1.0 - (u - e.peak) / (1.0 - e.peak) } * a.a * e.a; if al < 0.004 { continue; }
                // out of the pipes and towards us, or up a chimney and away with the wind
                let (x, y, r) = if e.back { (14.0 * (r1 * 2.0 - 1.0) * q + 4.0 * (u * 7.0 + r1 * 6.0).sin() * u, 20.0 * (0.8 + 0.4 * r2) * q - (12.0 + e.lift * a.k) * u * u, 20.7 * (0.5 + 2.8 * q)) } else { (e.wind * u * u + (6.0 + 14.0 * u) * (u * 5.0 + r1 * 6.0).sin() * u, -e.lift * u, e.r * (0.5 + e.grow * q)) };
                let r = r * a.k / 32.0; let g = (q * 1.4).min(1.0);
                out.push(Draw { s: e.s, f: (i * 3 + j) % 4, l: e.l, m: Mode::Vapor, x: p[0] + x, y: p[1] + y, sx: r * e.w, sy: r * e.h, a: al, r: (r1 - 0.5) * 1.6 + (r2 - 0.5) * 1.2 * u, fl: false, hz: 0.0, c: std::array::from_fn(|k| a.c0[k] + (a.c[k] - a.c0[k]) * g), clip: None, w: 0, z: e.z });
            } } }
    }
    /// Near flakes are bigger and faster. Far ones fall behind the car.
    fn snowfall(&self, s: &Snow, k: f32, look: &Look, out: &mut Vec<Draw>) {
        if k < 0.02 { return; }
        for i in 0..(s.max * k.min(1.6)).round() as usize { let i = i as f32; let h = hash(i); let d = h * h; let z = self.t * (s.speed[0] + d * (s.speed[1] - s.speed[0])) as f64 + hash(i + 0.5) as f64 * 4000.0; let c = (z / 1000.0).floor(); let y = (z - c * 1000.0) as f32 - 30.0; let w = 0.4 + hash(i + 0.3) * 1.1; let q = s.size[0] + d * (s.size[1] - s.size[0]);
            let x = (hash(i * 3.7 + c as f32 * 1.31) * 1800.0) as f64 + self.wind * (0.5 + d * 1.6) as f64 + ((self.t * w as f64 + i as f64).sin() as f32 * (8.0 + 14.0 * d)) as f64;
            out.push(Draw { s: s.s, f: 0, l: if d > 0.30 { 3 } else if d > 0.08 { 2 } else { 1 }, m: Mode::Vapor, x: x.rem_euclid(1800.0) as f32 - 60.0, y, sx: q, sy: q, a: s.alpha * (0.55 + 0.45 * hash(i + 0.75)), r: 0.0, fl: false, hz: 0.0, c: look.drop, clip: None, w: 0, z: if d > 0.30 { 40.0 } else { -60.0 } }); }
    }
    fn glints(&self, g: &Glints, look: &Look, out: &mut Vec<Draw>) {
        if look.glint <= 0.02 { return; } let k = look.glint.min(1.0);
        for i in 0..(g.n * k).round() as usize { let i = i as f32; let z = self.t / g.life as f64 / (0.7 + 0.6 * hash(i)) as f64 + hash(i + 9.0) as f64 * 7.0; let c = z.floor(); let q = (z - c) as f32; let c = c as f32; let h = hash(i * 3.1 + c * 0.73);
            if let Some(b) = g.x { let s = 0.5 + 0.9 * h; out.push(Draw { s: g.s, f: 0, l: 2, m: Mode::Light, x: b[0] + (b[1] - b[0]) * hash(i * 7.7 + c * 1.9), y: g.y[0] + (g.y[1] - g.y[0]) * h, sx: s, sy: s, a: (q * std::f32::consts::PI).sin().powi(2) * 0.9 * k, r: 0.0, fl: false, hz: 0.0, c: look.spark, clip: None, w: 0, z: -70.0 }); continue; }
            let h = h * h;
            let s = 0.45 + h; let w = 26.0 + 150.0 * h; let x = hash(i * 7.7 + c * 1.9) + hash(i * 4.3 + c * 2.7) - 1.0;
            out.push(Draw { s: g.s, f: 0, l: 1, m: Mode::Light, x: look.gx + x * w * 1.7, y: g.y[0] + (g.y[1] - g.y[0]) * h, sx: s, sy: s * 0.8, a: (q * std::f32::consts::PI).sin() * 0.85 * k, r: 0.0, fl: false, hz: 0.0, c: look.drop, clip: None, w: 0, z: 0.0 }); }
    }
    fn part(&self, p: &Part, c: &Cur, live: &Live, sheet: &Sheet, look: &Look, out: &mut Vec<Draw>) {
        let Some([x, mut y, sc, mut al, r]) = key(&p.k, c.t, p.sm) else { return }; let n = sheet.sprites[p.s].frames.len(); let t = self.t as f32; let tau = std::f32::consts::TAU; if !p.fixed { y += c.dy; }
        if let Some(b) = p.bob { y += (t * tau / b[0] + c.off).sin() * b[1]; } if let Some(b) = p.pulse { al *= 1.0 - b[1] * (0.5 + 0.5 * (t * tau / b[0]).sin()); }
        if let Some(b) = p.flick { let k = t * b[0]; let i = k.floor(); let q = k - i; let q = q * q * (3.0 - 2.0 * q); al *= 1.0 - b[1] * (hash(i) * (1.0 - q) + hash(i + 1.0) * q); } if let Some(b) = p.blink { if (t * b[0]).floor().rem_euclid(2.0) != b[1] { return; } }
        if p.sun { al *= look.sun; } al *= c.fade.max(0.0); if al <= 0.004 { return; } let f = p.still.unwrap_or(((c.t - p.k[0][0]) * p.fps + p.off).floor().rem_euclid(n as f32) as usize);
        // far away is paler, and a thing that turns shows two of its pictures at once for a moment
        let hz = if let Some(d) = p.dz { d[1] + (d[3] - d[1]) * ((sc - d[0]) / (d[2] - d[0])).clamp(0.0, 1.0) } else { p.hz }; let (mut f, mut turn) = (f, 0.0); if !p.yaw.is_empty() { let w = curve(&p.yaw, c.t); f = w.floor().rem_euclid(n as f32) as usize; turn = ss(0.2, 0.8, w - w.floor()); }
        // a flat thing on the side of what turns: it narrows, and is gone once it faces away
        let wide = if p.wide.is_empty() { 1.0 } else { curve(&p.wide, c.t) }; if wide < 0.02 { return; }
        let d = Draw { s: p.s, f, l: p.l, m: p.m, x, y, sx: sc * wide, sy: sc, a: al, r, fl: p.fl, hz, c: p.c, clip: p.clip, w: 0, z: p.z }; out.push(d.clone()); if turn > 0.02 { out.push(Draw { f: (f + 1) % n, a: al * turn, ..d.clone() }); }
        if let Some(m) = p.mir { out.push(Draw { sy: -sc, y: 2.0 * m - y, a: al * 0.30, clip: Some([0.0, m, 1672.0, 30.0]), w: 1, z: -90.0, ..d.clone() }); }
        // near the car the road shows the car, not what walks behind it
        let mut wet = look.wet; if let (Some(m), 2) = (live.mirror, p.l) { wet *= ((m[1] - x) / (m[1] - m[0])).max((x - m[2]) / (m[3] - m[2])).max(0.0).min(1.0); }
        if p.wet && wet > 0.05 { out.push(Draw { sy: -sc, y: y + 10.0, a: al * wet * 0.55, clip: Some([0.0, y + 17.0, 1672.0, 150.0]), w: 2, z: -80.0, ..d }); }
    }
    fn rain(&self, r: &Rain, look: &Look, out: &mut Vec<Draw>) {
        let t = self.t; let k = look.rain.min(1.0); let sp = |a: [f32; 2], h: f32| a[0] + h * (a[1] - a[0]);
        for i in 0..(r.max * k).round() as usize { let i = i as f32; let z = t * sp(r.speed, hash(i)) as f64 + hash(i + 0.5) as f64 * 4000.0; let c = (z / 1320.0).floor(); let y = (z - c * 1320.0) as f32 - 160.0; let l = sp(r.len, hash(i + 0.25)); let x = hash(i * 3.7 + c as f32 * 1.31) * 1900.0 - 40.0;
            out.push(Draw { s: r.drop, f: 0, l: 3, m: Mode::Light, x: x + r.slant * y, y, sx: r.width, sy: l / 60.0, a: sp(r.alpha, hash(i + 0.75)), r: -r.slant.atan(), fl: false, hz: 0.0, c: look.drop, clip: None, w: 0, z: 0.0 }); }
        for i in 0..(r.splash * k).round() as usize { let i = i as f32; let z = t * 2.3 + hash(i + 90.0) as f64 * 9.0; let c = z.floor(); let q = ((z - c) / 0.62) as f32; if q >= 1.0 { continue; } let h = hash(i * 2.3 + c as f32 * 0.77); let y = sp(r.ground, h * h.powf(0.2)); let s = 0.55 + 0.9 * (y - r.ground[0]) / (r.ground[1] - r.ground[0]);
            out.push(Draw { s: r.ring, f: (q * 4.0) as usize, l: 2, m: Mode::Light, x: hash(i * 5.1 + c as f32 * 1.9) * 1672.0, y, sx: s, sy: s, a: 0.36, r: 0.0, fl: false, hz: 0.0, c: look.drop, clip: None, w: 0, z: 0.0 }); }
    }
}

// ---------------------------------------------------------------- the painter
/// Keeps the areas it touched, so that the next frame can put the base back there and nowhere else.
#[derive(Default)] pub struct Painter { dirty: Vec<[usize; 4]>, moving: bool }
fn ss(a: f32, b: f32, x: f32) -> f32 { let t = ((x - a) / (b - a)).clamp(0.0, 1.0); t * t * (3.0 - 2.0 * t) }
impl Painter {
    /// base: the still picture of the hour, RGB. out: what is on the screen, RGB, the same size.
    /// part(swap) gives the pixels of that area drawn with the other numbers: whole pixels, rect rounded down, see cells().
    /// Gives back the areas that changed since the last frame. Only these need to go to the window.
    pub fn frame(&mut self, base: &[u8], out: &mut [u8], sheet: &Sheet, look: &Look, f: &Frame, mut part: impl FnMut(&Swap) -> std::rc::Rc<Vec<u8>>) -> Vec<[usize; 4]> {
        let mut changed = std::mem::take(&mut self.dirty); for r in &changed { for y in r[1]..r[1] + r[3] { let a = (y * W + r[0]) * 3; out[a..a + r[2] * 3].copy_from_slice(&base[a..a + r[2] * 3]); } }
        // the breeze: every leaf takes its color from a little beside it. Once it is over, the leaves are put back
        if f.breeze > 0.02 {
            let t = f.t as f32; let k = f.breeze * 256.0; let (a, b) = (k * ((t * 1.9).sin() + 0.4 * (t * 3.7).sin()), k * ((t * 1.9).cos() - 0.4 * (t * 3.7).cos())); let (c, d) = (k * 0.38 * (t * 2.3 + 1.0).sin(), k * 0.38 * (t * 2.3 + 1.0).cos());
            for l in &sheet.leaves { let row = &mut out[(l.y * W + l.x) * 3..(l.y * W + l.x + l.d.len()) * 3]; let mut x = l.x as i32 * 256; let y = l.y as i32 * 256; for (o, q) in row.chunks_exact_mut(3).zip(&l.d) {
                let u = (x - (q[0] * a + q[1] * b) as i32).clamp(0, (W as i32 - 2) * 256); let v = (y - (q[0] * c + q[1] * d) as i32).clamp(0, (H as i32 - 2) * 256); x += 256; let i = ((v >> 8) as usize * W + (u >> 8) as usize) * 3; let (e, g) = ((u & 255) as u32, (v & 255) as u32);
                let (p, r) = (&base[i..i + 6], &base[i + W * 3..i + W * 3 + 6]); for j in 0..3 { let m = p[j] as u32 * (256 - e) + p[j + 3] as u32 * e; let n = r[j] as u32 * (256 - e) + r[j + 3] as u32 * e; o[j] = ((m * (256 - g) + n * g + 32768) >> 16) as u8; } } }
            self.moving = true; changed.extend(sheet.areas.iter().copied());
        } else if self.moving { for l in &sheet.leaves { let a = (l.y * W + l.x) * 3; let n = l.d.len() * 3; out[a..a + n].copy_from_slice(&base[a..a + n]); } self.moving = false; changed.extend(sheet.areas.iter().copied()); }
        for s in &f.swaps { if s.a < 0.004 { continue; } let r = cells(s.rect); let px = part(s); let mut i = 0;
            for y in 0..r[3] { let ey = (y as f32 + 0.5).min(r[3] as f32 - y as f32 - 0.5); let o = ((r[1] + y) * W + r[0]) * 3; for x in 0..r[2] { let e = ey.min(x as f32 + 0.5).min(r[2] as f32 - x as f32 - 0.5); let k = ((e / s.f).min(1.0) * s.a * 256.0) as i32; for c in 0..3 { let q = &mut out[o + x * 3 + c]; *q = (*q as i32 + ((px[i] as i32 - *q as i32) * k >> 8)) as u8; i += 1; } } } self.dirty.push(r); }
        for d in &f.draws { if let Some(r) = one(out, sheet, look, d) { self.dirty.push(r); } }
        changed.extend(self.dirty.iter().copied()); changed
    }
    /// After a new base (the slider moved, another theme): copy the whole base to out and call this.
    pub fn reset(&mut self) { self.dirty.clear(); self.moving = false; }
}
/// The plate on the car, the same small picture in every theme: 74 x 37, RGBA, not premultiplied, at 862, 674. Draw it once on the finished still picture.
/// In switch parts it is not needed, none of them reaches that far.
pub fn plate(out: &mut [u8], px: &[u8], look: &Look) {
    for y in 0..37 { for x in 0..74 { let p = &px[(y * 74 + x) * 4..][..4]; let mut c: [f32; 3] = std::array::from_fn(|j| p[j] as f32 / 255.0 * look.lamp[j] + look.air[j]); let g = c[0] * 0.3 + c[1] * 0.59 + c[2] * 0.11; let a = p[3] as f32 / 255.0;
        for j in 0..3 { c[j] += (g - c[j]) * look.mono; let q = &mut out[((674 + y) * W + 862 + x) * 3 + j]; *q = (*q as f32 * (1.0 - a) + c[j].min(1.0) * 255.0 * a + 0.5) as u8; } } }
}
pub fn cells(r: [f32; 4]) -> [usize; 4] { let (x, y) = (r[0].max(0.0) as usize, r[1].max(0.0) as usize); [x, y, ((r[0] + r[2]) as usize).min(W) - x, ((r[1] + r[3]) as usize).min(H) - y] }
#[inline(always)] fn taps(w: usize, h: usize, fr: &[f32; 4], u: f32, v: f32) -> ([usize; 4], [f32; 4]) {
    let (u, v) = (u.clamp(fr[0] + 0.5, fr[0] + fr[2] - 0.5) - 0.5, v.clamp(fr[1] + 0.5, fr[1] + fr[3] - 0.5) - 0.5); let (x, y) = (u as usize, v as usize); let (a, b) = (u - x as f32, v - y as f32); let (x1, y1) = ((x + 1).min(w - 1), (y + 1).min(h - 1));
    ([y * w + x, y * w + x1, y1 * w + x, y1 * w + x1], [(1.0 - a) * (1.0 - b), a * (1.0 - b), (1.0 - a) * b, a * b])
}
fn one(out: &mut [u8], sh: &Sheet, k: &Look, d: &Draw) -> Option<[usize; 4]> {
    let sp = &sh.sprites[d.s]; let fr = sp.frames[d.f]; let b = sp.bx; let (sx, sy) = (if d.fl { -d.sx } else { d.sx }, d.sy); let (co, si) = (d.r.cos(), d.r.sin());
    // where it falls on the picture
    let (mut x0, mut y0, mut x1, mut y1) = (1e9f32, 1e9f32, -1e9f32, -1e9f32); for (a, c) in [(b[0], b[1]), (b[2], b[1]), (b[0], b[3]), (b[2], b[3])] { let (a, c) = (a * sx, c * sy); let (x, y) = (d.x + a * co - c * si, d.y + a * si + c * co); x0 = x0.min(x); x1 = x1.max(x); y0 = y0.min(y); y1 = y1.max(y); }
    if let Some(c) = d.clip { x0 = x0.max(c[0]); y0 = y0.max(c[1]); x1 = x1.min(c[0] + c[2]); y1 = y1.min(c[1] + c[3]); }
    let (x0, y0, x1, y1) = (x0.max(0.0) as usize, y0.max(0.0) as usize, (x1.ceil().max(0.0) as usize).min(W), (y1.ceil().max(0.0) as usize).min(H)); if x0 >= x1 || y0 >= y1 { return None; }
    let (ux, uy) = (fr[2] / (b[2] - b[0]), fr[3] / (b[3] - b[1])); let hz = (d.hz + k.fog * if d.l < 2 { 0.6 } else { 0.22 }).min(0.95); let glow = k.glow; let lit = if d.l >= 2 { [k.lit[0] * k.street, k.lit[1] * k.street, k.lit[2] * k.street] } else { k.lit }; const Q: f32 = 1.0 / 255.0;
    let (ix, iy) = (1.0 / sx, 1.0 / sy); let (du, dv) = (co * ix * ux, -si * iy * uy); // one pixel to the right on the picture, on the sheet
    let tone = { let c: [f32; 3] = std::array::from_fn(|i| k.shade[i] + (lit[i] - k.shade[i]) * d.c[i]); let g = (c[0] + c[1] + c[2]) * 0.33; [g + (c[0] - g) * 0.45, g + (c[1] - g) * 0.45, g + (c[2] - g) * 0.45] };
    if matches!(d.m, Mode::Vapor | Mode::Smoke) && d.w == 0 {
        // one color, only the cover changes from pixel to pixel: whole numbers are enough, and much quicker
        let mut c = if d.m == Mode::Vapor { d.c } else { tone }; if k.mono > 0.002 { let g = c[0] * 0.3 + c[1] * 0.59 + c[2] * 0.11; let q = k.mono * (1.0 - ss(0.10, 0.35, (c[0] - c[1].max(c[2])) / c[0].max(0.02))); for j in 0..3 { c[j] += (g - c[j]) * q; } }
        let c: [i32; 3] = c.map(|x| (x.clamp(0.0, 2.0) * 65280.0) as i32); let s = (d.a.clamp(0.0, 1.0) * 256.0) as u32; let fix = |x: f32| (x * 65536.0) as i32; let (du, dv) = (fix(du), fix(dv)); let (u0, v0, u9, v9) = (fix(fr[0]), fix(fr[1]), fix(fr[0] + fr[2]), fix(fr[1] + fr[3])); let h = 32768;
        for y in y0..y1 {
            let (dx, dy) = (x0 as f32 + 0.5 - d.x, y as f32 + 0.5 - d.y); let (mut u, mut v) = (fix(((dx * co + dy * si) * ix - b[0]) * ux + fr[0]), fix(((dy * co - dx * si) * iy - b[1]) * uy + fr[1])); let row = &mut out[(y * W + x0) * 3..(y * W + x1) * 3]; let mask = &sh.mask[(y * W + x0) * 3..(y * W + x1) * 3];
            for (q, m) in row.chunks_exact_mut(3).zip(mask.chunks_exact(3)) {
                let (cu, cv) = (u, v); u += du; v += dv; if cu < u0 || cv < v0 || cu > u9 || cv > v9 { continue; }
                let (a, e) = (cu.clamp(u0 + h, u9 - h - 1) - h, cv.clamp(v0 + h, v9 - h - 1) - h); let i = ((e >> 16) as usize * sh.w + (a >> 16) as usize) * 3; let (fa, fe) = ((a >> 8 & 255) as u32, (e >> 8 & 255) as u32); let l = &sh.light; let n = i + sh.w * 3; let g = |j: usize| l.get(j).copied().unwrap_or(0) as u32;
                let t = ((g(i) * (256 - fa) + g(i + 3) * fa) * (256 - fe) + (g(n) * (256 - fa) + g(n + 3) * fa) * fe) >> 8; if t < 128 { continue; }
                let (r, g, b) = (m[0] as u32, m[1] as u32, m[2] as u32); let o = match d.l { 0 => (255 - r) * (255 - g) / 255 * (255 - b) / 255, 1 => (255 - g) * (255 - b) / 255, 2 => 255 - b, 4 => (255 - b) * (255 - r.min(g)) / 255, _ => 255 };
                let z = ((t * s >> 8) * o >> 8) as i32; if z < 96 { continue; } // z: how much of it, 0 to 65280
                for j in 0..3 { let w = q[j] as i32; q[j] = (w + (((c[j] - (w << 8)) >> 4) * (z >> 4) + 32768 >> 16)).clamp(0, 255) as u8; }
            }
        }
        return Some([x0, y0, x1 - x0, y1 - y0]);
    }
    if matches!(d.m, Mode::Light | Mode::Lift) && d.w == 0 && k.mono < 0.002 {
        // light alone, the same way: northern lights and headlights cover a lot of the picture
        let g = if d.m == Mode::Light { 1.0 + (glow - 1.0) * 0.35 } else { 1.0 }; let c: [u32; 3] = d.c.map(|x| (x * g * d.a * 256.0).clamp(0.0, 1023.0) as u32); let lift = d.m == Mode::Lift; let fix = |x: f32| (x * 65536.0) as i32; let (du, dv) = (fix(du), fix(dv)); let (u0, v0, u9, v9) = (fix(fr[0]), fix(fr[1]), fix(fr[0] + fr[2]), fix(fr[1] + fr[3])); let h = 32768; let end = sh.light.len();
        for y in y0..y1 {
            let (dx, dy) = (x0 as f32 + 0.5 - d.x, y as f32 + 0.5 - d.y); let (mut u, mut v) = (fix(((dx * co + dy * si) * ix - b[0]) * ux + fr[0]), fix(((dy * co - dx * si) * iy - b[1]) * uy + fr[1])); let row = &mut out[(y * W + x0) * 3..(y * W + x1) * 3]; let mask = &sh.mask[(y * W + x0) * 3..(y * W + x1) * 3];
            for (q, m) in row.chunks_exact_mut(3).zip(mask.chunks_exact(3)) {
                let (cu, cv) = (u, v); u += du; v += dv; if cu < u0 || cv < v0 || cu > u9 || cv > v9 { continue; }
                let (r, g, b) = (m[0] as u32, m[1] as u32, m[2] as u32); let o = match d.l { 0 => (255 - r) * (255 - g) / 255 * (255 - b) / 255, 1 => (255 - g) * (255 - b) / 255, 2 => 255 - b, 4 => (255 - b) * (255 - r.min(g)) / 255, _ => 255 }; if o == 0 { continue; } let o = o + (o >> 7);
                let (a, e) = (cu.clamp(u0 + h, u9 - h - 1) - h, cv.clamp(v0 + h, v9 - h - 1) - h); let i = ((e >> 16) as usize * sh.w + (a >> 16) as usize) * 3; let n = i + sh.w * 3; if n + 6 > end { continue; } let (p, w) = (&sh.light[i..i + 6], &sh.light[n..n + 6]); let (fa, fe) = ((a >> 8 & 255) as u32, (e >> 8 & 255) as u32);
                for j in 0..3 {
                    let t = ((p[j] as u32 * (256 - fa) + p[j + 3] as u32 * fa) * (256 - fe) + (w[j] as u32 * (256 - fa) + w[j + 3] as u32 * fa) * fe) >> 8; // 0 to 65280
                    let t = ((t * c[j]) >> 8) * o >> 8; let z = q[j] as u32; q[j] = if lift { (z + (z * (t >> 4) + 2040) / 4080).min(255) as u8 } else { (z + ((255 - z) * (t.min(65280) >> 4) + 2040) / 4080) as u8 };
                }
            }
        }
        return Some([x0, y0, x1 - x0, y1 - y0]);
    }
    for y in y0..y1 {
        let py = y as f32 + 0.5; let mut s = d.a; let mut wob = 0.0; if d.w == 2 { s *= 1.0 - ((py - d.clip.unwrap()[1]) / 140.0).clamp(0.0, 1.0); } if d.w > 0 { wob = ((py * 0.31).sin() + 0.6 * (py * 0.17 + 1.3).sin()) * if d.w == 2 { 1.1 } else { 0.55 }; }
        let (dx, dy) = (x0 as f32 + 0.5 - d.x, py - d.y); let (mut u, mut v) = (((dx * co + dy * si) * ix - b[0]) * ux + fr[0] + wob, ((dy * co - dx * si) * iy - b[1]) * uy + fr[1]);
        for x in x0..x1 {
            let (cu, cv) = (u, v); u += du; v += dv; if cu < fr[0] || cv < fr[1] || cu > fr[0] + fr[2] || cv > fr[1] + fr[3] { continue; }
            let i = y * W + x; let m = &sh.mask[i * 3..i * 3 + 3]; let o = match d.l { 0 => (255 - m[0] as u32) as f32 * Q * (255 - m[1] as u32) as f32 * Q * (255 - m[2] as u32) as f32 * Q, 1 => (255 - m[1] as u32) as f32 * Q * (255 - m[2] as u32) as f32 * Q, 2 => (255 - m[2] as u32) as f32 * Q, 4 => (255 - m[2] as u32) as f32 * Q * (255 - m[0].min(m[1]) as u32) as f32 * Q, _ => 1.0 } * s; if o < 0.004 { continue; }
            let (t, w) = taps(sh.w, sh.h, &fr, cu, cv); let mut l = [0.0f32; 3]; for j in 0..4 { let p = &sh.light[t[j] * 3..t[j] * 3 + 3]; for c in 0..3 { l[c] += p[c] as f32 * w[j]; } }
            let (mut c, mut a) = ([0.0f32; 3], 0.0);
            match d.m {
                Mode::Paint => { let mut p = [0.0f32; 4]; for j in 0..4 { let q = &sh.paint[t[j] * 4..t[j] * 4 + 4]; for c in 0..4 { p[c] += q[c] as f32 * w[j]; } } a = p[3] * Q * o; let e = glow * o * (1.0 - hz * 0.6) * Q; if a < 0.002 && (l[0] + l[1] + l[2]) * e < 0.003 { continue; }
                    for j in 0..3 { let q = k.shade[j] + (lit[j] - k.shade[j]) * p[j] * Q; c[j] = (q + (k.haze[j] - q) * hz) * a + l[j] * e; } }
                Mode::Vapor => { a = l[0] * Q * o; if a < 0.002 { continue; } for j in 0..3 { c[j] = d.c[j] * a; } }
                Mode::Smoke => { a = l[0] * Q * o; if a < 0.002 { continue; } for j in 0..3 { c[j] = tone[j] * a; } }
                _ => { let g = o * Q * if d.m == Mode::Light { 1.0 + (glow - 1.0) * 0.35 } else { 1.0 }; if (l[0] + l[1] + l[2]) * g < 0.004 { continue; } for j in 0..3 { c[j] = l[j] * d.c[j] * g; } }
            }
            if k.mono > 0.002 { let g = c[0] * 0.3 + c[1] * 0.59 + c[2] * 0.11; let q = k.mono * (1.0 - ss(0.10, 0.35, (c[0] - c[1].max(c[2])) / c[0].max(0.02))); for j in 0..3 { c[j] += (g - c[j]) * q; } }
            let q = &mut out[i * 3..i * 3 + 3]; for j in 0..3 { let z = q[j] as f32 * Q; let r = match d.m { Mode::Light => c[j].min(1.0) + z * (1.0 - c[j].min(1.0)), Mode::Lift => z + z * c[j], _ => c[j] + z * (1.0 - a) }; q[j] = (r.clamp(0.0, 1.0) * 255.0 + 0.5) as u8; }
        }
    }
    Some([x0, y0, x1 - x0, y1 - y0])
}

// ---------------------------------------------------------------- the northern lights of Mountain pass
/// Three ribbons that fold and drift, worked out on a sheet of half the size every second frame and laid over the still picture.
/// The still picture has to be drawn with the number AUR at 0 while this plays, or the painted lights would stand still behind it.
pub struct NorthernLights { pub sky: Vec<u8>, pub stale: bool, n: u32, g: Vec<f32>, t: Vec<f32>, v: Vec<f32>, dn: Vec<f32>, px: Vec<u8>, hash: Vec<f32>, tone: Vec<u8>, open: Vec<u8>, w: Vec<u16>, spans: Vec<(u16, u16, u16)>, ice: Vec<Ice> }
struct Ice { at: u32, x: i16, y: i16, open: f32, fog: f32, w: f32 }
const AW: usize = 836;
const AH: usize = 205;
const RIBBONS: [[f64; 4]; 3] = [[178.0, 0.4, 1.0, 1.0], [306.0, 2.3, 0.95, 1.13], [236.0, 4.4, 0.62, 0.87]];
impl NorthernLights {
    /// The maps of the theme, RGB, 1672 x 941: mount, mix, light, soft. And the two small blurred ones, with their width and height.
    pub fn new(mount: &[u8], mix: &[u8], light: &[u8], soft: &[u8], mount_blur: (usize, usize, &[u8]), mix_blur: (usize, usize, &[u8])) -> NorthernLights {
        let q = |m: &[u8], i: usize, c: usize| m[i * 3 + c] as f32 / 255.0; let small = |m: &(usize, usize, &[u8]), x: f32, y: f32, c: usize| { let (x, y) = ((x / W as f32 * m.0 as f32 - 0.5).clamp(0.0, m.0 as f32 - 1.001), (y / H as f32 * m.1 as f32 - 0.5).clamp(0.0, m.1 as f32 - 1.001)); let (i, j) = (x as usize, y as usize); let (a, b) = (x - i as f32, y - j as f32); let g = |i: usize, j: usize| q(m.2, j * m.0 + i, c); (g(i, j) * (1.0 - a) + g(i + 1, j) * a) * (1.0 - b) + (g(i, j + 1) * (1.0 - a) + g(i + 1, j + 1) * a) * b };
        let near = |i: usize| (1.0 - q(light, i, 1)) * (1.0 - q(light, i, 2)); let mut open = vec![0u8; W * 410]; let mut spans = vec![]; let mut ice = vec![];
        for y in 0..410 { let mut from = W; let mut to = 0; for x in 0..W { let i = y * W + x; let o = (1.0 - q(mount, i, 2)) * (1.0 - ss(0.0, 0.42, q(mix, i, 0))) * near(i); open[i] = (o * 255.0 + 0.5) as u8; if open[i] > 0 { from = from.min(x); to = x + 1; } } if from < to { spans.push((y as u16, from as u16, to as u16)); } }
        for y in 475..640 { for x in 0..W { let i = y * W + x; let o = near(i); if o < 0.01 { continue; } let d = y as f32 + 0.5 - 475.0; let s = q(soft, i, 1) - 0.5; let (mx, my) = (x as f32 + 0.5 + s * 7.0, 475.0 - d * 1.75 + s * 5.0); let c = (1.0 - small(&mount_blur, mx, my, 2)) * (1.0 - ss(0.0, 0.42, small(&mix_blur, mx, my, 0))) * (1.0 - 0.8 * q(mix, i, 0)) * o; if c < 0.01 || my > 420.0 { continue; } ice.push(Ice { at: i as u32, x: mx as i16, y: my as i16, open: c, fog: (-d / 38.0).exp(), w: 0.0 }); } }
        NorthernLights { sky: vec![0; W * H * 3], stale: true, n: 0, g: vec![0.0; AW * AH], t: vec![0.0; AW * AH], v: vec![0.0; AW * AH], dn: vec![0.0; AW * AH], px: vec![0; AW * AH * 3], hash: (0..1024).map(|i| hash(i as f32)).collect(), tone: (0..1024).map(|i| (255.0 * (1.0 - (-(i as f32) / 256.0).exp()) + 0.5) as u8).collect(), w: vec![0; W * 410], open, spans, ice }
    }
    /// The sheet of light itself, 836 x 205, RGB.
    pub fn sheet(&mut self, time: f64, up: f32) -> &[u8] {
        let (g, t, v, dn) = (&mut self.g, &mut self.t, &mut self.v, &mut self.dn); g.fill(0.0); t.fill(0.0); v.fill(0.0); dn[..AW].fill(0.0); let tau = 2.0 * std::f64::consts::PI; let h = &self.hash; let noise = |x: f64| -> f32 { let i = x.floor(); let f = (x - i) as f32; let k = f * f * (3.0 - 2.0 * f); let i = i as i64; h[(i & 1023) as usize] * (1.0 - k) + h[((i + 1) & 1023) as usize] * k };
        let n = 3600; let q = 1.3 * AW as f32 / n as f32; let u = up as f64;
        for (c, r) in RIBBONS.iter().enumerate() { let [top, ph, gain, sp] = *r; let w = time * sp * 1.4; let c = c as f64;
            for i in 0..n { let s = -0.15 + 1.3 * (i as f64 + 0.5) / n as f64; let sin = |f: f64, m: f64, p: f64| (tau * f * s + m * w + p).sin();
                let x = AW as f64 * (s + (0.050 + 0.012 * u) * sin(1.3, 0.10, ph) + 0.029 * sin(3.7, -0.19, ph * 2.1) + 0.0085 * sin(8.3, 0.36, ph * 3.7)); if x < 0.0 || x >= AW as f64 - 1.0 { continue; }
                let y = (top + 38.0 * sin(0.8, 0.075, ph * 1.7) + 20.0 * sin(2.3, -0.15, ph) + (8.0 + 8.0 * u) * sin(6.1, 0.33, ph * 2.3)) / 2.0; if y < 1.0 || y >= AH as f64 - 1.0 { continue; }
                // patches that come and go, rays that run along, and a bright place that travels
                let a = ss(0.22, 0.77, noise(s * 3.2 - w * 0.045 + ph * 9.0 + 40.0)); let r = noise(s * 110.0 + w * 0.55 + c * 40.0 + 40.0); let r2 = noise(s * 34.0 - w * 0.8 + c * 17.0 + 900.0); let b = s * 1.6 - w * 0.055 + ph; let d = (b - b.floor() - 0.5) as f32;
                let l = q * gain as f32 * (0.10 + 0.90 * a) * (0.22 + 0.95 * r * r * (0.35 + 1.1 * r2) + 0.9 * (-d * d * 42.0).exp()) * (1.0 + 0.7 * up); let (l2, l3) = (l * 0.55, l * 0.42 * (0.25 + 1.1 * r2 * r));
                let (xi, yi) = (x as usize, y as usize); let (fx, fy) = ((x - xi as f64) as f32, (y - yi as f64) as f32); let j = yi * AW + xi; for (o, f) in [(j, (1.0 - fx) * (1.0 - fy)), (j + 1, fx * (1.0 - fy)), (j + AW, (1.0 - fx) * fy), (j + AW + 1, fx * fy)] { g[o] += l * f; t[o] += l2 * f; v[o] += l3 * f; }
            } }
        // the light fades quickly below the edge, and climbs above it: green stays low, violet reaches highest. In a storm the lower edge turns pink
        for y in 1..AH { let (a, b) = dn.split_at_mut(y * AW); let up = &a[(y - 1) * AW..]; let gg = &g[(y - 1) * AW..y * AW]; for ((d, u), g) in b[..AW].iter_mut().zip(up).zip(gg) { *d = (*u + *g) * 0.62; } }
        for (m, k) in [(&mut *g, 0.93f32), (&mut *t, 0.972), (&mut *v, 0.988)] { for y in (0..AH - 1).rev() { let (a, b) = m.split_at_mut((y + 1) * AW); for (p, q) in a[y * AW..].iter_mut().zip(&b[..AW]) { *p += *q * k; } } }
        let k = up * 1.1; let tone = &self.tone; let f = |x: f32| tone[(x as usize).min(1023)];
        for (i, p) in self.px.chunks_exact_mut(3).enumerate() { let d = dn[i] * 243.0; let (a, b, c) = (g[i] * 243.0 + d, t[i] * 243.0, v[i] * 243.0); let d = d * k; p[0] = f(a * 0.26 + b * 0.07 + c * 0.34 + d); p[1] = f(a * 0.86 + b * 0.44 + c * 0.20); p[2] = f(a * 0.70 + b * 0.42 + c * 0.72 + d * 0.35); }
        &self.px
    }
    /// Every second call it works the lights out again, lays them over base into sky, and copies what changed to out. Call it just before the painter, and give the painter sky as its base.
    pub fn over(&mut self, base: &[u8], out: &mut [u8], look: &Look, f: &Frame) -> Vec<[usize; 4]> {
        let vig = |i: usize| { let (u, v) = (((i % W) as f32 + 0.5) / W as f32 - 0.56, (((i / W) as f32 + 0.5) / H as f32 - 0.5) * 0.95); 1.0 - look.icek[2] * (u * u + v * v).sqrt().min(1.0).powf(2.2) * 1.8 };
        if self.stale { self.sky.copy_from_slice(base); for (i, w) in self.w.iter_mut().enumerate() { *w = (self.open[i] as f32 / 255.0 * vig(i) * look.lights * 256.0) as u16; } for p in &mut self.ice { p.w = p.open * (1.0 - look.icek[1] * p.fog) * look.icek[0] * look.lights * vig(p.at as usize) / 5.0; } }
        self.n += 1; if !self.stale && self.n % 2 == 1 { return vec![]; } self.stale = false; self.sheet(f.t, f.flare); let px = &self.px; let mut row = vec![0u16; (AW + 1) * 3];
        for &(y, a, b) in &self.spans { let (y, a, b) = (y as usize, a as usize, b as usize); let v = ((y as f32 + 0.5) * 0.5 - 0.5).max(0.0); let y0 = v as usize; let k = ((v - y0 as f32) * 16.0) as u16; let (p, q) = (&px[y0 * AW * 3..(y0 + 1) * AW * 3], &px[(y0 + 1).min(AH - 1) * AW * 3..((y0 + 1).min(AH - 1) + 1) * AW * 3]);
            for (o, (p, q)) in row.iter_mut().zip(p.iter().zip(q)) { *o = *p as u16 * (16 - k) + *q as u16 * k; } for c in 0..3 { row[AW * 3 + c] = row[AW * 3 - 3 + c]; } // 0 to 4080
            let w = &self.w[y * W..(y + 1) * W]; let from = (y * W + a) * 3; let to = (y * W + b) * 3; let (dst, src) = (&mut self.sky[from..to], &base[from..to]);
            for ((d, s), x) in dst.chunks_exact_mut(3).zip(src.chunks_exact(3)).zip(a..b) { let w = w[x] as u32; if w == 0 { continue; } let (i, j) = if x & 1 == 1 { (x / 2, x / 2 + 1) } else { (x / 2, (x / 2).max(1) - 1) };
                for c in 0..3 { let l = (row[i * 3 + c] as u32 * 3 + row[j * 3 + c] as u32) * w >> 10; let z = s[c] as u32; d[c] = (z + ((255 - z) * l + 2040) / 4080) as u8; } }
            out[from..to].copy_from_slice(&self.sky[from..to]); }
        for p in &self.ice { let mut a = [0u32; 3]; for (dx, dy) in [(-5, -14), (-2, 0), (0, 14), (3, -7), (5, 7)] { let (x, y) = ((p.x as i32 + dx).clamp(0, W as i32 - 1), p.y as i32 + dy); if y < 0 || y > 408 { continue; } let i = (y as usize / 2 * AW + x as usize / 2) * 3; for c in 0..3 { a[c] += px[i + c] as u32; } }
            let i = p.at as usize * 3; for c in 0..3 { let z = base[i + c] as f32; let q = (z + (255.0 - z) * a[c] as f32 / 255.0 * p.w * look.ice[c] + 0.5) as u8; self.sky[i + c] = q; out[i + c] = q; } }
        vec![[0, 0, W, 410], [0, 475, W, 165]]
    }
}

// ---------------------------------------------------------------- the switch: what the launcher calls
/// Plays or rests. Rests costs nothing: no frame is drawn and nothing has to be sent to the window.
/// lights: only for Mountain pass, NorthernLights::new(...). Leave it None in the other themes.
pub struct Player { pub director: Director, painter: Painter, shown: bool, pub lights: Option<NorthernLights> }
impl Player {
    pub fn new(live: &Live, seed: u64) -> Player { Player { director: Director::new(live, seed), painter: Painter::default(), shown: false, lights: None } }
    /// Call it about 30 times a second while run is true, and not at all while it is false. Gives back the areas of out that changed.
    /// run: the window can be seen, is not minimized, and the game is not running.
    /// motion: the player's own setting. Off puts the still picture back once, then nothing more happens.
    pub fn frame(&mut self, live: &Live, sheet: &Sheet, base: &[u8], out: &mut [u8], dt: f32, u: f32, run: bool, motion: bool, part: impl FnMut(&Swap) -> std::rc::Rc<Vec<u8>>) -> Vec<[usize; 4]> {
        if !run { return vec![]; }
        if !motion { if !self.shown { return vec![]; } self.new_base(); out.copy_from_slice(base); return vec![[0, 0, W, H]]; }
        self.shown = true; let look = live.look(u); let f = self.director.step(live, sheet, dt, u, &look);
        if let Some(n) = &mut self.lights { if look.lights > 0.01 { let mut c = n.over(base, out, &look, &f); c.extend(self.painter.frame(&n.sky, out, sheet, &look, &f, part)); return c; } }
        self.painter.frame(base, out, sheet, &look, &f, part)
    }
    /// The hour or the theme has changed: draw the new base, copy it to out, and call this. Forget the switch parts that you kept.
    pub fn new_base(&mut self) { self.painter.reset(); self.shown = false; if let Some(n) = &mut self.lights { n.stale = true; } }
}
