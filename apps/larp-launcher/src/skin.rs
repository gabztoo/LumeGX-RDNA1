// The window's case: padded, stitched leather wrapped over its top and bottom, and glass between
// them that curves away at the sides, over the sunset. All of it is pictures made beforehand and
// plain triangles: nothing is blurred or worked out while the window is drawn.

/// The part of the sunset the pages keep in the middle, as its art has it.
const SUNSET: egui::Vec2 = vec2(0.62, 0.42);
/// One run of stitches, which repeats along a seam.
const THREAD: egui::Vec2 = vec2(176., 16.);
/// The leather's picture, in points: where each of its rows begins and how high it is. The light
/// and shade of the top and bottom bars, the sunset's tint on each, and the leather turning over
/// each bar's outer edge. Every row repeats each 256 points across.
const ROWS: [(usize, usize); 6] = [(0, 63), (63, 84), (147, 63), (210, 84), (294, 24), (318, 24)];
/// Under the rows, the four ends of the bars, `END` wide: top left, bottom left, top right,
/// bottom right.
const ENDS: usize = 342;
const END: f32 = 48.;
/// The bars as the art has them: the top one, the bottom one.
const ART: [f32; 2] = [63., 84.];
/// How far down the top bar's art its plain middle is: clear of its outer edge above and of its seam below.
const SPLIT: f32 = 31.;
/// How much of the sunset's colour the leather takes.
const GLOW: f32 = 0.5;
/// Texels kept clear around each row and end once loaded: side by side, as the file has them,
/// each showed a line of the next at 125 %.
const GAP: usize = 2;
/// The glass sits this far in at each side: the leather overhangs it, and the strip is seen through.
const TUCK: f32 = 5.;
/// The leather's corners: wide outside, tight towards the glass.
const ROUND: f32 = 20.;
const ROUND_IN: f32 = 8.;
/// The glass rolls off over this much at each side: nothing to read stands on it.
const CURVE: f32 = 20.;
/// Room left clear round a rounded window for its shadow.
pub const MARGIN: f32 = 24.;

/// The window as one frame draws it: where it stands in what Windows gave it, its bars, and
/// whether it is the rounded one (not when it fills the screen, nor where the player chose plain
/// edges).
#[derive(Clone, Copy, PartialEq, Debug)]
struct Case {
    win: Rect,
    top: f32,
    bottom: f32,
    round: bool,
    /// How far the side panel reaches in from the window's left edge.
    side: f32,
}

thread_local! {
    /// The glass the panels being drawn are made of: its picture and where the whole of it lies.
    /// None: plain panels.
    static GLASS: std::cell::Cell<Option<(egui::TextureId, Rect)>> = const { std::cell::Cell::new(None) };
    /// The rounded window being drawn: what covers the whole of it keeps to its shape.
    static CASE: std::cell::Cell<Option<Case>> = const { std::cell::Cell::new(None) };
}

impl Case {
    /// Between the bars, from edge to edge.
    fn page(&self) -> Rect {
        Rect::from_min_max(pos2(self.win.left(), self.win.top() + self.top), pos2(self.win.right(), self.win.bottom() - self.bottom))
    }
    /// The part of the page there is glass over.
    fn glass(&self) -> Rect {
        if self.round { self.page().shrink2(vec2(TUCK, 0.)) } else { self.page() }
    }
    /// Where a page stands: the glass the side panel leaves free.
    fn content(&self) -> Rect {
        self.glass().with_min_x(self.win.left() + self.side)
    }
    /// The side panel: over the glass from its left edge, from bar to bar.
    fn plate(&self) -> Rect {
        self.glass().with_max_x(self.win.left() + self.side)
    }
    fn bar(&self, top: bool) -> Rect {
        let page = self.page();
        if top { Rect::from_min_max(self.win.min, page.right_top()) } else { Rect::from_min_max(page.left_bottom(), self.win.max) }
    }
    /// A colour over the whole window, in its shape.
    fn veil(&self, p: &egui::Painter, color: Color32) {
        let (out, inner) = (ROUND as u8, ROUND_IN as u8);
        p.rect_filled(self.bar(true), CornerRadius { nw: out, ne: out, sw: inner, se: inner }, color);
        p.rect_filled(self.glass(), 0., color);
        p.rect_filled(self.bar(false), CornerRadius { nw: inner, ne: inner, sw: out, se: out }, color);
    }
}

/// The window inside what Windows gave it: without a rounded window's margin.
fn window_rect(ctx: &egui::Context) -> Rect {
    CASE.get().map_or(ctx.content_rect(), |case| case.win)
}

/// A colour over the whole window: in a rounded window's shape, else over all of `screen`.
fn veil(p: &egui::Painter, screen: Rect, color: Color32) {
    match CASE.get() {
        Some(case) => case.veil(p, color),
        None => {
            p.rect_filled(screen, 0., color);
        }
    }
}

/// [`veil`] under a question that is asked over the window.
fn veil_under(ctx: &egui::Context, color: Color32) {
    veil(&ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::unique("vista_veil"))), ctx.content_rect(), color);
}

/// The part of a page's `r` there is glass over.
fn on_glass(r: Rect) -> Rect {
    CASE.get().map_or(r, |case| r.intersect(Rect::from_x_y_ranges(case.glass().x_range(), r.y_range())))
}

/// Where the whole sunset lies for a page at `r`: it covers the page.
fn sunset_at(r: Rect) -> Rect {
    let k = (r.width() / 1672.).max(r.height() / 941.);
    let size = vec2(1672., 941.) * k;
    Rect::from_min_size(r.min + (r.size() - size) * SUNSET, size)
}

/// The part of a picture lying at `whole` that is seen through `r`.
fn seen_through(whole: Rect, r: Rect) -> Rect {
    let at = |p: Pos2| ((p - whole.min) / whole.size()).to_pos2();
    Rect::from_min_max(at(r.min), at(r.max))
}

/// The frosted picture's tone under a glass of the color `tint`, which `p` draws over it. While a page comes in both
/// are drawn in part; the picture, much brighter than the glass, would show through it halfway and the page's
/// panels flash pale. So it gives way as the glass does, and the two come in as one sheet.
fn frost_tone(p: &egui::Painter, tint: Color32) -> Color32 {
    let (come, share) = (p.opacity(), f32::from(tint.a()) / 255.);
    if come >= 1. { Color32::WHITE } else { Color32::WHITE.gamma_multiply((1. - share) / (1. - come * share)) }
}
/// A panel's ground: glass where the page has it, else the plain colour.
fn ground(p: &egui::Painter, r: Rect, radius: f32, fill: Color32) {
    // The words fade as the look changes, not what they stand on.
    let mut p = p.clone();
    if LOOK.get().is_some_and(|l| l.ink < 1.) {
        p.set_opacity(1.);
    }
    match GLASS.get() {
        Some((frost, whole)) => {
            let look = LOOK.get();
            let tint = look.map_or_else(|| fill.gamma_multiply(0.74), |l| l.glass(r.center().x));
            p.add(egui::epaint::RectShape::filled(r, radius, frost_tone(&p, tint)).with_texture(frost, seen_through(whole, r)));
            p.rect_filled(r, radius, tint);
            p.hline(r.left() + radius..=r.right() - radius, r.top() + 1., Stroke::new(1., Color32::from_white_alpha(look.map_or(22, |l| 22 + (130. * l.day) as u8))));
        }
        None => {
            p.rect_filled(r, radius, fill);
        }
    }
}

/// What lies behind a page's glass: its picture and where the whole of it is. Home's own is
/// clear; any other page's is mostly the page's colour.
#[derive(Clone, Copy, PartialEq)]
struct Behind {
    art: egui::TextureId,
    whole: Rect,
    home: bool,
}

/// How much of a page that is not Home is its own colour, over the sunset.
const PAGE_SHARE: f32 = 0.62;

struct Skin {
    /// The leather's picture with its rows spread apart: its size and where each row and the
    /// ends begin, in texels, and how many texels a point is.
    trim: egui::TextureHandle,
    size: egui::Vec2,
    rows: [f32; 6],
    ends: f32,
    k: f32,
    thread: egui::TextureHandle,
    /// The lit thread, in each theme's accent.
    lit: [egui::TextureHandle; 3],
    /// The sunset out of focus, behind a page, and softer still, inside its panels.
    far: egui::TextureHandle,
    frost: egui::TextureHandle,
    /// The sunset's colours, few enough to tint the leather with: 32 across, 18 down.
    tints: Vec<Color32>,
    /// The side panel's brushed metal (it covers the panel once) and its carbon fibre (it repeats).
    metal: egui::TextureHandle,
    carbon: egui::TextureHandle,
    /// The same weave and the bars' thread, pale: a paint's colors are laid on them.
    pale: [egui::TextureHandle; 2],
    /// The scene the two above were made from, once there is one (its number), and its colours beside the bars.
    scene: Option<(u64, sky::Blurs)>,
    /// For screens with more pixels to a point.
    big: bool,
    /// The glass's curved sides, as last worked out, and what for.
    curve: std::cell::RefCell<Option<((Case, Behind, Color32, f32), Vec<std::sync::Arc<egui::Mesh>>)>>,
}

/// The leather's picture with `GAP` texels of each row's and each end's own edge around it:
/// with it, where the rows begin, and the ends.
fn spread(src: &image::RgbaImage, k: usize) -> Option<(image::RgbaImage, [f32; 6], f32)> {
    let (w, end) = (256 * k, END as usize * k);
    if src.dimensions() != (w as u32, ((ENDS + 84) * k) as u32) {
        return None;
    }
    let tall = ROWS.iter().map(|r| r.1 * k + 2 * GAP).sum::<usize>() + 84 * k + 2 * GAP;
    let mut out = image::RgbaImage::new(w as u32, tall as u32);
    let (mut at, mut rows) = (0, [0.; 6]);
    for (n, (row, h)) in ROWS.iter().enumerate() {
        for j in 0..h * k + 2 * GAP {
            let from = (row * k + j).saturating_sub(GAP).clamp(row * k, (row + h) * k - 1);
            for x in 0..w {
                out.put_pixel(x as u32, (at + j) as u32, *src.get_pixel(x as u32, from as u32));
            }
        }
        rows[n] = (at + GAP) as f32;
        at += h * k + 2 * GAP;
    }
    for i in 0..4 {
        let h = ART[i % 2] as usize * k;
        for j in 0..h + 2 * GAP {
            for x in 0..end + 2 * GAP {
                let (sx, sy) = (x.saturating_sub(GAP).min(end - 1), j.saturating_sub(GAP).min(h - 1));
                out.put_pixel((i * (end + 2 * GAP) + x) as u32, (at + j) as u32, *src.get_pixel((i * end + sx) as u32, (ENDS * k + sy) as u32));
            }
        }
    }
    Some((out, rows, (at + GAP) as f32))
}

/// A number between 0 and 1 that is always the same for `n`.
fn grain(n: u32) -> f32 {
    let mut h = n.wrapping_mul(0x9e37_79b9) ^ 0x5bd1_e995;
    h = (h ^ (h >> 15)).wrapping_mul(0x85eb_ca6b);
    h = (h ^ (h >> 13)).wrapping_mul(0xc2b2_ae35);
    ((h ^ (h >> 16)) & 0xffff) as f32 / 65535.
}

/// The side panel's metal, brushed upright: fine streaks that come and go down their length. Grey;
/// the look's colour is given as it is drawn.
fn brushed(k: usize) -> image::RgbaImage {
    const KNOTS: usize = 24;
    let (w, h) = (256 * k, 512);
    image::RgbaImage::from_fn(w as u32, h, |x, y| {
        let along = y as f32 / h as f32 * (KNOTS - 1) as f32;
        let (i, f) = (along as u32, along.fract());
        let f = f * f * (3. - 2. * f);
        let knot = |i: u32| grain(x * 97 + i * 7919);
        let run = knot(i) * (1. - f) + knot(i + 1) * f;
        let broad = grain(x / (3 * k as u32) + 40_000);
        let v = 0.70 + 0.13 * grain(x + 90_000) + 0.11 * run + 0.06 * broad;
        let v = (v * 255.) as u8;
        image::Rgba([v, v, v, 255])
    })
}

/// How wide a tow of the carbon fibre is, in points; its weave repeats every four.
const TOW: usize = 5;

/// The carbon fibre: two over, two under, each tow rounded and with its filaments.
fn weave(k: usize, bright: f32) -> image::RgbaImage {
    let tow = TOW * k;
    let side = (tow * 4) as u32;
    image::RgbaImage::from_fn(side, side, |x, y| {
        let (i, j) = (x as usize / tow, y as usize / tow);
        let upright = (i + j) % 4 < 2;
        let (across, thread) = if upright { (x, x) } else { (y, y + 500) };
        let f = ((across as usize % tow) as f32 + 0.5) / tow as f32;
        let round = (f * std::f32::consts::PI).sin();
        let v = bright * (if upright { 34. + 52. * round } else { 13. + 17. * round } + 9. * grain(thread));
        image::Rgba([(v * 0.98) as u8, (v * 0.97) as u8, v as u8, 255])
    })
}

impl Skin {
    fn new(ctx: &egui::Context) -> Option<Skin> {
        let big = ctx.pixels_per_point() > 1.3;
        let read = |bytes: &[u8]| Some(image::load_from_memory(bytes).ok()?.into_rgba8());
        let load = |name: &str, im: &image::RgbaImage, tiled: bool| {
            let size = [im.width() as usize, im.height() as usize];
            let wrap_mode = if tiled { egui::TextureWrapMode::Repeat } else { egui::TextureWrapMode::ClampToEdge };
            ctx.load_texture(name, egui::ColorImage::from_rgba_unmultiplied(size, im.as_raw()), egui::TextureOptions { wrap_mode, ..egui::TextureOptions::LINEAR })
        };
        let (trim, thread, lit): (&[u8], &[u8], &[u8]) = if big {
            (include_bytes!("../assets/trim/trim_2x.webp"), include_bytes!("../assets/trim/stitch_tone_2x.webp"), include_bytes!("../assets/trim/stitch_lit_2x.webp"))
        } else {
            (include_bytes!("../assets/trim/trim_1x.webp"), include_bytes!("../assets/trim/stitch_tone_1x.webp"), include_bytes!("../assets/trim/stitch_lit_1x.webp"))
        };
        let k = if big { 2 } else { 1 };
        let (trim, rows, ends) = spread(&read(trim)?, k)?;
        let far = read(include_bytes!("../assets/trim/coast-far.jpg"))?;
        let (w, h) = far.dimensions();
        let tints = (0..18 * 32)
            .map(|i| {
                let p = far.get_pixel((i % 32 * 2 + 1) * w / 64, (i / 32 * 2 + 1) * h / 36);
                Color32::from_rgb(p[0], p[1], p[2])
            })
            .collect();
        Some(Skin {
            size: vec2(trim.width() as f32, trim.height() as f32),
            trim: load("trim", &trim, true),
            rows,
            ends,
            k: k as f32,
            thread: load("trim thread", &read(thread)?, true),
            lit: {
                let own = read(lit)?;
                [0u8, 1, 2].map(|theme| {
                    let mut im = own.clone();
                    for p in im.pixels_mut() {
                        let c = c::tint_of(theme, Color32::from_rgb(p[0], p[1], p[2]));
                        (p[0], p[1], p[2]) = (c.r(), c.g(), c.b());
                    }
                    load(&format!("trim lit {theme}"), &im, true)
                })
            },
            frost: load("coast frost", &read(include_bytes!("../assets/trim/coast-frost.jpg"))?, false),
            far: load("coast far", &far, false),
            tints,
            metal: load("side metal", &brushed(k), false),
            carbon: load("side carbon", &weave(k, 1.), true),
            pale: [load("side carbon pale", &weave(k, paint::PALE_WEAVE), true), load("trim thread pale", &{
                let mut im = read(thread)?;
                for p in im.pixels_mut() {
                    for c in 0..3 {
                        p[c] = (f32::from(p[c]) * paint::PALE_THREAD).min(255.) as u8;
                    }
                }
                im
            }, true)],
            scene: None,
            big,
            curve: Default::default(),
        })
    }

    /// The scene that shows now, out of focus: behind the pages, in their panels, and on the leather.
    fn wear(&mut self, blurs: &sky::Blurs, number: u64) {
        if self.scene.as_ref().is_some_and(|(n, _)| *n == number) {
            return;
        }
        for (texture, p) in [(&mut self.far, &blurs.far), (&mut self.frost, &blurs.frost)] {
            texture.set(egui::ColorImage::from_rgb([p.w, p.h], &p.rgb), egui::TextureOptions::LINEAR);
        }
        self.scene = Some((number, blurs.clone()));
    }

    /// The light on the leather at `x`, from the 36 points of the page right beside the bar.
    fn beside(&self, x: f32, top: bool, page: Rect, whole: Rect) -> Color32 {
        let y = if top { page.top() } else { page.bottom() - 36. };
        let at = |y: f32| ((pos2(x, y) - whole.min) / whole.size()).to_pos2();
        match &self.scene {
            Some((_, blurs)) => on_leather(blurs, at(y).x, at(y).y, at(y + 36.).y),
            None => self.tint(at(y)).gamma_multiply(GLOW),
        }
    }

    /// The sunset's colour at a place of its art, 0..1.
    fn tint(&self, at: Pos2) -> Color32 {
        let (x, y) = ((at.x * 32. - 0.5).clamp(0., 31.), (at.y * 18.).clamp(0., 17.) as usize);
        let i = x as usize;
        self.tints[y * 32 + i].lerp_to_gamma(self.tints[y * 32 + (i + 1).min(31)], x.fract())
    }

    /// Stitches along a seam, on one grid for the whole window.
    fn stitches(p: &egui::Painter, thread: &egui::TextureHandle, from: f32, to: f32, left: f32, y: f32) {
        let seam = p.with_clip_rect(Rect::from_min_max(pos2(from, y), pos2(to, y + THREAD.y)).intersect(p.clip_rect()));
        let mut x = left + ((from - left) / THREAD.x).floor() * THREAD.x;
        while x < to {
            seam.image(thread.id(), Rect::from_min_size(pos2(x, y), THREAD), Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)), Color32::WHITE);
            x += THREAD.x;
        }
    }

    /// Both bars: their colour, the padded leather's light and shade, the sunset's colour where
    /// it faces the glass, the thread; on a rounded window, the leather turning over the outer
    /// edge and round the four ends.
    ///
    /// Beside a painted car the leather and the thread have the paint's colors, at the hour `u`.
    fn bars(&self, p: &egui::Painter, case: Case, fill: Color32, dash: Option<&paint::Dash>, u: f32) {
        let page = case.page();
        let whole = sunset_at(page);
        let own = dash.map(|d| d.at(u));
        let fill = own.map_or(fill, |[leather, _]| rgb_of(leather));
        // The light on its grain has the leather's own color then.
        let grain = own.map_or(Color32::WHITE, |[leather, _]| {
            let most = f32::from(leather.into_iter().max().unwrap_or(1).max(1));
            rgb_of(leather.map(|v| (255. * (0.35 + 0.65 * f32::from(v) / most)) as u8))
        });
        let (thread, tone) = own.map_or((&self.thread, Color32::WHITE), |[_, thread]| (&self.pale[1], rgb_of(thread)));
        let white = |_: Pos2| grain;
        for (i, top) in [true, false].into_iter().enumerate() {
            let r = case.bar(top);
            let (out, inner) = if case.round { (ROUND, ROUND_IN) } else { (0., 0.) };
            let (above, below) = if top { (out, inner) } else { (inner, out) };
            let cap = Cap { r, top: above, bottom: below, aa: if case.round { 0.5 / p.pixels_per_point() } else { 0. } };
            // A bar higher than its art has more of the art's plain middle: the art is laid from
            // the top down to `SPLIT`, its rows above that again for what the bar has more, then the rest.
            let more = (r.height() - ART[i]).max(0.);
            let bands: Vec<(Option<f32>, Option<f32>, f32)> = if more > 0. { vec![(None, Some(SPLIT), 0.), (Some(SPLIT), Some(SPLIT + more), more), (Some(SPLIT + more), None, more)] } else { vec![(None, None, 0.)] };
            // A row of the picture, laid from `y0` down in the bar.
            let uv = |row: usize, y0: f32| move |q: Pos2| pos2((q.x - r.left()) / 256., (self.rows[row] + (q.y - r.top() - y0) * self.k) / self.size.y);
            p.add(cap.mesh(None, |_| egui::epaint::WHITE_UV, |_| fill));
            for (n, &(from, to, y0)) in bands.iter().enumerate() {
                p.add(cap.slab(from, to, None, Some(self.trim.id()), uv(i, y0), white));
                // The sunset's glow only on the part beside the glass, and faint: the leather stays dark.
                if n + 1 == bands.len() {
                    p.add(cap.slab(from, to, None, Some(self.trim.id()), uv(2 + i, y0), |q| self.beside(q.x, top, page, whole)));
                }
            }
            p.add(cap.strip(thread.id(), if top { r.bottom() - 19. } else { r.top() + 2. }, THREAD.y, tone));
            if !case.round {
                continue;
            }
            let (from, to, y0) = if top { (None, Some(24.), 0.) } else { (Some(r.height() - 24.), None, r.height() - 24.) };
            p.add(cap.slab(from, to, None, Some(self.trim.id()), uv(4 + i, y0), white));
            // A bar lower than its art keeps the art's outer edge: what it leaves out is at the glass.
            let skipped = if top { 0. } else { ART[i] - r.height() };
            for right in [false, true] {
                let x0 = if right { r.right() - END } else { r.left() };
                let left = (i + 2 * usize::from(right)) as f32 * (END * self.k + 2. * GAP as f32) + GAP as f32;
                for &(from, to, y0) in &bands {
                    p.add(cap.slab(from, to, Some(right), Some(self.trim.id()), |q| pos2((left + (q.x - x0) * self.k) / self.size.x, (self.ends + (q.y - r.top() - y0 + skipped) * self.k) / self.size.y), white));
                }
            }
        }
    }

    /// The side panel: dark brushed metal with a strip of carbon fibre along its right edge. Its
    /// ends go on under the leather.
    fn plate(&self, p: &egui::Painter, case: Case, ([sky, low], share): ([Color32; 2], f32), dash: Option<&paint::Dash>) {
        let r = case.plate().expand2(vec2(0., if case.round { ROUND_IN } else { 0. }));
        let edge = r.right() - carbon_width(case.side);
        let (metal, strip) = (r.with_max_x(edge), r.with_min_x(edge));
        let whole = Rect::from_min_max(Pos2::ZERO, pos2(1., 1.));
        p.image(self.metal.id(), metal, whole.with_max_x((metal.width() / 256.).min(1.)), dash.map_or(Color32::from_rgb(50, 50, 53), |d| rgb_of(d.metal)));
        // Light falls on its middle; both edges turn away from it.
        let turn = (metal.width() * 0.3).min(60.);
        linear(p, metal.with_max_x(metal.left() + turn), Color32::from_black_alpha(90), Color32::TRANSPARENT, false);
        linear(p, metal.with_min_x(metal.right() - turn), Color32::TRANSPARENT, Color32::from_black_alpha(60), false);
        // A little of the scene's light lies on it too: the sky's from its middle up, most of it by the
        // glass, and a darker one below.
        const DOWN: [f32; 6] = [0., 0.09, 0.27, 0.45, 0.72, 1.];
        const LEFT: [f32; 6] = [0., 0.005, 0.01, 0.022, 0.042, 0.032];
        const MID: [f32; 6] = [0.012, 0.028, 0.052, 0.045, 0.043, 0.032];
        const RIGHT: [f32; 6] = [0.024, 0.047, 0.086, 0.07, 0.043, 0.032];
        let mut light = egui::Mesh::default();
        for (i, down) in DOWN.into_iter().enumerate() {
            let y = metal.top() + metal.height() * down;
            let tone = sky.lerp_to_gamma(low, ((down - 0.4) / 0.35).clamp(0., 1.));
            for (x, most) in [(metal.left(), LEFT), (metal.center().x, MID), (metal.right(), RIGHT)] {
                light.colored_vertex(pos2(x, y), tone.gamma_multiply(most[i] * share));
            }
            if i > 0 {
                let k = i as u32 * 3;
                for v in [k - 3, k - 2] {
                    light.add_triangle(v, v + 1, v + 3);
                    light.add_triangle(v + 1, v + 3, v + 4);
                }
            }
        }
        p.add(light);
        let period = (TOW * 4) as f32;
        let (weave, tone) = dash.map_or((&self.carbon, Color32::WHITE), |d| (&self.pale[0], rgb_of(d.carbon)));
        p.add(egui::epaint::RectShape::filled(strip, 0., tone).with_texture(weave.id(), Rect::from_min_size(Pos2::ZERO, strip.size() / period)));
        // The strip is rounded: bright left of its middle, dark at its edges.
        let ridge = strip.left() + strip.width() * 0.4;
        let bright = Color32::WHITE.lerp_to_gamma(sky, share).gamma_multiply(16. / 255.);
        linear(p, strip.with_max_x(ridge), Color32::from_black_alpha(190), bright, false);
        linear(p, strip.with_min_x(ridge), bright, Color32::from_black_alpha(200), false);
        p.vline(strip.left(), r.y_range(), Stroke::new(1.5, Color32::from_black_alpha(220)));
        p.vline(strip.left() + 1.5, r.y_range(), Stroke::new(1., Color32::from_white_alpha(34)));
        p.vline(strip.right() - 1., r.y_range(), Stroke::new(1., Color32::from_white_alpha(54)));
    }

    /// The side panel's shadow on the glass beside it.
    fn plate_shadow(p: &egui::Painter, case: Case) {
        let page = case.content();
        linear(p, page.with_max_x(page.left() + 7.), Color32::from_black_alpha(170), Color32::from_black_alpha(84), false);
        linear(p, Rect::from_x_y_ranges(page.left() + 7.0..=page.left() + 26., page.y_range()), Color32::from_black_alpha(84), Color32::TRANSPARENT, false);
    }

    /// A rounded window's soft shadow, in its margin: under everything else.
    fn shadow(p: &egui::Painter, win: Rect) {
        let shadow = egui::Shadow { offset: [0, 7], blur: 20, spread: 0, color: Color32::from_black_alpha(140) };
        p.add(shadow.as_shape(win.shrink2(vec2(1., 0.)), ROUND as u8));
    }

    /// The glass rolling off at each side of a rounded window: over the last `CURVE` points what
    /// is behind it bends more and more, then thins to nothing. Over the page, under what pops out.
    fn curve(&self, p: &egui::Painter, case: Case, behind: Behind, page: Color32) {
        let key = (case, behind, page, LOOK.get().map_or(0., |l| l.share(case.win.center().x)));
        let mut kept = self.curve.borrow_mut();
        if kept.as_ref().is_none_or(|(k, _)| *k != key) {
            *kept = Some((key, bend(case, behind, page).into_iter().map(std::sync::Arc::new).collect()));
        }
        for mesh in &kept.as_ref().unwrap().1 {
            p.add(egui::Shape::Mesh(mesh.clone()));
        }
    }
}

fn rgb_of([r, g, b]: [u8; 3]) -> Color32 {
    Color32::from_rgb(r, g, b)
}

/// How much of a side panel `side` wide is carbon fibre.
fn carbon_width(side: f32) -> f32 {
    if side >= SIDE { 34. } else { 11. }
}

/// The curved sides of the glass, as triangles: what is under them is covered, and drawn again
/// from further in (red a little more than blue), with the light that travels inside the glass.
fn bend(case: Case, behind: Behind, page: Color32) -> Vec<egui::Mesh> {
    // How far from the glass's edge its columns stand: closer together where it bends most.
    const T: [f32; 20] = [0., 0.5, 1., 1.5, 2., 2.5, 3., 3.5, 4., 5., 6., 7., 8., 9., 10., 11., 12., 14., 17., 20.];
    let (pr, g) = (case.page(), case.glass());
    let mut ys: Vec<f32> = [0., 2., 4., 7., 11., 16., 24., 36., 90.].iter().flat_map(|d| [pr.top() + d, pr.bottom() - d]).collect();
    ys.sort_by(f32::total_cmp);
    // What one column of glass does, `t` from its edge.
    struct Col {
        u: f32,
        slope: f32,
        a: f32,
        wb: f32,
        cover: f32,
        light: f32,
    }
    let col = |t: f32| {
        let u = 1. - t / CURVE;
        // It tilts faster and faster, like a watch's crystal.
        let slope = u.powi(3) / (1. - (u * 0.94).powi(2)).max(0.05).sqrt();
        let a = u.powi(3) * 0.6;
        let q = ((u - 0.45) / 0.3).clamp(0., 1.);
        let wb = q * q * (3. - 2. * q);
        Col { u, slope, a, wb, cover: 1. - (1. - wb) * (1. - a), light: u.powi(9) * 20. }
    };
    // The bars' shade on the glass, and its own at its very edge.
    let shade = |y: f32, u: f32| (1. - 0.62 * (-(y - pr.top()).min(pr.bottom() - y) / 8.).exp()) * (1. - 0.45 * u.powi(14));
    // How much of what is behind is the page's colour: none on Home, whose picture is clear.
    let dark = if behind.home { 0. } else { LOOK.get().map_or(PAGE_SHARE, |l| l.share(g.right())) };
    let strip = |tex: Option<egui::TextureId>, f: &dyn Fn(&Col, f32, f32, f32) -> (Pos2, Color32)| {
        let mut m = tex.map_or_else(egui::Mesh::default, egui::Mesh::with_texture);
        for side in [-1f32, 1.] {
            // The left one is under the side panel.
            if side < 0. && case.side > 0. {
                continue;
            }
            let edge = if side < 0. { g.left() } else { g.right() };
            let base = m.vertices.len() as u32;
            for t in T {
                let c = col(t);
                for &y in &ys {
                    let x = edge - side * t;
                    let (uv, color) = f(&c, side, x, y);
                    m.vertices.push(egui::epaint::Vertex { pos: pos2(x, y), uv, color });
                }
            }
            let n = ys.len() as u32;
            for i in 0..T.len() as u32 - 1 {
                for j in 0..n - 1 {
                    let v = base + i * n + j;
                    m.add_triangle(v, v + 1, v + n);
                    m.add_triangle(v + 1, v + n, v + n + 1);
                }
            }
        }
        m
    };
    let at = |x: f32, y: f32| ((pos2(x, y) - behind.whole.min) / behind.whole.size()).to_pos2();
    let white = egui::epaint::WHITE_UV;
    let mut out = vec![strip(None, &|c, _, _, _| (white, Color32::from_black_alpha((c.cover * 255.) as u8)))];
    for (ch, split) in [1.12f32, 1., 0.88].into_iter().enumerate() {
        // One colour of the light at a time, added to what is there.
        let one = |v: f32| {
            let mut c = [0u8; 3];
            c[ch] = (v * 255.).clamp(0., 255.) as u8;
            Color32::from_rgba_premultiplied(c[0], c[1], c[2], 0)
        };
        out.push(strip(Some(behind.art), &|c, s, x, y| (at(x - s * c.slope * 6. * split, y), one(c.wb * (1. - c.a) * (1. - dark) * shade(y, c.u)))));
        out.push(strip(Some(behind.art), &|c, s, x, y| (at(x - s * (10. + 30. * c.slope) * split, y), one(c.a * shade(y, c.u)))));
    }
    out.push(strip(None, &|c, _, _, y| {
        let share = dark * c.wb * (1. - c.a);
        let v = |b: u8| ((f32::from(b) * share + c.light) * shade(y, c.u)).min(255.) as u8;
        (white, Color32::from_rgba_premultiplied(v(page.r()), v(page.g()), v(page.b()), 0))
    }));
    out
}

/// A bar with rounded corners, cut into slices so that a colour can change along it. Its edges
/// are smoothed by a thin rim that fades out.
struct Cap {
    r: Rect,
    top: f32,
    bottom: f32,
    aa: f32,
}
/// The points along one long edge of a bar, each with the way out of the bar there.
type Rim = Vec<(Pos2, egui::Vec2)>;

impl Cap {
    fn chain(&self, upper: bool) -> Rim {
        let (r, rad) = (self.r, if upper { self.top } else { self.bottom });
        let dir = if upper { -1. } else { 1. };
        let y = if upper { r.top() } else { r.bottom() };
        let mut v = Rim::new();
        let arc = |cx: f32, sx: f32, v: &mut Rim, back: bool| {
            for i in 0..=8 {
                let t = if back { 8 - i } else { i } as f32 / 8. * std::f32::consts::FRAC_PI_2;
                let n = vec2(sx * t.cos(), dir * t.sin());
                v.push((pos2(cx, y - dir * rad) + n * rad, n));
            }
        };
        arc(r.left() + rad, -1., &mut v, false);
        v.push((pos2(r.left() + END, y), vec2(0., dir)));
        let n = (r.width() / 26.).ceil() as usize;
        for i in 0..n {
            let x = r.left() + (i as f32 + 0.5) / n as f32 * r.width();
            if x > r.left() + END && x < r.right() - END {
                v.push((pos2(x, y), vec2(0., dir)));
            }
        }
        v.push((pos2(r.right() - END, y), vec2(0., dir)));
        arc(r.right() - rad, 1., &mut v, true);
        v
    }
    fn fill(&self, up: &[(Pos2, egui::Vec2)], down: &[(Pos2, egui::Vec2)], sides: [bool; 2], tex: Option<egui::TextureId>, uv: impl Fn(Pos2) -> Pos2, col: impl Fn(Pos2) -> Color32) -> egui::Mesh {
        let mut m = tex.map_or_else(egui::Mesh::default, egui::Mesh::with_texture);
        let mut put = |p: Pos2, at: Pos2, solid: bool| {
            m.vertices.push(egui::epaint::Vertex { pos: p, uv: uv(at), color: if solid { col(at) } else { Color32::TRANSPARENT } });
            m.vertices.len() as u32 - 1
        };
        // For each point of an edge: the one inside, and the faded one outside.
        let ring: Vec<Vec<[u32; 2]>> = [up, down].iter().map(|c| c.iter().map(|(p, n)| [put(*p - *n * self.aa, *p, true), put(*p + *n * self.aa, *p, false)]).collect()).collect();
        let mut quad = |a: u32, b: u32, c: u32, d: u32| m.indices.extend([a, b, c, b, c, d]);
        for i in 0..up.len() - 1 {
            quad(ring[0][i][0], ring[0][i + 1][0], ring[1][i][0], ring[1][i + 1][0]);
            if self.aa > 0. {
                for c in &ring {
                    quad(c[i][0], c[i + 1][0], c[i][1], c[i + 1][1]);
                }
            }
        }
        if self.aa > 0. {
            for (side, i) in [(sides[0], 0), (sides[1], up.len() - 1)] {
                if side {
                    quad(ring[0][i][0], ring[1][i][0], ring[0][i][1], ring[1][i][1]);
                }
            }
        }
        m
    }
    fn mesh(&self, tex: Option<egui::TextureId>, uv: impl Fn(Pos2) -> Pos2, col: impl Fn(Pos2) -> Color32) -> egui::Mesh {
        self.fill(&self.chain(true), &self.chain(false), [true, true], tex, uv, col)
    }
    /// An edge straight across the bar, `y` down in it, with the same points as its long edges.
    fn flat(&self, y: f32) -> Rim {
        self.chain(true).iter().map(|(p, n)| (pos2(p.x, self.r.top() + y), if n.x.abs() > 0.99 { vec2(n.x, 0.) } else { egui::Vec2::ZERO })).collect()
    }
    /// The part of the bar between two heights in it; None is the bar's own edge there. `ends`:
    /// only its left end, or its right one, `END` wide.
    fn slab(&self, from: Option<f32>, to: Option<f32>, ends: Option<bool>, tex: Option<egui::TextureId>, uv: impl Fn(Pos2) -> Pos2, col: impl Fn(Pos2) -> Color32) -> egui::Mesh {
        let (up, down) = (from.map_or_else(|| self.chain(true), |y| self.flat(y)), to.map_or_else(|| self.chain(false), |y| self.flat(y)));
        let (span, sides) = match ends {
            None => (0..up.len(), [true, true]),
            Some(false) => (0..10, [true, false]),
            Some(true) => (up.len() - 10..up.len(), [false, true]),
        };
        self.fill(&up[span.clone()], &down[span], sides, tex, uv, col)
    }
    /// A run of thread across the bar, which follows its rounded ends.
    fn strip(&self, tex: egui::TextureId, y: f32, h: f32, tone: Color32) -> egui::Mesh {
        let r = self.r;
        let inset = |y: f32| {
            let of = |d: f32, rad: f32| if d < rad { rad - (rad * rad - (rad - d) * (rad - d)).max(0.).sqrt() } else { 0. };
            of(y - r.top(), self.top).max(of(r.bottom() - y, self.bottom))
        };
        let mut m = egui::Mesh::with_texture(tex);
        for i in 0..=8u32 {
            let v = i as f32 / 8.;
            let yy = y + v * h;
            for x in [r.left() + inset(yy), r.right() - inset(yy)] {
                m.vertices.push(egui::epaint::Vertex { pos: pos2(x, yy), uv: pos2((x - r.left()) / THREAD.x, v), color: tone });
            }
            if i > 0 {
                let k = i * 2;
                m.indices.extend([k - 2, k - 1, k, k - 1, k, k + 1]);
            }
        }
        m
    }
}

/// A bar's soft shadow on the glass at `glass`: from its edge, 26 points.
fn bar_shadow(p: &egui::Painter, glass: Rect, top: bool) {
    const FALLS: [(f32, f32); 7] = [(0., 0.62), (0.12, 0.426), (0.23, 0.293), (0.38, 0.178), (0.58, 0.095), (0.77, 0.051), (1., 0.)];
    let black = |a: f32| Color32::from_black_alpha((a * 255.) as u8);
    for w in FALLS.windows(2) {
        let (a, b) = (w[0].0 * 26., w[1].0 * 26.);
        let (r, from, to) = if top {
            (area(glass.left(), glass.top() + a, glass.width(), b - a), w[0].1, w[1].1)
        } else {
            (area(glass.left(), glass.bottom() - b, glass.width(), b - a), w[1].1, w[0].1)
        };
        linear(p, r, black(from), black(to), true);
    }
}

impl App {
    /// The leather and the glass, made when first drawn and again for a screen of another scale.
    fn skin(&mut self, ctx: &egui::Context) {
        let big = ctx.pixels_per_point() > 1.3;
        if self.quick.skin.as_ref().is_none_or(|s| s.as_ref().is_some_and(|s| s.big != big)) {
            self.quick.skin = Some(Skin::new(ctx));
        }
    }
    /// The window was made see-through (main.rs): it can be the rounded one.
    pub fn see_through(&mut self) {
        self.quick.see_through = true;
    }
    /// Hidden while a game runs: the pictures go (they are made again when next drawn), and the
    /// memory they took is given back.
    fn rest(&mut self) {
        (self.quick.skin, self.quick.home_art, self.hero) = (None, None, None);
        self.land_tour();
        // (Its textures are egui's to free but for the live scenes': those only go while the window draws.)
        self.quick.cards_left.push(self.sky.card.clone());
        // (What the player moved on New Year's stays as it is until the next start.)
        self.sky = Sky { eve_moved: self.sky.eve_moved, ..Sky::default() };
        NEW_YEAR.with_borrow_mut(|n| *n = None);
        trim_memory();
        self.quick.trim_due = Some(std::time::Instant::now());
    }
    /// What was put to rest gives back its memory on the graphics card, with this picture of the window.
    fn free_cards(&mut self, ctx: &egui::Context) {
        self.quick.cards_left.retain(|card| card.leave(ctx));
    }
    fn worn(&self) -> Option<&Skin> {
        self.quick.skin.as_ref()?.as_ref()
    }
    /// Whether the window is the rounded one now: it was made see-through, the player did not
    /// choose plain edges, and it does not fill the screen.
    fn rounded(&self, ctx: &egui::Context) -> bool {
        self.quick.see_through && self.worn().is_some() && !ctx.input(|i| i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false))
    }
    /// The window in this frame, inside the `screen` Windows gave it.
    fn case(&self, ctx: &egui::Context, screen: Rect) -> Case {
        let round = self.rounded(ctx);
        let win = if round { screen.shrink(MARGIN) } else { screen };
        Case { win, top: top_height(win.height()), bottom: bar_height(win.height()), round, side: side_width(win.width()) }
    }
    /// A page's ground under its glass: the sunset out of focus, dark enough to read on. Then
    /// what the page's panels are made of.
    fn backdrop(&self, p: &egui::Painter, case: Case) -> Option<(egui::TextureId, Rect)> {
        let skin = self.worn()?;
        let whole = sunset_at(case.page());
        // On a rounded window the glass goes on a little behind the bars' inner corners.
        let glass = case.glass().expand2(vec2(0., if case.round { ROUND_IN } else { 0. }));
        p.image(skin.far.id(), glass, seen_through(whole, glass), Color32::WHITE);
        match LOOK.get() {
            Some(look) => look.lay(p, glass),
            None => {
                p.rect_filled(glass, 0., c::PAGE().gamma_multiply(PAGE_SHARE));
            }
        }
        Some((skin.frost.id(), whole))
    }
}
