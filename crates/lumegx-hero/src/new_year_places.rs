//! New Year's fireworks over a theme's own place: on top of whatever picture the theme shows, with its
//! live scenes playing on under them. (At night itself the coast has a painting of its own, `Night`.)
//!
//! `assets/new-year/fireworks-*.webp`, at half the picture's size: red is where the sky is open, green
//! that and the farthest towers, blue how much coloured light the water, the street or the snow gives
//! back. Made from the themes' own maps by `places_art.py`.

use super::*;

/// The size of every theme's picture.
const ART: Vec2 = vec2(1672.0, 941.0);

/// The places of the themes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    Coast,
    CyberNoir,
    Icy,
}

const HOT: Rgb = [255.0, 52.0, 150.0];
const CYAN: Rgb = [70.0, 228.0, 255.0];
const NEON: Rgb = [168.0, 92.0, 255.0];
const LAMP: Rgb = [255.0, 200.0, 110.0];
// (Deeper than they look: they are light on a sky that is far from black.)
const ICE: Rgb = [84.0, 150.0, 255.0];
const AMBER_SNOW: Rgb = [255.0, 170.0, 62.0];
const ROSE_SNOW: Rgb = [255.0, 86.0, 124.0];
const FROST: Rgb = [96.0, 235.0, 200.0];

/// How a place's show goes: a shell every so many seconds, and where its rockets come up from.
pub(super) struct Pace {
    step: f64,
    pub from: f32,
    /// How much stronger its lines are than the coast's.
    pub bold: f32,
    /// How much longer their trails are.
    pub trail: f32,
    /// How bright a burst is at its very start, where all of its sparks are still one spot.
    pub early: f32,
}
/// The coast's own, whose shells are timed by [`STEP`].
pub(super) const COAST: Pace = Pace { step: STEP, from: 266.0, bold: 1.0, trail: 1.0, early: 1.0 };

impl Place {
    fn pace(self) -> Pace {
        match self {
            Self::Coast => Pace { from: 437.0, ..COAST },
            Self::CyberNoir => Pace { step: 0.24, from: 330.0, bold: 1.15, trail: 1.5, early: 0.35 },
            Self::Icy => Pace { step: 1.05, from: 420.0, bold: 1.25, trail: 1.5, early: 0.18 },
        }
    }

    /// The `n`-th shell, worked out from `n` alone, in the picture's own pixels. `ridge`: how high the
    /// land stands at an x. True: it goes off among the towers, before the farthest of them.
    fn shell(self, n: i64, ridge: &dyn Fn(f32) -> f32) -> (Shell, bool) {
        use Kind::{Chrys, Cross, Palm, Peony, Ring, Saturn, Willow};
        let mut r = Rng::new((4001_i64.wrapping_add(n.wrapping_mul(6421))) as u32);
        r.next();
        r.next();
        let t = (n as f64 + f64::from(r.next()) * 0.9) * self.pace().step;
        let u = r.next();
        let (x, y, size, kind, c, a, deep);
        match self {
            // The city's show, as over the night painting.
            Self::Coast => {
                let b = shell(n);
                let at = art(b.x, b.y);
                return (Shell { x: at.x, y: at.y, sway: b.sway / PAGE_K, ..b }, false);
            }
            Self::CyberNoir => {
                // The moon and the palm take the right: most of it goes off between the hotel and them.
                const SITES: [f32; 12] = [668.0, 716.0, 764.0, 812.0, 868.0, 922.0, 968.0, 1012.0, 1064.0, 1112.0, 1446.0, 1502.0];
                const PAIRS: [[Rgb; 2]; 8] = [[HOT, CYAN], [CYAN, WHITE], [NEON, HOT], [HOT, LAMP], [CYAN, NEON], [LAMP, HOT], [NEON, CYAN], [WHITE, HOT]];
                let site = r.pick(12);
                x = SITES[site] + (r.next() - 0.5) * 46.0;
                c = PAIRS[r.pick(8)];
                (size, y, kind) = if u < 0.55 {
                    (17.0 + 14.0 * r.next(), 236.0 - 120.0 * r.next(), [Peony, Peony, Chrys, Ring, Cross, Saturn][r.pick(6)])
                } else if u < 0.87 {
                    (34.0 + 20.0 * r.next(), 168.0 - 84.0 * r.next(), [Chrys, Peony, Saturn, Willow, Peony, Ring][r.pick(6)])
                } else {
                    (60.0 + 22.0 * r.next(), 118.0 - 36.0 * r.next(), [Chrys, Willow, Palm][r.pick(3)])
                };
                deep = u < 0.55 && r.next() < 0.6;
                a = 0.74 + 0.26 * r.next();
            }
            Self::Icy => {
                // A village behind the mountains: small ones, just over the ridge, in the colours of the snow.
                const PAIRS: [[Rgb; 2]; 6] = [[AMBER_SNOW, AMBER_SNOW], [ICE, SILVER], [AMBER_SNOW, ROSE_SNOW], [ROSE_SNOW, AMBER_SNOW], [FROST, ICE], [AMBER_SNOW, SILVER]];
                const SITES: [f32; 7] = [548.0, 612.0, 676.0, 770.0, 1040.0, 1104.0, 1446.0];
                x = SITES[(n * 3).rem_euclid(7) as usize] + (r.next() - 0.5) * 44.0; // (never two in a row at one place)
                size = if u < 0.7 { 15.0 + 10.0 * r.next() } else { 28.0 + 10.0 * r.next() };
                y = ridge(x) - size * 0.7 - 12.0 - 46.0 * r.next();
                kind = [Peony, Chrys, Peony, Willow, Ring][r.pick(5)];
                c = PAIRS[r.pick(6)];
                deep = false;
                a = 0.62 + 0.24 * r.next();
            }
        }
        // (`Shell` counts in points of the page that the coast was drawn on.)
        let set = r.pick(3);
        let sway = (r.next() - 0.5) * 12.0;
        (Shell { t, x, y, r: size * PAGE_K, kind, c, a, set, sway }, deep)
    }
}

/// A place's own part of the show, kept while its theme is on.
pub(super) struct Over {
    pub place: Place,
    sets: Vec<[Vec<Star>; 3]>,
    /// Red and green of the map: what stands in front of a spark.
    open: Vec<[u8; 2]>,
    size: [usize; 2],
    haze: (Sheet, Rgba, Option<TextureHandle>),
    back: (Sheet, Rgba, Option<TextureHandle>),
    pub(super) clock: f64,
    pub(super) last: Option<f64>,
    live: bool,
    amp: Tween,
}

/// One colour of the map in `area`, as a white picture that opaque.
fn cut(map: &Rgba, channel: usize, area: Rect) -> Rgba {
    let half = |v: f32| (v / 2.0) as usize;
    let (x0, y0, x1, y1) = (half(area.left()), half(area.top()), half(area.right()).min(map.width), half(area.bottom()).min(map.height));
    let mut pixels = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
    for y in y0..y1 {
        for x in x0..x1 {
            pixels.extend_from_slice(&[255, 255, 255, map.pixels[(y * map.width + x) * 4 + channel]]);
        }
    }
    Rgba { width: x1 - x0, height: y1 - y0, pixels }
}

impl Over {
    pub fn new(place: Place) -> Option<Self> {
        let map = picture(match place {
            Place::Coast => include_bytes!("../assets/new-year/fireworks-coast.webp").as_slice(),
            Place::CyberNoir => include_bytes!("../assets/new-year/fireworks-cyber-noir.webp"),
            Place::Icy => include_bytes!("../assets/new-year/fireworks-icy.webp"),
        })
        .ok()?;
        let day = HeroAssets::coast().ok()?;
        let sky = rect4([0.0, 0.0, 1672.0, 476.0]);
        // What gives light back: the water and the wet street; the mountains, the ice and the snow.
        let land = rect4(match place {
            Place::Coast => [440.0, 440.0, 1672.0, 640.0],
            Place::CyberNoir => [0.0, 476.0, 1672.0, 940.0],
            Place::Icy => [0.0, 100.0, 1672.0, 940.0],
        });
        Some(Self {
            place,
            sets: far_sets(if place == Place::Coast { 1.0 } else { 1.7 }),
            open: map.pixels.chunks_exact(4).map(|p| [p[0], p[1]]).collect(),
            size: [map.width, map.height],
            haze: (Sheet::new(sky, vec2(27.0, 27.0), &day, false), cut(&map, 0, sky), None),
            back: (Sheet::new(land, vec2(42.0, 34.0), &day, false), cut(&map, 2, land), None),
            clock: 20.0,
            last: None,
            live: true,
            amp: Tween::at(1.0),
        })
    }

    /// How open the sky is at a place in the picture, 0 to 1; with `deep`, the farthest towers do not count.
    fn sees(&self, q: Vec2, deep: bool) -> f32 {
        let [w, h] = self.size;
        let (x, y) = (q.x / 2.0 - 0.5, q.y / 2.0 - 0.5);
        if y < 0.0 {
            return self.at(x.max(0.0) as usize, 0, deep);
        }
        let (i, j) = (x.max(0.0) as usize, y as usize);
        if i + 1 >= w || j + 1 >= h {
            return 0.0;
        }
        let (fx, fy) = ((x - i as f32).clamp(0.0, 1.0), y - j as f32);
        mix(mix(self.at(i, j, deep), self.at(i + 1, j, deep), fx), mix(self.at(i, j + 1, deep), self.at(i + 1, j + 1, deep), fx), fy)
    }
    fn at(&self, i: usize, j: usize, deep: bool) -> f32 {
        self.open.get(j * self.size[0] + i.min(self.size[0] - 1)).map_or(0.0, |o| f32::from(o[usize::from(deep)]) / 255.0)
    }
    /// Where the land begins under the sky at `x`.
    fn ridge(&self, x: f32) -> f32 {
        (0..238).rev().find(|&j| self.at((x / 2.0) as usize, j, false) > 0.5).map_or(300.0, |j| j as f32 * 2.0)
    }

    fn in_the_air(&self, s: f64) -> Vec<(Shell, bool)> {
        let step = self.place.pace().step;
        let ridge = |x: f32| self.ridge(x);
        let first = ((s - 6.2) / step).floor() as i64 - 1;
        let last = ((s + f64::from(CLIMB)) / step).floor() as i64 + 3; // (the coast's rows start a little early)
        (first..=last).map(|n| self.place.shell(n, &ridge)).filter(|(b, _)| s > b.t - f64::from(CLIMB) && s < b.t + f64::from(far(b.kind).life)).collect()
    }

    /// Over the picture that lies in `whole`, as far as `rect` shows of it. `much`: how much of a show the sky is
    /// dark enough for, 0 to 1. With less of it there are fewer shells, and they are smaller, warmer and fainter.
    pub fn paint(&mut self, ui: &Ui, rect: Rect, whole: Rect, much: f32, live: bool) {
        let ctx = ui.ctx();
        let now = ui.input(|i| i.time);
        // Not in use: time slows to a stop, as the coast's does, and nothing is asked for.
        if live != self.live {
            self.live = live;
            self.amp.retarget(if live { 1.0 } else { 0.0 }, now, Timing::new(0.6, 0.0, if live { CubicBezier::EASE_OUT } else { CubicBezier::EASE_IN_OUT }));
        }
        let amp = self.amp.value(now).clamp(0.0, 1.0);
        let dt = self.last.map_or(0.0, |l| (now - l).clamp(0.0, 0.1));
        self.last = Some(now);
        self.clock += dt * f64::from(amp);
        if amp > 0.0 {
            // The live scenes redraw the window as they go, about fifteen times a second, and the fireworks go
            // with them. This is only for when those have nothing to change.
            ctx.request_repaint_after(std::time::Duration::from_millis(90));
        }
        if !ui.is_rect_visible(rect) {
            return;
        }
        let pl = Placement { origin: whole.min, scale: whole.width() / ART.x, ref_scale: 1.0 };
        let p = ui.painter_at(rect);
        let s = self.clock;
        let air: Vec<_> = self.in_the_air(s).into_iter().filter_map(|(mut b, deep)| {
            // Each has a place of its own in the order in which they come and go, so none is switched on or off.
            let seen = sm((much * 1.25 - (b.t * 7.13).rem_euclid(1.0) as f32) / 0.25);
            b.a *= seen * mix(0.62, 1.0, much);
            b.r *= mix(0.72, 1.0, much);
            b.c = b.c.map(|c| mixc(c, GOLD, 0.6 * (1.0 - much)));
            (b.a > 0.01).then_some((b, deep))
        }).collect();

        // The light of each burst: in the haze round it, and given back by what lies under it.
        let (mut haze, mut back): (Vec<Pool>, Vec<Pool>) = (vec![], vec![]);
        for (b, _) in &air {
            let q = (s - b.t) as f32;
            let r = b.r / PAGE_K;
            let flash = b.a * (q / 0.14).min(1.0) * (-q * 1.5).exp();
            if q < 0.0 || flash < 0.015 {
                continue;
            }
            let c = mixc(b.c[0], b.c[1], 0.3);
            haze.push((c, pos2(b.x, b.y), Vec2::splat(r * 3.0), 0.42 * flash));
            let slow = b.a * (q / 0.2).min(1.0) * (-q * 1.0).exp();
            match self.place {
                Place::Coast => back.push((c, pos2(b.x, 512.0), vec2(20.0 + r * 1.1, 84.0), slow * r / 26.0)),
                Place::CyberNoir => {
                    // upside down in the water, and long on the wet street
                    back.push((c, pos2(b.x, 530.0), vec2(26.0 + r * 0.9, 80.0), slow * (0.45 + r / 60.0)));
                    back.push((c, pos2(b.x, 850.0), vec2(46.0 + r * 1.7, 150.0), slow * (0.30 + r / 95.0)));
                }
                Place::Icy => {
                    // a tint on the slopes near it, on the ice and on the snow in front
                    back.push((c, pos2(b.x, b.y + 70.0), vec2(90.0 + r * 5.0, 120.0 + r * 2.0), slow * (0.16 + r / 90.0)));
                    back.push((c, pos2(b.x, 520.0), vec2(60.0 + r * 2.0, 70.0), slow * (0.24 + r / 90.0)));
                    back.push((c, pos2(b.x, 800.0), vec2(330.0 + r * 6.0, 190.0), slow * (0.14 + r / 110.0)));
                }
            }
        }
        let load = |slot: &mut Option<TextureHandle>, img: &Rgba, name: &str| slot.get_or_insert_with(|| ctx.load_texture(name, img.to_color_image(), TextureOptions::LINEAR)).id();
        for (part, pools, name) in [(&mut self.haze, &haze, "lumegx_ny_haze"), (&mut self.back, &back, "lumegx_ny_back")] {
            if pools.is_empty() {
                continue;
            }
            let id = load(&mut part.2, &part.1, name);
            part.0.paint(&p, id, pl, (0.0, 0.0), |q| pooled(pools, q.to_pos2()));
        }

        // The sparks, behind whatever stands in front of them.
        let mut ink = Ink::new(brush(ctx), ctx);
        let k = pl.scale / PAGE_K;
        for deep in [true, false] {
            for (b, _) in air.iter().filter(|(_, d)| *d == deep) {
                burst(&mut ink, &self.sets, b, s, k, &self.place.pace(), &|x, y| pl.to_screen(vec2(x, y)), &|at| self.sees(pl.to_art(at), deep));
            }
        }
        p.add(ink.mesh);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_place_has_its_show_in_the_open_sky() {
        for place in [Place::Coast, Place::CyberNoir, Place::Icy] {
            let o = Over::new(place).unwrap();
            let shells: Vec<_> = (0..600).map(|n| place.shell(n, &|x| o.ridge(x))).collect();
            let open = shells.iter().filter(|(b, deep)| o.sees(vec2(b.x, b.y), *deep) > 0.5).count();
            assert!(open > 330, "{place:?}: {open} of 600 go off where they are seen");
            assert!((0..400).all(|i| !o.in_the_air(20.0 + f64::from(i) * 0.7).is_empty()), "{place:?}: never without any");
        }
    }
}
