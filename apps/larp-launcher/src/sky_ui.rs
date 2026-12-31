// The time of day in the window: which scene shows and when it changes, the menus' light or dark
// look that follows it, and the slider from a sun to a moon. The scenes themselves are `sky.rs`'s.

/// What the menus stand on now, for what is drawn without the launcher at hand ([`ground`], the
/// leather, the glass's sides). Set once a picture, by [`App::follow_sky`].
#[derive(Clone, Copy)]
struct Ground {
    light: sky::Menu,
    dark: sky::Menu,
    /// How far the page has gone over to the light look, 0 to 1.
    day: f32,
    /// How much of the page's words is seen: they fade out in one look and in again in the other.
    ink: f32,
    /// The page's words are the light look's.
    light_ink: bool,
    /// Where the page is across the window.
    page: [f32; 2],
    u: f32,
}

thread_local! {
    static LOOK: std::cell::Cell<Option<Ground>> = const { std::cell::Cell::new(None) };
}

fn solid(c: [f32; 3], share: f32) -> Color32 {
    let [r, g, b, a] = [c[0], c[1], c[2], share].map(|v| (v * 255.).round().clamp(0., 255.) as u8);
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

impl Ground {
    fn across(&self, x: f32) -> f32 {
        ((x - self.page[0]) / (self.page[1] - self.page[0]).max(1.)).clamp(0., 1.)
    }
    /// The shade over the blurred scene behind a page, at `x`.
    fn shade(&self, x: f32) -> Color32 {
        let t = self.across(x);
        solid(self.dark.veil, self.dark.shade(t)).lerp_to_gamma(solid(self.light.veil, self.light.shade(t)), self.day)
    }
    /// A panel's glass over the frosted scene, for one whose middle is at `x`: the page's shade is in it.
    fn glass(&self, x: f32) -> Color32 {
        let t = self.across(x);
        let [dark, light] = [&self.dark, &self.light].map(|m| {
            let (color, share) = m.panel(t);
            solid(color, share)
        });
        dark.lerp_to_gamma(light, self.day)
    }
    /// How much of a page is its own color at `x`, and that color.
    fn share(&self, x: f32) -> f32 {
        let t = self.across(x);
        let (a, b) = (self.dark.shade(t), self.light.shade(t));
        a + (b - a) * self.day
    }
    fn veil(&self) -> Color32 {
        solid(self.dark.veil, 1.).lerp_to_gamma(solid(self.light.veil, 1.), self.day)
    }
    /// The page's shade, laid over `r`: more of it at the left, down to its plain share at 60 % of the page.
    fn lay(&self, p: &egui::Painter, r: Rect) {
        let mid = (self.page[0] + (self.page[1] - self.page[0]) * 0.6).clamp(r.left(), r.right());
        // In a few steps: the share does not grow evenly.
        for i in 0..4 {
            let at = |i: i32| r.left() + (mid - r.left()) * i as f32 / 4.;
            linear(p, Rect::from_x_y_ranges(at(i)..=at(i + 1), r.y_range()), self.shade(at(i)), self.shade(at(i + 1)), false);
        }
        p.rect_filled(Rect::from_x_y_ranges(mid..=r.right(), r.y_range()), 0., self.shade(r.right()));
    }
}

/// The scene's light at `x` of the scene, 0 to 1, over the heights from `y0` to `y1` of it, as the leather takes it.
fn on_leather(blurs: &sky::Blurs, x: f32, y0: f32, y1: f32) -> Color32 {
    solid(blurs.beside(x, y0, y1), 1.).gamma_multiply(sky::leather())
}

/// What is drawn while this is held has the page's look: the light one by day. The bars and the side panel,
/// drawn without it, are always dark.
struct Lit(bool, f32);
impl Drop for Lit {
    fn drop(&mut self) {
        c::set_light(self.0);
        c::set_day(self.1);
    }
}
/// `theme`'s name in the middle of `r`, in letters of its own: a brush's, a tall sign's, heavy wide ones. In one color
/// it is plain; in two it goes from the first to the second, on a dimmer edge that goes the other way.
fn theme_name(p: &egui::Painter, r: Rect, theme: sky::Theme, [from, to]: [Color32; 2]) {
    let (font, apart, label) = match theme {
        sky::Theme::Original => (face("script", 13.5), 0., theme.name().to_owned()),
        sky::Theme::CyberNoir => (face("sign", 14.), 1.5, theme.name().to_uppercase()),
        sky::Theme::Icy => (face("black", 13.), 3., theme.name().to_uppercase()),
    };
    let laid = |by: f32| {
        let mut format = egui::TextFormat::simple(FontId::new(font.size * by, font.family.clone()), from);
        format.extra_letter_spacing = apart * by;
        if theme == sky::Theme::CyberNoir {
            format.coords = egui::epaint::text::VariationCoords::new([(b"wght", 700.), (b"wdth", 75.)]);
        }
        p.layout_job(egui::text::LayoutJob::single_section(label.clone(), format))
    };
    let mut plain = laid(1.);
    if plain.size().x > r.width() {
        plain = laid(r.width() / plain.size().x * 0.98);
    }
    // All three stand on the line the usual letters would.
    let line = |of: &egui::Galley| of.rows.first().and_then(|row| Some(row.pos.y + row.glyphs.first()?.pos.y)).unwrap_or_default();
    let usual = p.layout_no_wrap(theme.name().into(), face("semibold", 12.5), from);
    // (The space after the last letter is no part of the middle.)
    let at = pos2(r.center().x - (plain.size().x - apart) / 2., r.center().y - usual.size().y / 2. + line(&usual) - line(&plain));
    if from == to {
        p.galley(at, plain, from);
        return;
    }
    let dim = |color: Color32| Color32::BLACK.lerp_to_gamma(color, 0.6);
    for (by, from, to) in [(vec2(1., 1.), dim(to), dim(from)), (vec2(0., 0.), from, to)] {
        let mut made = plain.clone();
        let of = std::sync::Arc::make_mut(&mut made);
        let wide = of.rect.width().max(1.);
        for placed in &mut of.rows {
            let left = placed.pos.x;
            let look = &mut std::sync::Arc::make_mut(&mut placed.row).visuals;
            for v in &mut look.mesh.vertices[look.glyph_vertex_range.clone()] {
                v.color = from.lerp_to_gamma(to, ((left + v.pos.x) / wide).clamp(0., 1.));
            }
        }
        p.galley(at + by, made, from);
    }
}
/// The page's look, for what opens over it.
fn page_look() -> Lit {
    let was = Lit(c::light(), c::day());
    c::set_light(LOOK.get().is_some_and(|l| l.light_ink));
    c::set_day(0.);
    was
}
/// The dark look, for what is dark by day too.
fn dark_look() -> Lit {
    let was = Lit(c::light(), c::day());
    c::set_light(false);
    c::set_day(0.);
    was
}
/// The words in what opens over the page (under [`page_look`]), `come` of the way in: egui's own parts in that
/// look, and all of it fading as the look changes. Its ground does not fade.
fn page_words(ui: &mut egui::Ui, come: f32) {
    if c::light() {
        dress(ui.style_mut());
    }
    ui.set_opacity(come * LOOK.get().map_or(1., |l| l.ink));
}


/// One way from a scene to another: from where, to where, since when, and how long, in seconds.
#[derive(Clone, Copy)]
struct Glide {
    from: f32,
    way: f32,
    at: f64,
    secs: f32,
}

/// The sky shown to change, once: the way goes on from the classic sunset, forward through the day, and
/// slows down to land where the clock is.
#[derive(Default)]
struct Tour {
    /// How long it has gone on, in seconds: only while it is seen, and never a leap.
    secs: f32,
    /// The time of the picture it last moved in.
    last: Option<f64>,
}

impl Tour {
    /// Stages a second on the way, how long it takes to get to that, and to come to rest from it.
    const PACE: f32 = 1. / 3.;
    const START: f32 = 6.;
    const LAND: f32 = 7.;
    /// A picture of it this often, in seconds: at its pace the steps are too small to see.
    const STEP: f64 = 0.04;

    /// How far it is to the clock's place: a day more where that is so near that nothing would be seen.
    fn whole(to: f32) -> f32 {
        let way = (to - sky::CLASSIC).rem_euclid(sky::STAGES as f32);
        if way < 3. { way + sky::STAGES as f32 } else { way }
    }
    /// How far it has come after `secs` of a way `whole` long; and whether that is all of it.
    fn way(secs: f32, whole: f32) -> (f32, bool) {
        // Its speed grows with the cube of the time: for the first seconds it barely moves. At the end what
        // is left shrinks with the cube of the time left, down to nothing.
        let (up, down) = (Self::PACE * Self::START / 4., Self::PACE * Self::LAND / 3.);
        let on = Self::START + (whole - up - down).max(0.) / Self::PACE;
        if secs < Self::START {
            (up * (secs / Self::START).powi(4), false)
        } else if secs < on {
            (up + (secs - Self::START) * Self::PACE, false)
        } else {
            let left = 1. - (secs - on) / Self::LAND;
            (whole - down * left.max(0.).powi(3), left <= 0.)
        }
    }
}

impl Sky {
    /// What the window's case is made of beside the paint that shows; for a moment after another paint, between
    /// the two, as the car is. (To and from black at once: that is another leather, not another color of it.)
    fn dash(&self, ctx: &egui::Context) -> Option<paint::Dash> {
        let to = self.paint.dash();
        let Some((was, at)) = self.paint_was else { return to };
        let x = blend(since(ctx, at, 0.25));
        match (was.dash(), &to) {
            (Some(from), Some(to)) if x < 1. => Some(from.toward(to, x)),
            _ => to,
        }
    }
}

#[derive(Default)]
struct Sky {
    painter: sky::Painter,
    /// The live scenes on the still picture, once Home was seen; and the frame Home last asked for them in.
    stage: Option<crate::alive::Stage>,
    /// The graphics card's end of them.
    card: std::sync::Arc<crate::scene_gl::Card>,
    home_live: Option<u64>,
    /// Whether they can play (this theme's whole picture, with motion, on a card that can), and whether they were
    /// asked to in this frame.
    can_play: bool,
    plays: bool,
    /// The place in the day that shows, and the one it is going to. None: nothing was shown yet.
    u: f32,
    want: Option<f32>,
    glide: Option<Glide>,
    /// Taken from a morning scene to somewhere on the slider: that scene melts away.
    melt: Option<(sky::Moment, f64)>,
    /// The slider is being dragged.
    held: bool,
    /// The scene asked for last, and whether at half its size.
    asked: Option<(sky::Moment, bool, bool)>,
    /// The theme a picture of the row has the pointer or the keys on, in this frame; the one that has had them,
    /// since when; the one shown in the chosen one's place meanwhile; and the one whose picture is still awaited.
    hover: Option<sky::Theme>,
    preview: Option<(sky::Theme, f64)>,
    previewed: Option<sky::Theme>,
    loading: Option<sky::Theme>,
    /// The theme of the picture that shows, and its paint.
    drawn: Option<sky::Theme>,
    drawn_paint: Option<paint::Paint>,
    /// The picture before it while it fades out: since when, and for how long.
    old: Option<(egui::TextureHandle, f64, f32)>,
    /// The paint that shows, on the car and on the window's case: the one chosen, or the one the pointer or the
    /// keys are on; that one in this frame, and since when.
    paint: paint::Paint,
    /// The paint the case last had, the one it had before and since when: its colors go from that to this.
    paint_shown: Option<paint::Paint>,
    paint_was: Option<(paint::Paint, f64)>,
    /// The theme whose accent the menus last had, and the one before it with the time it was left.
    accent: Option<u8>,
    accent_was: Option<(u8, f64)>,
    paint_hover: Option<paint::Paint>,
    paint_preview: Option<(paint::Paint, f64)>,
    /// The samples; New Year's night with its car in a paint; the paint of the small pictures, and another being made.
    drops: [Option<egui::TextureHandle>; 6],
    eve_car: Option<(paint::Paint, Option<egui::TextureHandle>)>,
    picks_in: paint::Paint,
    picks_next: Option<(paint::Paint, Receiver<[egui::ColorImage; 3]>)>,
    lost: u8,
    /// The finished scene. None at the classic sunset: Home has that painting already.
    scene: Option<egui::TextureHandle>,
    blurs: Option<sky::Blurs>,
    /// Counts the scenes shown: another number, another scene.
    number: u64,
    /// It is New Year's: it stands at night, with fireworks, until the player moves it.
    eve: bool,
    /// When the player last moved it on New Year's, and how many changes had been written down before they first
    /// did: until it is night again ([`EVE_BACK`]), what they chose shows.
    eve_moved: Option<(f64, usize)>,
    /// When it was last looked whether it is New Year's.
    eve_seen: Option<f64>,
    /// How much of the Original's New Year's night painting showed last, and how that much of it goes out over
    /// another theme: since when, for how long.
    eve_over: f32,
    eve_leaves: Option<(f64, f32, f32)>,
    /// Every scene is offered on Tools, not only the slider.
    all: bool,
    picks: [Option<egui::TextureHandle>; 3],
    tour: Option<Tour>,
    /// Whether anything moves, where that is not as Windows says.
    moves: Option<bool>,
}

impl Sky {
    /// The light on the side panel, in its upper part and its lower one, and how much of it is laid on.
    fn panel_light(&self) -> ([Color32; 2], f32) {
        (sky::panel_light(self.u).map(|c| solid(c, 1.)), sky::panel_share())
    }
}

/// The hour of the PC's clock, 0 to 24, to the minute.
fn hour_now() -> f32 {
    use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetLocalTime};
    // SAFETY: plain numbers, written by the call.
    let mut t: SYSTEMTIME = unsafe { std::mem::zeroed() };
    // SAFETY: as above; `t` outlives the call.
    unsafe { GetLocalTime(&raw mut t) };
    f32::from(t.wHour) + f32::from(t.wMinute) / 60.
}

impl App {
    /// The hours of the sunrise and the sunset the clock goes by.
    fn sun_hours(&self) -> (f32, f32) {
        (sky::hour_of(self.s.get("sky_rise"), sky::RISES, 6.5), sky::hour_of(self.s.get("sky_set"), sky::SETS, 18.))
    }
    /// Where in the day the choices say it is.
    fn sky_wanted(&self) -> f32 {
        self.sky_own()
    }
    /// The same, for the slider and the small pictures: they always say what shows. (On New Year's that is night,
    /// until the player moves it: eve.rs.)
    fn sky_own(&self) -> f32 {
        if self.sky.tour.is_some() {
            self.sky.u
        } else if self.sky.eve_holds() {
            sky::NIGHT
        } else if self.clock_on() {
            self.clock_place()
        } else {
            sky::chosen(self.s.get("sky"))
        }
    }

    /// Once a picture, before anything of the window is drawn: goes on toward the scene chosen, has
    /// it drawn when it changed, and gives it to Home, to the glass and to the leather. At rest it asks for nothing.
    fn follow_sky(&mut self, ctx: &egui::Context, page: Rect) {
        let now = ctx.input(|i| i.time);
        if cfg!(not(test)) {
            self.sky.look_at_eve(ctx, now);
        }
        let touring = self.step_tour(ctx, now);
        let (want, clock) = (self.sky_wanted(), self.clock_on());
        // The theme chosen is the menus'; one under the pointer shows behind them after a moment, without its live
        // scenes, until the pointer leaves or it is chosen.
        let chosen = sky::Theme::of(self.s.get("sky_theme"));
        sky::set_theme(chosen);
        c::set_accent(chosen as u8);
        // Another theme chosen: the menus' accent goes over to its own as long as the picture does.
        if self.sky.accent.is_some_and(|a| a != chosen as u8) {
            self.sky.accent_was = self.sky.accent.map(|a| (a, now));
        }
        self.sky.accent = Some(chosen as u8);
        let left = self.sky.accent_was.map_or(0., |(_, at)| 1. - blend(since(ctx, at, 0.40)));
        if left <= 0. {
            self.sky.accent_was = None;
        }
        c::set_accent_from(self.sky.accent_was.map_or(0, |a| a.0), left);
        let motion = self.s.on("live_scenes") && system::animations();
        let painted = paint::Paint::of(self.s.get("sky_paint"));
        let sky = &mut self.sky;
        // The paint chosen, or after a moment the one under the pointer: on the car, with its light and its live scenes
        // as they are, and on the case. On New Year's night too.
        let hover = sky.paint_hover.take().filter(|p| *p != painted);
        sky.paint_preview = hover.map(|p| (p, sky.paint_preview.filter(|was| was.0 == p).map_or(now, |was| was.1)));
        sky.paint = match sky.paint_preview {
            // (From one sample to the next at once: the pointer is choosing.)
            Some((p, since)) if now - since >= 0.12 || sky.paint != painted => p,
            Some(_) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
                painted
            }
            None => painted,
        };
        if sky.paint_shown != Some(sky.paint) {
            (sky.paint_was, sky.paint_shown) = (sky.paint_shown.map(|p| (p, now)), Some(sky.paint));
        }
        let hover = sky.hover.take().filter(|t| *t != chosen);
        sky.preview = hover.map(|t| (t, sky.preview.filter(|p| p.0 == t).map_or(now, |p| p.1)));
        sky.previewed = sky.preview.filter(|p| now - p.1 >= 0.15).map(|p| p.0);
        if sky.preview.is_some() && sky.previewed.is_none() {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }
        let shown = sky.previewed.unwrap_or(chosen);
        let held = std::mem::take(&mut sky.held);
        match sky.want {
            None => sky.u = want,
            Some(was) if held => {
                if was != want || sky.glide.is_some() {
                    (sky.u, sky.glide) = (want, None);
                }
            }
            Some(was) if was != want => {
                // A scene chosen is gone to along the slider, from daylight to the night through the sunset; the
                // clock, and what ends a tour, the shorter way round.
                let n = sky::STAGES as f32;
                let way = if clock || touring.is_some() { (want - sky.u + n / 2.).rem_euclid(n) - n / 2. } else { sky::slider_place(want) - sky::slider_place(sky.u) };
                sky.melt = None;
                if clock && way.abs() < 0.3 {
                    // The clock goes on in steps too small to see, and not one that would show nothing.
                    if way.abs() >= 0.01 {
                        sky.u = want;
                    }
                } else if system::animations() {
                    sky.glide = Some(Glide { from: sky.u, way, at: now, secs: (0.5 + way.abs() * 0.33).min(2.6) });
                } else {
                    sky.u = want;
                }
            }
            _ => {}
        }
        sky.want = Some(want);
        if let Some(g) = sky.glide {
            let x = (((now - g.at) as f32) / g.secs).clamp(0., 1.);
            let e = if x < 0.5 { 4. * x * x * x } else { 1. - (2. - 2. * x).powi(3) / 2. };
            if x < 1. {
                sky.u = (g.from + g.way * e).rem_euclid(sky::STAGES as f32);
            } else {
                (sky.u, sky.glide) = (want, None);
            }
        }
        let mut moment = sky::Moment { paint: sky.paint, ..sky::at_of(shown, sky.u) };
        if let Some((from, since)) = sky.melt {
            let x = ((now - since) / 0.45).clamp(0., 1.) as f32;
            if x < 1. {
                moment = from.toward(&moment, x * x * (3. - 2. * x));
            } else {
                sky.melt = None;
            }
        }
        let going = sky.glide.is_some() || sky.melt.is_some();
        // (Out of focus behind a page, half its size is as good; on Home it is seen.)
        let half = going || held || (touring.is_some() && self.page != 6);
        // The chosen theme's whole picture is the live scenes': it gets the plate, and is played on where they are on.
        // (New Year's own night painting, where it hides all of that one, plays by itself.)
        let staged = cfg!(not(test)) && !(sky.eve && eve_painting(chosen, sky.u) >= 1.) && shown == chosen;
        let live = staged && motion && !half;
        if sky.asked != Some((moment, half, live)) && sky.lost < 3 {
            let ctx = ctx.clone();
            sky.painter.ask(moment, sky.u, half, live, move || ctx.request_repaint());
            sky.asked = Some((moment, half, live));
        }
        // The first scene is waited for: the window does not open on another one.
        let first = sky.blurs.is_none() && sky.lost == 0;
        if let Some(drawn) = sky.painter.take(first.then_some(std::time::Duration::from_secs(3))) {
            // A whole picture goes to the live scenes, which put the plate on it and show it; one that is still
            // changing, or another night's, is shown from here.
            // Another theme or paint: the old picture fades out over the new one.
            let (theme, paint) = (sky.drawn.is_some_and(|d| d != drawn.moment.theme), sky.drawn_paint.is_some_and(|d| d != drawn.moment.paint));
            if (theme || paint) && drawn.scene.is_some() && let Some(old) = sky.scene.take() {
                sky.old = Some((old, now, if theme { 0.40 } else { 0.25 }));
                ctx.request_repaint();
            }
            sky.drawn_paint = Some(drawn.moment.paint);
            sky.drawn = Some(drawn.moment.theme);
            sky.scene = drawn.scene.map(|mut p| {
                let whole = staged && drawn.moment.theme == chosen && [p.w, p.h] == [crate::coast::W, crate::coast::H];
                // A theme looked at before it is chosen, or a time still going on, is not the live scenes': its car
                // gets the plate here.
                if !whole {
                    crate::alive::plate(&mut p.rgb, [p.w, p.h], drawn.moment.theme, drawn.u);
                }
                let image = || egui::ColorImage::from_rgb([p.w, p.h], &p.rgb);
                let options = crate::alive::OPTIONS;
                let picture = match sky.scene.take() {
                    Some(mut kept) => {
                        if !whole {
                            kept.set(image(), options);
                        }
                        kept
                    }
                    None => ctx.load_texture("sky", image(), options),
                };
                if whole {
                    let stage = sky.stage.get_or_insert_with(|| {
                        let ctx = ctx.clone();
                        // (Not `request_repaint`: egui draws two frames for each of those.)
                        crate::alive::Stage::new(move || ctx.request_repaint_after(std::time::Duration::from_millis(1)), sky.card.clone())
                    });
                    stage.base(p.rgb, drawn.moment, drawn.u, picture.clone());
                } else if let Some(stage) = &sky.stage {
                    stage.still();
                }
                picture
            });
            sky.blurs = Some(drawn.blurs);
            sky.number += 1;
            sky.lost = 0;
        } else if sky.painter.lost() {
            // Its thread had just gone to rest: asked again. A picture that cannot be read leaves the sunset as it is.
            (sky.asked, sky.lost) = (None, sky.lost + 1);
            ctx.request_repaint();
        }
        if going {
            ctx.request_repaint();
        } else if touring.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(Tour::STEP));
        } else if sky.painter.waiting() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        } else if clock {
            ctx.request_repaint_after(std::time::Duration::from_secs(60));
        }
        // What lives in the painting, as far as it suits the hour.
        let (scene, [birds, glint, day]) = (sky.scene.clone(), sky::life(sky.u));
        // Home asked for its live scenes in the last frame: they play on. They bring their own birds, glints and
        // exhaust, so the picture's own are off, or they would show twice.
        let playing = sky.home_live.take().is_some_and(|frame| frame + 1 >= ctx.cumulative_frame_nr());
        let live = sky.stage.as_ref().filter(|_| playing && staged).is_some_and(|stage| {
            stage.play(motion);
            motion
        });
        (sky.can_play, sky.plays) = (staged && motion && sky.stage.is_some() && !sky.card.lost(), live);
        // The card draws their next frame into the picture, among this frame's own drawing; at rest it lets
        // their drawings go.
        if let Some(picture) = sky.scene.as_ref().filter(|_| live || sky.card.resting()) {
            sky.card.paint(ctx, picture.id());
        }
        // A theme's picture is awaited while another's still shows.
        sky.loading = Some(shown).filter(|t| sky.drawn.is_some_and(|d| d != *t));
        // The picture's own moving parts are the coast's, and only where the live scenes are not there to bring theirs.
        let coast = if sky.drawn.unwrap_or(shown) == sky::Theme::Original { 1. } else { 0. };
        let own = if sky.stage.is_some() || cfg!(not(test)) { 0. } else { coast };
        if let Some(Some(hero)) = &mut self.hero {
            hero.set_picture(scene);
            (hero.tuning.birds_seen, hero.tuning.glint, hero.tuning.shadows, hero.tuning.smoke, hero.tuning.heat) = (birds * own, glint * own, day * coast, 1.5 * day * own, 3.2 * coast);
        }
        if let (Some(Some(skin)), Some(blurs)) = (&mut self.quick.skin, &self.sky.blurs) {
            skin.wear(blurs, self.sky.number);
        }
        // The menus: one change, with a short fade.
        let sky = &mut self.sky;
        // Dark words on a light page are drawn as they are; light words on a dark one a little stronger, as
        // egui does for its dark look. One atlas serves the page and the bars: the page's look decides, and
        // it changes while the page's words are faded out.
        let strong = egui::epaint::FontColorTransferFunction::DARK_MODE_DEFAULT;
        let words = if LOOK.get().is_some_and(|l| l.light_ink) { egui::epaint::FontColorTransferFunction::Gamma(0.8) } else { strong };
        if ctx.global_style().visuals.text_options.color_transfer_function != words {
            ctx.all_styles_mut(|s| s.visuals.text_options.color_transfer_function = words);
        }
        // One glass the whole day, under light words: it changes with the scene, and nothing of it is timed.
        let _ = touring;
        let menu = sky::menu(sky.u);
        LOOK.set(Some(Ground { light: menu, dark: menu, day: 0., ink: 1., light_ink: false, page: [page.left(), page.right()], u: sky.u }));
    }

    /// Goes on with the sky's one tour: whether it is under way, and has all but come to rest. Once it
    /// lands the clock is followed, from the very scene it landed on.
    fn step_tour(&mut self, ctx: &egui::Context, now: f64) -> Option<bool> {
        let to = self.clock_place();
        let tour = self.sky.tour.as_mut()?;
        let since = now - *tour.last.get_or_insert(now);
        if since >= Tour::STEP * 0.9 {
            // A window that was away, or a slow picture, does not make it leap.
            tour.secs += since.min(0.1) as f32;
            tour.last = Some(now);
        }
        let whole = Tour::whole(to);
        let (way, landed) = Tour::way(tour.secs, whole);
        // (Closed or put away on its way, it is over: the clock is what it was to end with.)
        if landed || self.sky.eve || ctx.input(|i| i.viewport().close_requested()) {
            self.land_tour();
            return None;
        }
        let sky = &mut self.sky;
        sky.u = (sky::CLASSIC + way).rem_euclid(sky::STAGES as f32);
        (sky.want, sky.glide) = (Some(sky.u), None);
        Some(whole - way < 0.02)
    }
    fn land_tour(&mut self) {
        if self.sky.tour.take().is_some() {
            self.s.set("sky_clock", "on");
            if !self.sky.eve {
                self.sky.u = self.clock_place();
                self.sky.want = Some(self.sky.u);
            }
        }
    }

    /// The page is drawn in the light look or the dark one from here on, until [`Self::page_done`]. The bars are always dark.
    fn page_begins(&self, ui: &mut egui::Ui) {
        let Some(look) = LOOK.get() else { return };
        if look.light_ink {
            c::set_light(true);
            dress(ui.style_mut());
        }
        if look.ink < 1. {
            ui.set_opacity(look.ink);
        }
        c::set_day(sky::day(look.u));
    }
    fn page_done(&self, ui: &mut egui::Ui) {
        if c::light() {
            c::set_light(false);
            dress(ui.style_mut());
        }
        c::set_day(0.);
        ui.set_opacity(1.);
    }

    // ---- choosing it ----

    /// A place in the day chosen by hand: the clock is not followed any more.
    fn choose_sky(&mut self, u: f32) {
        self.s.set("sky", sky::chosen_text(u));
        self.s.set("sky_clock", "off");
        self.eve_moves();
        self.end_tour();
    }

    // ---- shown once ----

    /// A tab was opened with a press. The first one ever sets the sky going: from the classic sunset on through
    /// the day, to the scene of this hour, where the clock takes over.
    fn begin_tour(&mut self) {
        // (New Year's night has the sky to itself: the first tab after it, then.)
        if self.s.on("sky_seen") || self.sky.eve {
            return;
        }
        self.s.set("sky_seen", "on");
        // Without Windows' animations nothing moves, and the sunset stays. Nor where a time was chosen already.
        if self.sky.moves.unwrap_or_else(system::animations) && !self.s.on("sky_clock") && sky::chosen(self.s.get("sky")) == sky::CLASSIC {
            self.sky.tour = Some(Tour::default());
        }
    }
    /// A time was chosen by hand: it holds, and there is nothing left to show.
    fn end_tour(&mut self) {
        self.sky.tour = None;
        self.s.set("sky_seen", "on");
    }
    /// Where the clock says it is in the day.
    fn clock_place(&self) -> f32 {
        let (rise, set) = self.sun_hours();
        sky::place(hour_now(), rise, set)
    }
    /// The button on the side panel, `r` across: a brush, as its card has the theme and the car's paint beside
    /// the time of day. It glows while the sky is shown to change. True when pressed.
    fn sky_button(&self, ui: &egui::Ui, r: Rect) -> bool {
        let res = hit(ui, r, "sky_button").on_hover_text(self.tr("Tema", "Tema", "Theme"));
        let (p, at, over) = (ui.painter(), r.center(), ease_hover(&res));
        let open = self.quick.pop == Some(Pop::Sky);
        let gold = OPEN_GOLD;
        if let Some(tour) = &self.sky.tour {
            let breath = 0.72 + 0.28 * (tour.secs * 2.2).sin();
            // It comes in over a moment, as the sky's own way does.
            let seen = (tour.secs / 3.).min(1.) * breath;
            for (wide, share) in [(17., 0.05), (14., 0.07), (11.5, 0.09), (9., 0.11)] {
                p.circle_filled(at, wide, gold.gamma_multiply(share * seen));
            }
        }
        let rest = if open { gold } else { c::TEXT().lerp_to_gamma(c::WHITE, over) };
        let tone = if self.sky.tour.is_some() { rest.lerp_to_gamma(gold, 0.6) } else { rest };
        // A palette, as the Theme row on Tools has.
        center(p, at, "\u{e790}", icon(SIGN), tone);
        res.clicked()
    }
    /// The nearest scene's name in the window's language.
    fn scene_name(&self, i: usize) -> &'static str {
        match i {
            0 => self.tr("Mediodía", "Meio-dia", "Midday"),
            1 => self.tr("Tarde", "Tarde", "Afternoon"),
            2 => self.tr("Hora dorada", "Hora dourada", "Golden hour"),
            3 => self.tr("Luz ámbar", "Luz âmbar", "Amber light"),
            // (Each theme has its own sunset.)
            4 => match sky::theme() {
                sky::Theme::Original => self.tr("Atardecer clásico", "Pôr do sol clássico", "Classic sunset"),
                sky::Theme::CyberNoir => self.tr("Atardecer rojo", "Pôr do sol vermelho", "Red sunset"),
                sky::Theme::Icy => self.tr("Atardecer alpino", "Pôr do sol alpino", "Alpine sunset"),
            },
            5 => self.tr("Última luz", "Última luz", "Last light"),
            6 => self.tr("Arrebol", "Arrebol", "Afterglow"),
            7 => self.tr("Crepúsculo", "Crepúsculo", "Dusk"),
            8 => self.tr("Hora azul", "Hora azul", "Blue hour"),
            9 => self.tr("Anochecer", "Anoitecer", "Nightfall"),
            10 => self.tr("Noche", "Noite", "Night"),
            11 => self.tr("Luz de luna", "Luar", "Moonlight"),
            12 => self.tr("Madrugada", "Madrugada", "Small hours"),
            13 => self.tr("Primera luz", "Primeira luz", "First light"),
            14 => self.tr("Amanecer", "Nascer do sol", "Sunrise"),
            _ => self.tr("Mañana", "Manhã", "Morning"),
        }
    }
    /// The name of the scene chosen, or of the one the clock is at.
    fn sky_says(&self) -> &'static str {
        self.scene_name(sky::stage(self.sky_own()))
    }
    /// An hour as the window's language writes it.
    fn hour_says(&self, hour: f32) -> String {
        let text = sky::hour_text(hour);
        if self.lang != Lang::En {
            return text;
        }
        format!("{} {}", sky::hour_text(if hour < 1. { hour + 12. } else if hour >= 13. { hour - 12. } else { hour }), if hour < 12. { "AM" } else { "PM" })
    }

    /// The slider of the whole day, across `r` (44 high, and its sun 14 under that): from the Small hours at its
    /// left moon round to Moonlight at its right one, every scene at a place of its own. Dragged, pressed
    /// anywhere on it, or moved with the arrow keys; the moons go to its ends, and the sun under its rail to midday.
    fn sky_slider(&mut self, ui: &egui::Ui, r: Rect) {
        let p = ui.painter().clone();
        let cy = r.center().y;
        let (early, late) = (area(r.left(), cy - 16., 32., 32.), area(r.right() - 32., cy - 16., 32., 32.));
        let rail = Rect::from_center_size(pos2((early.right() + late.left()) / 2., cy), vec2(late.left() - early.right() - 24., 10.));
        let x_of = |place: f32| rail.left() + rail.width() * place / sky::STEPS;
        let res = ui.interact(rail.expand2(vec2(12., 16.)), ui.scope_id().with("sky_rail"), Sense::click_and_drag());
        // (After the rail: they are over its edges.)
        let noon = Rect::from_center_size(pos2(x_of(sky::slider_place(0.)), cy + 25.), vec2(26., 24.));
        let (a, b, sun) = (hit(ui, early, "sky_early"), hit(ui, late, "sky_moon"), hit(ui, noon, "sky_sun"));
        let pale = Color32::from_rgb(233, 236, 246);
        moon_sign(&p, early.center(), 7.5 * (1. + 0.1 * ease_hover(&a)), pale.gamma_multiply(0.8));
        moon_sign(&p, late.center(), 8.5 * (1. + 0.1 * ease_hover(&b)), pale);
        sun_sign(&p, noon.center(), 0.72 * (1. + 0.12 * ease_hover(&sun)), Color32::from_rgb(255, 188, 84));
        for (res, scene) in [(a, sky::FIRST), (b, sky::LAST), (sun, 0.)] {
            if res.on_hover_text(self.scene_name(scene as usize)).clicked() {
                self.choose_sky(scene);
            }
        }
        let at = |x: f32| ((x - rail.left()) / rail.width()).clamp(0., 1.) * sky::STEPS;
        let mut u = self.sky_own();
        if (res.dragged() || res.is_pointer_button_down_on() || res.clicked()) && let Some(pt) = res.interact_pointer_pos() {
            let to = at(pt.x);
            // It settles on a scene when let go of near one.
            let to = sky::slider_scene(if (to - to.round()).abs() < 0.09 { to.round() } else { to });
            if to != u || self.clock_on() || self.sky.tour.is_some() {
                self.choose_sky(to);
            }
            // (A press alone is gone to; under a drag the light keeps up with the hand.)
            (u, self.sky.held) = (self.sky_own(), res.dragged());
            if !res.has_focus() {
                res.request_focus();
            }
        }
        if res.has_focus() {
            ui.memory_mut(|m| m.set_focus_lock_filter(res.id, egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() }));
            let step = ui.input(|i| {
                let n = |k| i.num_presses(k) as f32;
                (n(egui::Key::ArrowRight) + n(egui::Key::ArrowUp) - n(egui::Key::ArrowLeft) - n(egui::Key::ArrowDown)) * if i.modifiers.shift { 1. } else { 0.25 }
            });
            let end = ui.input(|i| if i.key_pressed(egui::Key::Home) { Some(0.) } else if i.key_pressed(egui::Key::End) { Some(sky::STEPS) } else { None });
            if step != 0. || end.is_some() {
                self.choose_sky(sky::slider_scene(end.unwrap_or(sky::slider_place(u) + step)));
                u = self.sky_own();
            }
        }
        if res.gained_focus() {
            res.scroll_to_me(None);
        }
        let name = self.sky_says();
        res.widget_info(|| {
            let mut info = egui::WidgetInfo::slider(true, f64::from(sky::slider_place(u)), self.tr("Hora del día", "Hora do dia", "Time of day"));
            info.current_text_value = Some(name.to_owned());
            info
        });
        // Its colors are the skies'.
        let mut m = egui::Mesh::default();
        let colors = sky::rail().map(|k| solid(k, 1.));
        for (i, color) in colors.iter().enumerate() {
            let x = x_of(i as f32);
            m.colored_vertex(pos2(x, rail.top()), *color);
            m.colored_vertex(pos2(x, rail.bottom()), *color);
            if i > 0 {
                let k = i as u32 * 2;
                m.add_triangle(k - 2, k - 1, k);
                m.add_triangle(k - 1, k, k + 1);
            }
        }
        for (x, color, side) in [(rail.left(), colors[0], -1.), (rail.right(), colors[colors.len() - 1], 1.)] {
            // Its round ends.
            let end = p.with_clip_rect(p.clip_rect().intersect(if side < 0. { Rect::everything_left_of(x) } else { Rect::everything_right_of(x) }));
            end.circle_filled(pos2(x, cy), rail.height() / 2., color);
        }
        p.add(m);
        p.rect_stroke(rail.expand2(vec2(5., 0.)), 5., Stroke::new(1., Color32::from_white_alpha(46)), StrokeKind::Inside);
        // The knob glides to where the rail was pressed.
        let place = ui.ctx().animate_value_with_time(res.id.with("place"), sky::slider_place(u), if res.dragged() { 0. } else { span(0.18) });
        for i in 0..sky::STAGES {
            // The classic sunset, where it begins, has the mark of the launcher's own color.
            let (scene, x) = ((i + sky::FIRST as usize) % sky::STAGES, x_of(i as f32));
            if scene == sky::CLASSIC as usize {
                p.vline(x, cy + 10.0..=cy + 18., Stroke::new(2., c::CORAL()));
            } else if scene != 0 {
                p.vline(x, cy + 12.0..=cy + 17., Stroke::new(1.2, c::SUB().gamma_multiply(if scene == sky::stage(u) { 1. } else { 0.5 })));
            }
        }
        let at = pos2(x_of(place), cy);
        let grown = ui.ctx().animate_bool_with_time(res.id.with("held"), res.hovered() || res.dragged(), 0.12);
        let ease = |x: f32| { let x = x.clamp(0., 1.); x * x * (3. - 2. * x) };
        let night = ease((place - 8.7) / 3.).max(ease((2.2 - place) / 1.6));
        p.circle_filled(at + vec2(0., 1.), 12.5 + grown, Color32::from_black_alpha(60));
        p.circle_filled(at, 11. + grown, Color32::WHITE);
        p.circle_filled(at, 8.5 + grown, Color32::from_rgb(255, 178, 70).lerp_to_gamma(Color32::from_rgb(214, 219, 236), night));
        if night > 0. {
            moon_sign(&p, at, 5.5, Color32::from_rgb(52, 52, 110).gamma_multiply(night));
        }
        if res.has_focus() && ui.input(|i| !i.pointer.any_down()) {
            p.rect_stroke(rail.expand2(vec2(14., 15.)), 14., Stroke::new(1.5, c::FOCUS()), StrokeKind::Inside);
        }
    }

    /// Small pictures of `scenes` beside each other in `r`, `n` to a row, the one that shows marked; with `named`, each over its name.
    fn sky_picks(&mut self, ui: &egui::Ui, r: Rect, scenes: impl Iterator<Item = usize>, n: usize, named: bool) {
        let texture = self.picks_of(ui.ctx(), sky::theme());
        let now = sky::stage(self.sky_own());
        let (wide, tall) = pick_size(r.width(), n);
        for (k, i) in scenes.enumerate() {
            let at = area(r.left() + (k % n) as f32 * (wide + 8.), r.top() + (k / n) as f32 * (tall + if named { 24. } else { 8. }), wide, tall);
            let name = self.scene_name(i);
            let mut res = hit(ui, if named { at.with_max_y(at.bottom() + 20.) } else { at }, ("sky_pick", i));
            if !named {
                res = res.on_hover_text(name);
            }
            res.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, i == now, name));
            let from = pos2((i % 4) as f32 / 4., (i / 4) as f32 / 4.);
            // A little in from its edges: its neighbors do not show.
            let uv = Rect::from_min_size(from, vec2(0.25, 0.25)).shrink(0.002);
            let from = crate::rtl::mark(ui.painter());
            ui.painter().add(egui::epaint::RectShape::filled(at, 6., Color32::WHITE).with_texture(texture, uv));
            crate::rtl::keep(ui.painter(), from, at, false);
            let (line, color) = if i == now { (2., c::CORAL()) } else { (1., c::INK().gamma_multiply(0.18 + 0.5 * ease_hover(&res))) };
            ui.painter().rect_stroke(if i == now { at.expand(2.) } else { at }, 7., Stroke::new(line, color), StrokeKind::Inside);
            if named {
                fit(ui.painter(), area(at.left(), at.bottom() + 2., wide, 18.), Align2::CENTER_CENTER, name, face("semibold", 11.5), if i == now { c::INK() } else { c::SUB() });
            }
            if res.clicked() {
                self.choose_sky(i as f32);
            }
        }
    }

    /// A theme's small pictures, unpacked once, with the car in its paint.
    fn picks_of(&mut self, ctx: &egui::Context, theme: sky::Theme) -> egui::TextureId {
        let options = egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR };
        let sky = &mut self.sky;
        if sky.picks.iter().all(Option::is_none) {
            (sky.picks_in, sky.picks_next) = (sky.paint, None);
        } else if sky.picks_in != sky.paint {
            // Another paint: all three are made on a thread of their own, and the old ones show meanwhile.
            if sky.picks_next.as_ref().is_none_or(|(p, _)| *p != sky.paint) {
                let (to, done) = channel();
                let (paint, ctx) = (sky.paint, ctx.clone());
                std::thread::spawn(move || {
                    let _ = to.send(sky::Theme::ALL.map(|theme| picks_in(theme, paint)));
                    ctx.request_repaint();
                });
                sky.picks_next = Some((paint, done));
            }
            if let Some(all) = sky.picks_next.as_ref().and_then(|(_, done)| done.try_recv().ok()) {
                for (kept, im) in sky.picks.iter_mut().zip(all) {
                    if let Some(kept) = kept {
                        kept.set(im, options);
                    }
                }
                (sky.picks_in, sky.picks_next) = (sky.paint, None);
            }
        }
        let paint = sky.picks_in;
        sky.picks[theme as usize].get_or_insert_with(|| ctx.load_texture(format!("sky picks {}", theme.key()), picks_in(theme, paint), options)).id()
    }
    /// New Year's night has a picture of its own: its car gets the paint too, before it is shown.
    fn paint_eve(&mut self, ctx: &egui::Context, scrims: lumegx_hero::Scrims) {
        let paint = self.sky.paint;
        if self.sky.eve_car.as_ref().map_or(paint::Paint::Black, |(p, _)| *p) == paint {
            return;
        }
        let shown = with_new_year(|n| {
            let hero = n.night(scrims)?;
            let picture = (paint != paint::Paint::Black).then(|| {
                let base = &hero.assets().base;
                let mut px = base.pixels.clone();
                paint::coat(paint::Canvas { px: &mut px, bytes: 4, w: base.width, row: base.width, h: base.height, at: [0, 0], step: crate::coast::W as f32 / base.width as f32 }, paint, paint::NEW_YEAR, None);
                ctx.load_texture("new year's car", egui::ColorImage::from_rgba_unmultiplied([base.width, base.height], &px), egui::TextureOptions::LINEAR)
            });
            hero.set_picture(picture.clone());
            Some(picture)
        });
        if let Some(Some(picture)) = shown {
            self.sky.eve_car = Some((paint, picture));
        }
    }
    fn paint_name(&self, paint: paint::Paint) -> &'static str {
        use paint::Paint;
        match paint {
            Paint::Black => self.tr("Negro", "Preto", "Black"),
            Paint::White => self.tr("Blanco", "Branco", "White"),
            Paint::Silver => self.tr("Plata", "Prata", "Silver"),
            Paint::Red => self.tr("Rojo", "Vermelho", "Red"),
            Paint::Green => self.tr("Verde", "Verde", "Green"),
            Paint::Blue => self.tr("Azul", "Azul", "Blue"),
        }
    }
    fn paint_says(&self) -> &'static str {
        self.tr("Pintura", "Pintura", "Paint")
    }
    /// The paint chosen, and whether another is shown in its place.
    fn paint_shown(&self) -> (paint::Paint, bool) {
        let chosen = paint::Paint::of(self.s.get("sky_paint"));
        let now = self.sky.paint_hover.or(self.sky.paint_preview.map(|p| p.0)).unwrap_or(chosen);
        (now, now != chosen)
    }
    /// The paints as samples from `left` on, `size` wide and `gap` apart, on the middle of `r`: a press keeps one, the
    /// pointer or the keys on one shows it meanwhile. Left and right move among them, Escape leaves them.
    fn sky_paints(&mut self, ui: &egui::Ui, r: Rect, left: f32, size: f32, gap: f32) {
        let chosen = paint::Paint::of(self.s.get("sky_paint"));
        let all: Vec<(paint::Paint, Pos2, egui::Response)> = paint::Paint::ALL
            .into_iter()
            .enumerate()
            .map(|(k, paint)| {
                let at = pos2(left + size / 2. + k as f32 * (size + gap), r.center().y);
                let res = hit(ui, Rect::from_center_size(at, vec2(size + gap, r.height().min(size + gap))), ("sky_paint", k)).on_hover_cursor(egui::CursorIcon::PointingHand);
                res.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, paint == chosen, self.paint_name(paint)));
                (paint, at, res)
            })
            .collect();
        let (back, on, leave) = ui.input(|i| (i.key_pressed(egui::Key::ArrowLeft), i.key_pressed(egui::Key::ArrowRight), i.key_pressed(egui::Key::Escape)));
        // (Known before any is handed on: the next of them has it at once.)
        let holds = all.iter().position(|a| a.2.has_focus());
        for (k, (paint, at, res)) in all.iter().enumerate() {
            let (paint, at) = (*paint, *at);
            let drop = self.sky.drops[k]
                .get_or_insert_with(|| {
                    let options = egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR };
                    ui.ctx().load_texture(format!("paint {}", paint.key()), egui::ColorImage::from_rgba_unmultiplied([paint::DROP; 2], &paint::drop_of(paint)), options)
                })
                .id();
            let p = ui.painter();
            let (lit, focus) = (ease_hover(res), holds == Some(k));
            let wide = size * (1. + 0.1 * lit);
            p.circle_filled(at + vec2(0., 1.5), wide / 2. + 1.5, Color32::from_black_alpha(120));
            p.image(drop, Rect::from_center_size(at, egui::Vec2::splat(wide)), Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)), Color32::WHITE);
            if paint == chosen {
                p.circle_stroke(at, size / 2. + 3.6, Stroke::new(2.2, c::CORAL()));
            }
            if focus {
                p.circle_stroke(at, size / 2. + if paint == chosen { 6.4 } else { 3.6 }, Stroke::new(2., Color32::WHITE));
            }
            if res.hovered() || focus {
                self.sky.paint_hover = Some(paint);
            }
            if res.clicked() && paint != chosen {
                self.s.set("sky_paint", paint.key());
            }
            if focus {
                ui.memory_mut(|m| m.set_focus_lock_filter(res.id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
                if leave {
                    res.surrender_focus();
                } else if let Some((_, _, next)) = (back && k > 0).then(|| &all[k - 1]).or((on && k + 1 < all.len()).then(|| &all[k + 1])) {
                    next.request_focus();
                }
            }
        }
    }
    /// What the themes' heading says at its right: the one that shows in the chosen one's place, or is awaited.
    fn theme_says(&self) -> String {
        match (self.sky.loading, self.sky.previewed) {
            (Some(theme), _) => fmt(self.tr("Cargando {0}", "Carregando {0}", "Loading {0}"), &[theme.name()]),
            (None, Some(theme)) => fmt(self.tr("Vista previa: {0}", "Prévia: {0}", "Preview: {0}"), &[theme.name()]),
            _ => String::new(),
        }
    }
    /// The themes across `r`, each with its picture at the time of day the slider has and its name under it: a
    /// press keeps one, and the time stays; the pointer or the keys on one shows it behind the menus meanwhile.
    /// Left and right move among them, Escape leaves them. Returns how tall the row is.
    fn sky_themes(&mut self, ui: &egui::Ui, r: Rect) {
        let (chosen, stage) = (sky::theme(), sky::stage(self.sky_own()));
        let wide = ((r.width() - 20.) / 3.).floor();
        let tall = theme_tall(r.width());
        let all: Vec<(sky::Theme, Rect, egui::Response)> = sky::Theme::ALL
            .into_iter()
            .enumerate()
            .map(|(k, theme)| {
                let at = area(r.left() + k as f32 * (wide + 10.), r.top() + 2., wide, tall);
                let res = hit(ui, at.with_max_y(at.bottom() + 22.), ("sky_theme", k)).on_hover_cursor(egui::CursorIcon::PointingHand);
                res.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, theme == chosen, theme.name()));
                (theme, at, res)
            })
            .collect();
        let (left, right, leave) = ui.input(|i| (i.key_pressed(egui::Key::ArrowLeft), i.key_pressed(egui::Key::ArrowRight), i.key_pressed(egui::Key::Escape)));
        // (Known before any is handed on: the next of them has it at once.)
        let holds = all.iter().position(|a| a.2.has_focus());
        for (k, (theme, at, res)) in all.iter().enumerate() {
            let (theme, at) = (*theme, *at);
            let texture = self.picks_of(ui.ctx(), theme);
            let p = ui.painter();
            let from = pos2((stage % 4) as f32 / 4., (stage / 4) as f32 / 4.);
            let first = crate::rtl::mark(p);
            p.add(egui::epaint::RectShape::filled(at, 7., Color32::WHITE).with_texture(texture, Rect::from_min_size(from, vec2(0.25, 0.25)).shrink(0.002)));
            crate::rtl::keep(p, first, at, false);
            let (lit, focus, is) = (ease_hover(res), holds == Some(k), theme == chosen);
            if self.sky.loading == Some(theme) {
                p.rect_filled(at, 7., Color32::from_black_alpha(140));
                turning(p, at.center(), 13., Color32::WHITE, ui.input(|i| i.time));
                ui.ctx().request_repaint();
            }
            if is {
                // Its edge and its check are in its own accent, whichever theme the menus have.
                let [red, green, blue] = theme.accent();
                let own = Color32::from_rgb(red, green, blue);
                p.rect_stroke(at.expand(1.5), 8.5, Stroke::new(2.5, own), StrokeKind::Inside);
                let mark = at.left_top() + vec2(13., 13.);
                p.circle_filled(mark, 8.5, own);
                center(p, mark + vec2(0., 0.5), "\u{e73e}", icon(6.5), Color32::from_rgb(37, 18, 25));
            } else {
                p.rect_stroke(at, 7., Stroke::new(1. + lit, Color32::from_white_alpha((46. + 171. * lit) as u8)), StrokeKind::Inside);
            }
            if focus {
                p.rect_stroke(at.expand(5.), 11., Stroke::new(2., Color32::WHITE), StrokeKind::Inside);
            }
            let ink = if is || focus { c::INK() } else { c::SUB().lerp_to_gamma(c::INK(), lit) };
            let name = area(at.left(), at.bottom() + 3., wide, 20.);
            theme_name(p, name, theme, if is && !c::light() { c::name_of(theme as u8) } else { [ink; 2] });
            if res.hovered() || focus {
                self.sky.hover = Some(theme);
            }
            if res.clicked() && !is {
                // (The time stays where it is, on New Year's too: night, or where the player has moved it.)
                self.s.set("sky_theme", theme.key());
            }
            if focus {
                ui.memory_mut(|m| m.set_focus_lock_filter(res.id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
                if leave {
                    res.surrender_focus();
                } else if let Some((_, _, next)) = (left && k > 0).then(|| &all[k - 1]).or((right && k + 1 < all.len()).then(|| &all[k + 1])) {
                    next.request_focus();
                }
            }
        }
    }
    /// The gold note of New Year's night: across `r`, 44 high.
    fn eve_note(&self, ui: &egui::Ui, r: Rect) {
        let p = ui.painter();
        p.rect_filled(r.shrink2(vec2(0., 2.)), 8., c::GOLD().gamma_multiply(0.12));
        // (A little taller than the letters: Arabic's reach further down.)
        fit(p, area(r.left() + 12., r.top() + 2., r.width() - 24., 22.), Align2::LEFT_CENTER, self.tr("Es la noche de Año Nuevo hasta el final del 1 de enero", "É a noite de Ano-Novo até o fim de 1º de janeiro", "It's New Year's night until the end of Jan 1"), face("semibold", 13.), c::GOLD());
        fit(p, area(r.left() + 12., r.top() + 20., r.width() - 24., 22.), Align2::LEFT_CENTER, self.tr("Puedes cambiarla. Al reabrir, vuelve la noche.", "Você pode mudar. Ao reabrir, a noite volta.", "You can change it. Night's back next start."), desc(), c::SUB());
    }
    fn live_says(&self) -> &'static str {
        self.tr("Escenas en vivo", "Cenas ao vivo", "Live scenes")
    }

    /// The clock's switch: its name says what it goes by.
    fn clock_says(&self) -> &'static str {
        self.tr("Seguir la hora del PC", "Seguir a hora do PC", "Follow PC's time")
    }
    /// The clock followed, or not any more: the scene of this hour does not stay then, the one chosen
    /// before comes back.
    fn turn_clock(&mut self) {
        let on = self.clock_on();
        self.s.set("sky_clock", if on { "off" } else { "on" });
        self.eve_moves();
        self.end_tour();
    }
    /// One of the card's two switches, across `r` (40 high; with `note`, a second line under its name): the one
    /// that follows the PC's clock, and the one for the live scenes.
    fn sky_switch(&mut self, ui: &egui::Ui, r: Rect, key: &'static str, name: &str, note: &str) {
        let on = if key == "sky_clock" { self.clock_on() } else { self.s.on(key) };
        let res = hit(ui, r, key);
        let p = ui.painter();
        res.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, name));
        let words = if note.is_empty() { r } else { r.with_max_y(r.top() + 26.) };
        // (Its name ends before the switch's word, however long that is.)
        let word = self.t(if on { "on" } else { "off" });
        let wide = p.layout_no_wrap(word.into(), face("semibold", 12.5), c::SUB()).size().x;
        fit(p, words.with_max_x(r.right() - (56. + wide).max(104.)), Align2::LEFT_CENTER, name, face("semibold", 14.), c::INK());
        if !note.is_empty() {
            fit(p, area(r.left(), r.top() + 22., r.width() - 104., 18.), Align2::LEFT_CENTER, note, desc(), c::SUB());
        }
        let r = words;
        let bar = draw_switch(p, res.id, pos2(r.right() - 19., r.center().y), on, false, ease_hover(&res));
        p.text(pos2(bar.left() - 10., bar.center().y), Align2::RIGHT_CENTER, word, face("semibold", 12.5), if on { c::CORAL() } else { c::SUB() });
        if res.has_focus() {
            p.rect_stroke(bar.expand(3.), 13., Stroke::new(1.5, c::FOCUS()), StrokeKind::Inside);
        }
        if res.clicked() {
            if key == "sky_clock" {
                self.turn_clock();
            } else {
                self.s.set(key, if on { "off" } else { "on" });
            }
        }
    }

    /// The hours of the sunrise and the sunset the clock goes by, half an hour a press, across `r` (34 high).
    fn sky_hours(&mut self, ui: &egui::Ui, r: Rect) {
        let (rise, set) = self.sun_hours();
        for (n, (key, name, hour, [low, high])) in [
            ("sky_rise", self.tr("Sale el sol", "Nascer do sol", "Sunrise"), rise, sky::RISES),
            ("sky_set", self.tr("Se pone el sol", "Pôr do sol", "Sunset"), set, sky::SETS),
        ].into_iter().enumerate() {
            let half = cell(r, n, 2);
            let p = ui.painter();
            let box_ = area(half.right() - 126., half.center().y - 14., 126., 28.);
            fit(p, area(half.left(), half.top(), box_.left() - half.left() - 8., half.height()), Align2::LEFT_CENTER, name, face("semibold", 13.), c::SUB());
            p.rect_filled(box_, 7., c::FIELD());
            p.rect_stroke(box_, 7., Stroke::new(1., c::FIELD_LINE()), StrokeKind::Inside);
            fit(p, box_.shrink2(vec2(28., 0.)), Align2::CENTER_CENTER, &self.hour_says(hour), face("semibold", 13.), c::INK());
            for (right, glyph) in [(false, "\u{e76b}"), (true, "\u{e76c}")] {
                let b = area(if right { box_.right() - 28. } else { box_.left() }, box_.top(), 28., 28.);
                let to = hour + if right { 0.5 } else { -0.5 };
                let can = (low..=high).contains(&to);
                let res = hit(ui, b, (key, right));
                center(ui.painter(), b.center(), glyph, icon(8.), if can { c::SUB().lerp_to_gamma(c::INK(), ease_hover(&res)) } else { c::DIM().gamma_multiply(0.4) });
                if res.clicked() && can {
                    self.s.set(key, sky::hour_text(to));
                }
            }
        }
    }

    /// The link to every scene; true when pressed.
    fn sky_more(&self, ui: &egui::Ui, r: Rect) -> bool {
        let words = self.tr("Las 16 escenas", "Todas as 16 cenas", "All 16 scenes");
        let font = face("semibold", 13.);
        let wide = ui.painter().layout_no_wrap(words.into(), font.clone(), c::INK()).size().x;
        let at = r.with_max_x(r.left() + wide + 18.);
        let res = hit(ui, at, "sky_more").on_hover_cursor(egui::CursorIcon::PointingHand);
        let tone = c::CORAL().lerp_to_gamma(c::INK(), 0.4 * ease_hover(&res));
        txt(ui.painter(), at.left_center(), words, font, tone);
        center(ui.painter(), pos2(at.right() - 6., at.center().y), "\u{e76c}", icon(8.), tone);
        res.clicked()
    }

    /// The theme and the time of day on Tools, among the launcher's own rows: the themes, the slider, every scene,
    /// the clock and the live scenes.
    fn sky_card(&mut self, ui: &mut egui::Ui) {
        let clock = self.clock_on();
        if self.sky.eve {
            let r = slot(ui, 50.);
            self.eve_note(ui, Rect::from_min_max(pos2(r.left() + 14., r.top() + 4.), pos2(r.right() - 14., r.bottom() - 2.)));
        }
        let (name, note, says) = (self.tr("Tema", "Tema", "Theme"), self.tr("El lugar y el color de acento de los menús.", "O lugar e a cor de destaque dos menus.", "The place, and the menus' accent color."), self.theme_says());
        self.kit_row(ui, KitRow { id: "sky_theme", glyph: "\u{e790}", name, note, value: &says, ctl: Ctl::Plain, ..KitRow::default() });
        let wide = ui.available_width() - 36.;
        let r = slot(ui, theme_tall(wide) + 32.);
        self.sky_themes(ui, area(r.left() + 18., r.top(), wide, r.height()));
        let note = self.tr("El coche, y el cuero, el metal y el carbono del launcher.", "O carro, e o couro, o metal e o carbono do launcher.", "The car, and the launcher's leather, metal and carbon.");
        let (name, says) = (self.paint_says(), self.paint_name(self.paint_shown().0));
        self.kit_row(ui, KitRow { id: "sky_paint", glyph: DROP_OF_PAINT, name, note, value: says, ctl: Ctl::Plain, ..KitRow::default() });
        let r = slot(ui, 46.);
        self.sky_paints(ui, r.with_max_y(r.bottom() - 6.), r.left() + 57., 30., 16.);
        let name = self.tr("Hora del día", "Hora do dia", "Time of day");
        let at = self.kit_row(ui, KitRow { id: "sky", glyph: "\u{e706}", name, value: self.sky_says(), ctl: Ctl::Track, ..KitRow::default() }).track;
        self.sky_slider(ui, Rect::from_center_size(at.center(), vec2(at.width(), 44.)));
        // (The sun under its rail.)
        slot(ui, 12.);
        let words = self.tr("Las 16 escenas", "Todas as 16 cenas", "All 16 scenes");
        if self.kit_row(ui, KitRow { id: "sky_scenes", glyph: "\u{e91b}", name: words, ctl: Ctl::Down, ..KitRow::default() }).clicked {
            self.sky.all = !self.sky.all;
        }
        if self.sky.all {
            let n = if wide < 700. { 4 } else { 8 };
            let tall = sky::STAGES.div_ceil(n) as f32 * (pick_size(wide, n).1 + 24.);
            let r = slot(ui, tall + 10.);
            self.sky_picks(ui, area(r.left() + 18., r.top() + 3., wide, tall), (0..sky::STAGES).map(|k| (k + sky::FIRST as usize) % sky::STAGES), n, true);
        }
        let name = self.clock_says();
        if self.kit_row(ui, KitRow { id: "sky_clock", glyph: "\u{e916}", name, ctl: Ctl::Switch(clock), ..KitRow::default() }).clicked {
            self.turn_clock();
        }
        if clock {
            let r = slot(ui, 46.);
            self.sky_hours(ui, Rect::from_min_max(pos2(r.left() + 54., r.top()), pos2(r.right() - 18., r.bottom() - 12.)));
        }
        let live = self.s.on("live_scenes");
        let note = self.tr("Desactivado: la imagen queda fija. Más ligero en un PC lento.", "Desligado: a imagem fica parada. Mais leve em um PC lento.", "Off: the picture stands still. Easier on a slow PC.");
        if self.kit_row(ui, KitRow { id: "live_scenes", glyph: "\u{e714}", name: self.live_says(), note, ctl: Ctl::Switch(live), ..KitRow::default() }).clicked {
            self.s.set("live_scenes", if live { "off" } else { "on" });
        }
        if live {
            let pause = self.s.on("scenes_pause");
            let name = self.tr("Pausar en segundo plano", "Pausar em segundo plano", "Pause in the background");
            let note = self.tr("Mientras usas otra ventana. Con el juego abierto se pausan siempre.", "Enquanto você usa outra janela. Com o jogo aberto, sempre pausam.", "While you use another window. Always paused while the game runs.");
            if self.kit_row(ui, KitRow { id: "scenes_pause", glyph: "\u{e769}", name, note, ctl: Ctl::Switch(pause), ..KitRow::default() }).clicked {
                self.s.set("scenes_pause", if pause { "off" } else { "on" });
            }
        }
    }

    /// The same in a small window of its own, 372 points wide inside: the themes, the slider, the clock and
    /// the live scenes. True when every scene was asked for: they are on Tools.
    fn sky_small(&mut self, ui: &mut egui::Ui) -> bool {
        let p = ui.painter().clone();
        let line = |ui: &mut egui::Ui| {
            let line = slot(ui, 9.);
            p.hline(line.x_range(), line.center().y, Stroke::new(1., c::LINE()));
        };
        if self.sky.eve {
            let r = slot(ui, 48.);
            self.eve_note(ui, r.with_max_y(r.bottom() - 4.));
        }
        let head = slot(ui, 26.);
        fit(&p, head.with_max_x(head.left() + 110.), Align2::LEFT_CENTER, self.tr("Tema", "Tema", "Theme"), face("head", 16.), c::INK());
        let says = self.theme_says();
        if !says.is_empty() {
            fit(&p, head.with_min_x(head.left() + 118.), Align2::RIGHT_CENTER, &says, face("semibold", 14.), c::INK());
        }
        let r = slot(ui, theme_tall(ui.available_width()) + 30.);
        self.sky_themes(ui, r);
        line(ui);
        let head = slot(ui, 26.);
        let (paint, other) = self.paint_shown();
        fit(&p, head.with_max_x(head.center().x), Align2::LEFT_CENTER, self.paint_says(), face("head", 16.), c::INK());
        fit(&p, head.with_min_x(head.center().x + 8.), Align2::RIGHT_CENTER, self.paint_name(paint), face("semibold", 14.), if other { c::INK() } else { c::SUB() });
        let r = slot(ui, 42.);
        let gap = ((r.width() - 8. - 6. * 28.) / 5.).floor();
        self.sky_paints(ui, r, r.left() + 4., 28., gap);
        line(ui);
        let head = slot(ui, 26.);
        fit(&p, head.with_max_x(head.center().x + 20.), Align2::LEFT_CENTER, self.tr("Hora del día", "Hora do dia", "Time of day"), face("head", 16.), c::INK());
        fit(&p, head.with_min_x(head.center().x + 28.), Align2::RIGHT_CENTER, self.sky_says(), face("semibold", 14.), c::INK());
        let r = slot(ui, 58.);
        self.sky_slider(ui, r.with_max_y(r.top() + 44.));
        line(ui);
        let r = slot(ui, 40.);
        self.sky_switch(ui, r, "sky_clock", self.clock_says(), "");
        if self.clock_on() {
            let r = slot(ui, 34.);
            self.sky_hours(ui, r);
        }
        let still = if self.s.on("live_scenes") { "" } else { self.tr("La imagen queda fija.", "A imagem fica parada.", "The picture stands still.") };
        let r = slot(ui, if still.is_empty() { 40. } else { 48. });
        self.sky_switch(ui, r, "live_scenes", self.live_says(), still);
        let r = slot(ui, 26.);
        let more = self.sky_more(ui, r);
        if more {
            self.sky.all = true;
        }
        more
    }
}

/// The small pictures of `theme` with the car in `paint`: sixteen, four across and four down.
fn picks_in(theme: sky::Theme, paint: paint::Paint) -> egui::ColorImage {
    let im = image::load_from_memory(theme.picks()).map(|im| im.into_rgb8()).unwrap_or_default();
    let (w, h) = (im.width() as usize, im.height() as usize);
    let mut px = im.into_raw();
    let one = [w / 4, h / 4];
    for i in 0..if one[0] > 0 { sky::STAGES } else { 0 } {
        let from = (i / 4 * one[1] * w + i % 4 * one[0]) * 3;
        let on = paint::Canvas { px: &mut px[from..], bytes: 3, w: one[0], row: w, h: one[1], at: [0, 0], step: crate::coast::W as f32 / one[0] as f32 };
        paint::coat(on, paint, paint::light(theme, i as f32), None);
        crate::alive::plate_small(&mut px[from..], w, one, theme, i as f32);
    }
    egui::ColorImage::from_rgb([w, h], &px)
}

/// How tall a theme's picture is where three stand across `wide`, ten apart.
fn theme_tall(wide: f32) -> f32 {
    (((wide - 20.) / 3.).floor() * 9. / 16.).round()
}

/// A small picture's size, `n` beside each other across `wide`.
fn pick_size(wide: f32, n: usize) -> (f32, f32) {
    let w = (wide - 8. * (n - 1) as f32) / n as f32;
    (w, (w * 9. / 16.).round())
}

fn sun_sign(p: &egui::Painter, at: Pos2, k: f32, color: Color32) {
    p.circle_filled(at, 5.6 * k, color);
    for i in 0..8 {
        let d = egui::Vec2::angled(i as f32 * std::f32::consts::FRAC_PI_4);
        p.line_segment([at + d * 8.4 * k, at + d * 11.4 * k], Stroke::new(1.9, color));
    }
}

/// A crescent within a circle of `r`, open to the upper right.
fn moon_sign(p: &egui::Painter, at: Pos2, r: f32, color: Color32) {
    use egui::Vec2;
    const N: usize = 24;
    let open = -0.7f32;
    let tips = [open + 1.15, open + std::f32::consts::TAU - 1.15];
    let c = Vec2::angled(open) * r * 0.52;
    let ends = tips.map(|a| Vec2::angled(a) * r - c);
    let (b0, b1) = (ends[0].angle(), ends[1].angle().rem_euclid(std::f32::consts::TAU));
    let b1 = if b1 < b0 { b1 + std::f32::consts::TAU } else { b1 };
    let arc = |o: Vec2, r: f32, from: f32, to: f32| (0..=N).map(move |i| at + o + Vec2::angled(from + (to - from) * i as f32 / N as f32) * r);
    let (outer, inner): (Vec<Pos2>, Vec<Pos2>) = (arc(Vec2::ZERO, r, tips[0], tips[1]).collect(), arc(c, ends[0].length(), b0, b1).collect());
    let mut m = egui::Mesh::default();
    for (i, (a, b)) in outer.iter().zip(&inner).enumerate() {
        m.colored_vertex(*a, color);
        m.colored_vertex(*b, color);
        if i > 0 {
            let k = i as u32 * 2;
            m.add_triangle(k - 2, k - 1, k);
            m.add_triangle(k - 1, k, k + 1);
        }
    }
    p.add(m);
    // Its edge, smoothed.
    let edge: Vec<Pos2> = outer.into_iter().chain(inner.into_iter().rev()).collect();
    p.add(egui::Shape::closed_line(edge, Stroke::new(0.8, color)));
}

#[cfg(test)]
mod sky_tests {
    use super::*;

    const SIZE: [f32; 2] = [1160., 736.];

    fn app(name: &str, page: usize) -> (App, egui::Context, PathBuf) {
        let dir = std::env::temp_dir().join(format!("lumegx-sky-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(Root::at(&dir), Some("en".into()), Some(page));
        app.news.entered = true;
        app.news.last_try = feed::now();
        app.trophies.steam_look = Some(channel().1);
        let ctx = egui::Context::default();
        fonts(&ctx);
        lumegx_hero::fonts::install_wordmark(&ctx);
        style(&ctx);
        (app, ctx, dir)
    }

    /// One picture of the window at `time`: its texts, where they are and in what color.
    fn frame(app: &mut App, ctx: &egui::Context, time: f64, events: Vec<egui::Event>) -> Vec<(String, Rect, Color32)> {
        let input = egui::RawInput { time: Some(time), screen_rect: Some(area(0., 0., SIZE[0], SIZE[1])), events, focused: true, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| app.shell(ui, ctx));
        out.textures_delta.clear();
        let text = |s: egui::epaint::ClippedShape| match s.shape {
            egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.visual_bounding_rect(), t.galley.job.sections[0].format.color)),
            _ => None,
        };
        out.shapes.into_iter().filter_map(text).collect()
    }
    fn button(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
    }
    fn key(key: egui::Key) -> Vec<egui::Event> {
        vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]
    }
    /// The rail, by its row: the sun and the moon stand at its ends.
    fn rail(app: &mut App, ctx: &egui::Context, time: f64) -> impl Fn(f32) -> Pos2 + use<> {
        frame(app, ctx, time, vec![]);
        let row: Rect = ctx.data(|d| d.get_temp(egui::Id::unique(("row_at", "sky")))).expect("its row was drawn");
        move |u: f32| pos2(row.left() + 98. + (row.width() - 160.) * sky::slider_place(u) / sky::STEPS, row.bottom() - 27.5)
    }

    #[test]
    fn the_slider_is_dragged_and_is_one_change() {
        let (mut app, ctx, dir) = app("drag", 5);
        frame(&mut app, &ctx, 1., vec![]);
        let at = rail(&mut app, &ctx, 1.1);
        frame(&mut app, &ctx, 1.2, vec![egui::Event::PointerMoved(at(4.)), button(at(4.), true)]);
        for (i, u) in [6.5f32, 8.4, 10.97].into_iter().enumerate() {
            frame(&mut app, &ctx, 1.3 + i as f64 * 0.1, vec![egui::Event::PointerMoved(at(u))]);
            // Near a scene it settles on it.
            let want = if u > 10. { 11. } else { u };
            assert!((sky::chosen(app.s.get("sky")) - want).abs() < 0.03, "{u}: {}", app.s.get("sky"));
        }
        frame(&mut app, &ctx, 1.7, vec![button(at(10.97), false)]);
        assert_eq!((app.s.get("sky"), app.sky.u), ("11", 11.));
        // One spot, one picture, whole once it is let go; and one step takes the whole way back.
        frame(&mut app, &ctx, 1.8, vec![]);
        assert_eq!(app.sky.asked, Some((sky::at(11.), false, false)));
        assert_eq!((app.quick.past.len(), app.quick.undo.as_ref().unwrap().id), (1, "sky"));
        app.undo();
        assert_eq!(app.s.get("sky"), "4");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_arrows_move_it_and_a_morning_scene_has_no_knob() {
        let (mut app, ctx, dir) = app("keys", 5);
        frame(&mut app, &ctx, 1., vec![]);
        let at = rail(&mut app, &ctx, 1.1);
        for (i, down) in [true, false].into_iter().enumerate() {
            frame(&mut app, &ctx, 1.2 + i as f64 * 0.1, vec![egui::Event::PointerMoved(at(7.)), button(at(7.), down)]);
        }
        assert_eq!(app.s.get("sky"), "7");
        let mut t = 1.5;
        for (k, want) in [(egui::Key::ArrowRight, "7.25"), (egui::Key::ArrowLeft, "7"), (egui::Key::ArrowDown, "6.75"), (egui::Key::End, "11"), (egui::Key::ArrowRight, "11"), (egui::Key::Home, "12"), (egui::Key::ArrowLeft, "12"), (egui::Key::ArrowRight, "12.25")] {
            t += 0.1;
            frame(&mut app, &ctx, t, key(k));
            assert_eq!(app.s.get("sky"), want, "{k:?}");
        }
        // The morning's scenes are on it as the others are: the sun under the rail goes to midday.
        let there = frame(&mut app, &ctx, 3., vec![]);
        let row = there.iter().find(|(t, ..)| t == "Time of day").unwrap().1;
        let _ = row;
        app.choose_sky(14.);
        frame(&mut app, &ctx, 3.1, key(egui::Key::ArrowRight));
        assert_eq!(app.s.get("sky"), "14.25");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The arrows go from one theme to the next beside it, and not over it.
    #[test]
    fn the_arrows_go_from_theme_to_theme() {
        let (mut app, ctx, dir) = app("themes", 5);
        let mut t = 1.;
        let mut press = |app: &mut App, k: Option<egui::Key>| {
            for k in [k, None, None] {
                t += 0.3;
                frame(app, &ctx, t, k.map_or(vec![], key));
            }
            app.sky.preview.map(|p| p.0)
        };
        press(&mut app, None);
        // (Original is the one in use: nothing else shows for it.)
        assert!((0..120).any(|_| press(&mut app, Some(egui::Key::Tab)) == Some(sky::Theme::CyberNoir)));
        for (k, want) in [(egui::Key::ArrowRight, Some(sky::Theme::Icy)), (egui::Key::ArrowLeft, Some(sky::Theme::CyberNoir)), (egui::Key::ArrowLeft, None), (egui::Key::ArrowRight, Some(sky::Theme::CyberNoir))] {
            assert_eq!(press(&mut app, Some(k)), want, "{k:?}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The paints: one under the pointer shows and goes again, a press keeps it, and the arrows and Enter do as much.
    #[test]
    fn a_paint_is_tried_with_the_pointer_and_kept_with_a_press() {
        use paint::Paint;
        let (mut app, ctx, dir) = app("paint", 5);
        frame(&mut app, &ctx, 1., vec![]);
        frame(&mut app, &ctx, 1.1, vec![]);
        let row: Rect = ctx.data(|d| d.get_temp(egui::Id::unique(("row_at", "sky_paint")))).expect("its row was drawn");
        let at = |k: usize| pos2(row.left() + 57. + 15. + k as f32 * 46., row.bottom() + 20.);
        let over = |k: usize| vec![egui::Event::PointerMoved(at(k))];
        for t in [1.2, 1.3, 1.6, 1.7] {
            frame(&mut app, &ctx, t, over(3));
        }
        assert_eq!((app.sky.paint, app.s.get("sky_paint"), app.sky.asked.map(|a| a.0.paint)), (Paint::Red, "black", Some(Paint::Red)));
        // Off them, it is as it was.
        for t in [1.8, 1.9] {
            frame(&mut app, &ctx, t, vec![egui::Event::PointerMoved(pos2(700., 20.))]);
        }
        assert_eq!((app.sky.paint, app.s.get("sky_paint")), (Paint::Black, "black"));
        for (i, down) in [true, false].into_iter().enumerate() {
            frame(&mut app, &ctx, 2. + i as f64 * 0.1, vec![egui::Event::PointerMoved(at(5)), button(at(5), down)]);
        }
        frame(&mut app, &ctx, 2.2, vec![egui::Event::PointerMoved(pos2(700., 20.))]);
        frame(&mut app, &ctx, 2.3, vec![]);
        assert_eq!((app.sky.paint, app.s.get("sky_paint")), (Paint::Blue, "blue"));
        // Tab comes to the first of them, which shows; the arrow goes on to the next, and Enter keeps it.
        let mut t = 2.4;
        let mut press = |app: &mut App, k: Option<egui::Key>| {
            t += 0.2;
            frame(app, &ctx, t, k.map_or(vec![], key));
        };
        for _ in 0..120 {
            press(&mut app, Some(egui::Key::Tab));
            press(&mut app, None);
            press(&mut app, None);
            if app.sky.paint != Paint::Blue {
                break;
            }
        }
        // (The search box opened as Tab went over it.)
        app.close_pop();
        assert_eq!(app.sky.paint, Paint::Black);
        press(&mut app, Some(egui::Key::ArrowRight));
        press(&mut app, None);
        press(&mut app, None);
        assert_eq!((app.sky.paint, app.s.get("sky_paint")), (Paint::White, "blue"));
        press(&mut app, Some(egui::Key::Enter));
        press(&mut app, None);
        assert_eq!(app.s.get("sky_paint"), "white");
        press(&mut app, Some(egui::Key::Escape));
        press(&mut app, None);
        assert!(ctx.memory(|m| m.focused().is_none()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// No white menus: by day the words stay light, a little brighter on the page, and the bars' and what
    /// opens over a page are as at night.
    #[test]
    fn the_words_stay_light_by_day_and_brighter_on_the_page_only() {
        let (mut app, ctx, dir) = app("light", 5);
        let ink = |there: &[(String, Rect, Color32)], name: &str| there.iter().find(|(t, ..)| t == name).unwrap_or_else(|| panic!("{name}: {there:?}")).2;
        let there = frame(&mut app, &ctx, 1., vec![]);
        let (row, note, tab) = (ink(&there, "Time of day"), ink(&there, "Follow PC's time"), ink(&there, "Graphics"));
        app.choose_sky(0.);
        for i in 0..60 {
            frame(&mut app, &ctx, 1.1 + i as f64 * 0.05, vec![]);
        }
        let there = frame(&mut app, &ctx, 6., vec![]);
        assert!(app.sky.u == 0. && !c::light() && c::day() == 0.);
        assert_eq!((ink(&there, "Time of day"), ink(&there, "Graphics")), (Color32::WHITE, tab), "was {row:?}");
        assert!(ink(&there, "Follow PC's time").r() >= note.r());
        for page in [0, 2, 3, 5, 6, 7, TROPHIES] {
            app.page = page;
            frame(&mut app, &ctx, 7., vec![]);
            assert!(!c::light() && c::day() == 0., "{page}");
        }
        app.open_pop(Pop::Sky, Rect::NOTHING);
        frame(&mut app, &ctx, 8., vec![]);
        let there = frame(&mut app, &ctx, 9., vec![]);
        assert_eq!(ink(&there, "Follow PC's time"), note, "what opens over the page is as at night");
        assert!(app.sky.glide.is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Each of the launcher's languages has a greeting of its own, written the way the language is.
    /// Behind another window the scene stands still, unless the player wants it to go on; with the game running, or
    /// the window put away, in any case.
    #[test]
    fn the_scenes_pause_in_the_background_unless_told_not_to() {
        let (mut app, ctx, dir) = app("scenes-pause", 6);
        let goes = |app: &App, focused: bool, minimized: bool| {
            let mut input = egui::RawInput { time: Some(100.), focused, ..Default::default() };
            input.viewports.entry(egui::ViewportId::ROOT).or_default().minimized = Some(minimized);
            let mut on = false;
            ctx.run_ui(input, |ui| on = app.scenes_go_on(ui.ctx())).textures_delta.clear();
            on
        };
        assert!(goes(&app, true, false) && !goes(&app, false, false), "as it always was");
        app.s.set("scenes_pause", "off");
        assert!(goes(&app, false, false) && !goes(&app, false, true));
        app.game_was_running = true;
        assert!(!goes(&app, true, false) && !goes(&app, false, false));
        app.game_was_running = false;
        app.s.set("live_scenes", "off");
        assert!(!goes(&app, true, false) && !goes(&app, false, false));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn every_language_greets_in_its_own_words() {
        use lumegx_hero::new_year_greetings::of;
        for lang in Lang::ALL {
            let g = of(lang.code());
            assert!(lang == Lang::En || !std::ptr::eq(g, of("no such language")), "{} greets in English", lang.code());
            assert_eq!(g.rtl, lang.rtl(), "{}", lang.code());
        }
    }

    #[test]
    fn the_new_years_night_wins_and_the_clock_is_followed() {
        let (mut app, ctx, dir) = app("eve", 5);
        app.choose_sky(2.);
        app.s.set("sky_clock", "on");
        app.sky.eve = true;
        let there = frame(&mut app, &ctx, 1., vec![]);
        // What was chosen before is kept, the clock too, and does not show: all of it says night.
        assert_eq!((app.sky.u, app.sky_wanted(), app.sky_says()), (sky::NIGHT, sky::NIGHT, "Night"));
        assert_eq!((app.s.get("sky"), app.s.on("sky_clock"), app.clock_on()), ("2", true, false));
        assert!(there.iter().any(|(t, ..)| t.starts_with("It's New Year's night")));
        // Moved, it goes where the player moves it.
        app.choose_sky(1.);
        frame(&mut app, &ctx, 2., vec![]);
        frame(&mut app, &ctx, 9., vec![]);
        assert_eq!((app.sky.u, app.sky_says()), (1., "Afternoon"));
        app.turn_clock();
        assert!(app.clock_on());
        app.turn_clock();
        assert!(!app.clock_on());
        assert_eq!(app.sky_wanted(), 1.);
        // Another theme leaves the time where the player has it.
        for theme in ["icy", "cyber-noir", "original"] {
            app.s.set("sky_theme", theme);
            frame(&mut app, &ctx, 9.05, vec![]);
            assert_eq!((app.sky_wanted(), app.sky_says()), (1., "Afternoon"), "{theme}");
        }
        // The next start is at night: it knows of nothing moved.
        app.sky.eve_moved = None;
        assert_eq!(app.sky_wanted(), sky::NIGHT);
        // The switch, pressed while it is held, is turned on: that is what it showed.
        app.turn_clock();
        assert!(app.s.on("sky_clock") && app.clock_on());
        app.choose_sky(1.);
        app.sky.eve_moved = None;
        frame(&mut app, &ctx, 9.1, vec![]);
        frame(&mut app, &ctx, 9.2, vec![]);
        // New Year's over, with the launcher open: the last choice shows.
        app.sky.eve = false;
        frame(&mut app, &ctx, 9.3, vec![]);
        frame(&mut app, &ctx, 9.9, vec![]);
        frame(&mut app, &ctx, 14., vec![]);
        assert_eq!(app.sky.u, 1.);
        app.s.set("sky_clock", "on");
        app.s.set("sky_set", "20:30");
        frame(&mut app, &ctx, 15., vec![]);
        frame(&mut app, &ctx, 24., vec![]);
        let want = sky::place(hour_now(), 6.5, 20.5);
        let off = (app.sky.u - want).abs();
        assert!(off.min(16. - off) < 0.1, "{} {want}", app.sky.u);
        // The slider taken hold of ends it.
        app.choose_sky(3.);
        assert!(!app.s.on("sky_clock"));
        assert_eq!((app.hour_says(6.5), app.hour_says(18.), app.hour_says(12.)), ("6:30 AM".into(), "6:00 PM".into(), "12:00 PM".into()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Every colour words have on a page, the ratings' and the marks' too, on the glass at every hour, over the
    /// sky's own color behind it (the scene's bright part).
    #[test]
    fn the_pages_words_are_read_on_the_glass_at_every_hour() {
        let _was = Lit(c::light(), c::day());
        let mut least = (f32::MAX, "", 0.);
        for (theme, u) in (0..3).flat_map(|theme| (0..64).map(move |i| (theme, i as f32 / 4.))) {
            c::set_accent(theme);
            sky::set_theme(sky::Theme::ALL[usize::from(theme)]);
            c::set_day(sky::day(u));
            let mut words = vec![("ink", c::INK()), ("text", c::TEXT()), ("second", c::SUB()), ("dim", c::DIM()), ("heading", c::HEAD()), ("accent", c::CORAL()), ("good", c::GOOD()), ("warn", c::WARN()), ("bad", c::BAD()), ("gold", c::GOLD()), ("change", c::PEACH())];
            words.extend(c::name_of(theme).map(|color| ("theme's name", color)));
            words.extend(Rating::ALL.map(|r| ("rating", r.ink())));
            words.extend([Mark::Fix, Mark::Better, Mark::Fine, Mark::Unknown].map(|m| ("mark", m.ink())));
            let behind = sky::panel_light(u)[0];
            for t in [0., 0.5, 1.] {
                let (color, share) = sky::menu(u).panel(t);
                let ground = solid(std::array::from_fn(|i| behind[i] + (color[i] - behind[i]) * share), 1.);
                for (name, color) in &words {
                    // What is read as text keeps 4.5 to 1; the coloured words, short and semibold, 3 to 1.
                    let need = if matches!(*name, "ink" | "text" | "second") { 4.5 } else { 3. };
                    let ratio = (c::bright(*color) + 0.05) / (c::bright(ground) + 0.05) / need;
                    if ratio < least.0 {
                        least = (ratio, name, u);
                    }
                }
            }
        }
        c::set_accent(0);
        sky::set_theme(sky::Theme::Original);
        println!("least: {least:?}");
        assert!(least.0 >= 1., "{least:?}");
    }

    // ---- the tour ----

    /// A press on the middle of `name` of the top bar.
    fn press_tab(app: &mut App, ctx: &egui::Context, time: f64, name: &str) {
        let there = frame(app, ctx, time, vec![]);
        let at = there.iter().find(|(t, ..)| t == name).unwrap_or_else(|| panic!("{name}")).1.center();
        for (i, down) in [true, false].into_iter().enumerate() {
            frame(app, ctx, time + 0.01 * (i + 1) as f64, vec![egui::Event::PointerMoved(at), button(at, down)]);
        }
    }
    /// The frosted picture under a page's panels is much brighter than their glass. From one tab to another it never
    /// shows more than it does at rest: they would flash pale halfway.
    #[test]
    fn a_pages_panels_do_not_flash_as_it_comes_in() {
        if !system::animations() {
            return;
        }
        fn flat(s: egui::Shape, out: &mut Vec<egui::epaint::RectShape>) {
            match s {
                egui::Shape::Vec(all) => all.into_iter().for_each(|s| flat(s, out)),
                egui::Shape::Rect(r) => out.push(r),
                _ => {}
            }
        }
        let (mut app, ctx, dir) = app("no-pale", 5);
        app.intro_done = true;
        let mut time = 100.;
        // By day and at night; the share of the picture that is seen through each panel, the most of all of them.
        for scene in [1., 9.] {
            app.choose_sky(scene);
            frame(&mut app, &ctx, time, vec![]);
            time += 4.;
            let frost = app.worn().unwrap().frost.id();
            let seen = |app: &mut App, time: f64| {
                let input = egui::RawInput { time: Some(time), screen_rect: Some(area(0., 0., SIZE[0], SIZE[1])), focused: true, ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| app.shell(ui, &ctx));
                out.textures_delta.clear();
                let mut all = vec![];
                out.shapes.into_iter().for_each(|s| flat(s.shape, &mut all));
                let share = |c: Color32| f32::from(c.a()) / 255.;
                let panels: Vec<f32> = all.windows(2).filter(|w| w[0].brush.as_ref().is_some_and(|b| b.fill_texture_id == frost) && w[1].brush.is_none() && w[0].rect == w[1].rect).map(|w| share(w[0].fill) * (1. - share(w[1].fill))).collect();
                (panels.len(), panels.into_iter().fold(0., f32::max))
            };
            for page in [2, 5, 0, 3, TROPHIES, 2] {
                app.page = page;
                let came: Vec<_> = (0..30).map(|i| seen(&mut app, time + f64::from(i) / 60.)).collect();
                time += 2.;
                let (panels, rest) = came[29];
                println!("scene {scene}, page {page}: {panels} panels, {:?}", came.iter().take(12).map(|c| (c.1 * 100.).round()).collect::<Vec<_>>());
                assert!(panels > 0 && rest > 0., "page {page}: its panels were not found");
                for pair in came.windows(2) {
                    assert!(pair[0].1 <= pair[1].1 + 0.012 && pair[1].1 <= rest + 0.012, "scene {scene}, page {page}: {came:?}");
                }
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
    /// A page gone to comes in from its tab's side and straight to its place: in no picture is it already there
    /// before, nor does any of its words turn back or go its own way.
    #[test]
    fn a_page_comes_in_one_way_and_in_one_piece() {
        if !system::animations() {
            return;
        }
        let (mut app, ctx, dir) = app("comes", 5);
        app.intro_done = true;
        let mut time = 100.;
        let seen = |app: &mut App, time: f64, events: Vec<egui::Event>| {
            let input = egui::RawInput { time: Some(time), screen_rect: Some(area(0., 0., SIZE[0], SIZE[1])), events, focused: true, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.shell(ui, &ctx));
            out.textures_delta.clear();
            let mut words = std::collections::BTreeMap::new();
            for s in out.shapes {
                if let egui::Shape::Text(t) = s.shape && area(300., 70., SIZE[0] - 340., SIZE[1] - 170.).contains(t.pos) {
                    let alpha = t.galley.rows.iter().flat_map(|r| &r.visuals.mesh.vertices).map(|v| v.color.a()).max().unwrap_or(0);
                    words.entry(t.galley.text().to_owned()).or_insert((t.pos.x, t.pos.y, alpha));
                }
            }
            words
        };
        let tabs = ["Graphics", "Tools", "Game", "Controls", "Achievements", "Community", "Game", "Tools", "Graphics", "Tools", "Community"];
        let mut wrong = vec![];
        for name in tabs {
            let there = frame(&mut app, &ctx, time, vec![]);
            let at = there.iter().find(|(t, ..)| t == name).unwrap().1.center();
            seen(&mut app, time + 0.01, vec![egui::Event::PointerMoved(at), button(at, true)]);
            let mut pictures = vec![seen(&mut app, time + 0.02, vec![button(at, false)])];
            pictures.extend((1..30).map(|i| seen(&mut app, time + 0.02 + f64::from(i) / 60., vec![])));
            time += 2.;
            let rest = pictures.last().unwrap().clone();
            assert!(rest.len() > 5, "{name}: its words were not found: {rest:?}");
            let off: Vec<Vec<f32>> = pictures.iter().map(|p| {
                let mut all: Vec<f32> = p.iter().filter(|(_, w)| w.2 > 0).filter_map(|(k, w)| Some(w.0 - rest.get(k)?.0)).collect();
                all.sort_by(f32::total_cmp);
                all
            }).collect();
            println!("  how solid: {:?}", pictures.iter().take(8).map(|p| p.values().map(|w| w.2).max().unwrap_or(0)).collect::<Vec<_>>());
            let ends: Vec<_> = off.iter().map(|o| o.first().copied().zip(o.last().copied())).collect();
            println!("{name}: {:?}", ends.iter().take(16).map(|e| e.map_or("-".into(), |(a, b)| if (a - b).abs() < 0.01 { format!("{a:.2}") } else { format!("{a:.2}..{b:.2}") })).collect::<Vec<_>>());
            let mut last = f32::MAX;
            for (i, e) in ends.iter().enumerate() {
                let Some((a, b)) = *e else { continue };
                if b - a > 0.02 || a.abs().max(b.abs()) > last + 0.02 {
                    wrong.push(format!("{name} {i}: {a} to {b} after {last}"));
                }
                last = a.abs().max(b.abs());
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// How far on from the classic sunset the sky is.
    fn gone(app: &App) -> f32 {
        (app.sky.u - sky::CLASSIC).rem_euclid(16.)
    }

    /// It opens as it always did: Home, the classic sunset, dark menus, and no clock.
    #[test]
    fn it_opens_on_the_classic_sunset() {
        let (_, ctx, dir) = app("opens", 6);
        let mut app = App::new(Root::at(&dir), Some("en".into()), None);
        app.news.entered = true;
        app.news.last_try = feed::now();
        app.trophies.steam_look = Some(channel().1);
        app.sky.moves = Some(true);
        for i in 0..30 {
            frame(&mut app, &ctx, 1. + i as f64, vec![]);
        }
        assert_eq!((app.page, app.sky.u), (6, sky::CLASSIC));
        assert!(app.sky.tour.is_none() && !app.s.on("sky_clock") && !app.s.on("sky_seen"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The music's card comes to a pointer that rests on the speaker, not to one that passes over it; the wheel brings it at once.
    #[test]
    fn the_music_card_waits_for_the_pointer_to_rest() {
        let (mut app, ctx, dir) = app("music-rest", 6);
        frame(&mut app, &ctx, 1., vec![]);
        frame(&mut app, &ctx, 1.1, vec![]);
        let on = app.quick.speaker.unwrap();
        let on = pos2(on.right() - 10., on.center().y);
        let at = |app: &mut App, time: f64, event: egui::Event| {
            frame(app, &ctx, time, vec![event]);
            App::music_shown(&ctx).is_some()
        };
        assert!(!at(&mut app, 2., egui::Event::PointerMoved(on)));
        assert!(!at(&mut app, 2.3, egui::Event::PointerMoved(on)));
        // Gone before its time: the next visit waits anew.
        assert!(!at(&mut app, 2.4, egui::Event::PointerMoved(pos2(700., 300.))));
        assert!(!at(&mut app, 2.6, egui::Event::PointerMoved(on)));
        assert!(!at(&mut app, 2.9, egui::Event::PointerMoved(on)));
        assert!(at(&mut app, 3.2, egui::Event::PointerMoved(on)));
        for i in 0..50 {
            at(&mut app, 4. + f64::from(i) * 0.1, egui::Event::PointerMoved(pos2(700., 300.)));
        }
        assert!(!at(&mut app, 10., egui::Event::PointerMoved(on)));
        let wheel = egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: vec2(0., 1.), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: Default::default() };
        assert!(at(&mut app, 10.1, wheel));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_first_tab_shows_the_sky_once_and_lands_on_the_clock() {
        let (mut app, ctx, dir) = app("tour", 6);
        app.sky.moves = Some(true);
        press_tab(&mut app, &ctx, 1., "Graphics");
        assert!(app.sky.tour.is_some() && app.page == 2 && app.s.on("sky_seen"));
        let (mut time, mut was, mut most) = (1.02, 0., 0f32);
        let mut secs = 0.;
        while app.sky.tour.is_some() {
            time += 0.05;
            secs += 0.05;
            frame(&mut app, &ctx, time, vec![]);
            assert!(secs < 75., "it ends");
            if app.sky.tour.is_none() {
                break;
            }
            let now = gone(&app);
            // Forward, and never a leap: not at its end either. (Past the last stage it comes round again.)
            let step = (now - was).rem_euclid(16.);
            assert!(step < 0.03 || step > 15.99, "{was} {now}");
            most = most.max(step);
            if secs < 2. {
                assert!(now < 0.02, "it barely moves at first: {now}");
            }
            // Dark until it has all but come to rest.
            was = now;
        }
        assert!(most > 0.014 && secs > 15., "{most} {secs}");
        let off = (app.sky.u - app.clock_place()).abs();
        assert!(app.s.on("sky_clock") && off.min(16. - off) < 0.02);
        // Never again, though the clock is turned off.
        app.turn_clock();
        frame(&mut app, &ctx, time + 10., vec![]);
        press_tab(&mut app, &ctx, time + 20., "Tools");
        assert!(app.sky.tour.is_none() && !app.s.on("sky_clock"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_time_chosen_ends_the_tour_and_holds() {
        let (mut app, ctx, dir) = app("tour-taken", 6);
        app.sky.moves = Some(true);
        press_tab(&mut app, &ctx, 1., "Tools");
        for i in 0..100 {
            frame(&mut app, &ctx, 1.1 + i as f64 * 0.1, vec![]);
        }
        assert!(app.sky.tour.is_some() && gone(&app) > 0.5);
        let at = rail(&mut app, &ctx, 11.2);
        for (i, down) in [true, false].into_iter().enumerate() {
            frame(&mut app, &ctx, 11.3 + i as f64 * 0.1, vec![egui::Event::PointerMoved(at(9.)), button(at(9.), down)]);
        }
        assert_eq!((app.sky.tour.is_none(), app.s.get("sky"), app.s.on("sky_clock")), (true, "9", false));
        frame(&mut app, &ctx, 20., vec![]);
        assert_eq!(app.sky.u, 9.);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn without_animations_or_after_a_choice_there_is_no_tour() {
        for chosen in [false, true] {
            let (mut app, ctx, dir) = app(if chosen { "tour-chosen" } else { "tour-still" }, 6);
            app.sky.moves = Some(chosen);
            if chosen {
                app.choose_sky(8.);
            }
            press_tab(&mut app, &ctx, 1., "Game");
            frame(&mut app, &ctx, 9., vec![]);
            assert!(app.sky.tour.is_none() && app.s.on("sky_seen") && !app.s.on("sky_clock"));
            assert_eq!(app.sky.u, if chosen { 8. } else { sky::CLASSIC });
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    /// What a side panel's button opens: everything in it stands inside its width, in every language.
    #[test]
    fn the_small_one_keeps_to_its_width() {
        let (mut app, ctx, dir) = app("small", 5);
        app.s.set("sky_clock", "on");
        for lang in [Lang::Es, Lang::En, Lang::Pt, Lang::Fr, Lang::Pl, Lang::Ru, Lang::De, Lang::Tr, Lang::ZhCn, Lang::ZhTw] {
            app.lang = lang;
            let input = egui::RawInput { screen_rect: Some(area(0., 0., 600., 600.)), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                ui.scope_builder(egui::UiBuilder::new().max_rect(area(20., 20., 372., 500.)), |ui| app.sky_small(ui));
            });
            out.textures_delta.clear();
            let words: Vec<Rect> = out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.visual_bounding_rect()) } else { None }).collect();
            assert!(words.len() > 8 && words.iter().all(|r| r.left() >= 19. && r.right() <= 393.), "{lang:?} {words:?}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}    /// English has the United States' flag where the clock is the Americas', the United Kingdom's elsewhere.
    #[test]
    fn the_clock_of_the_americas_gives_english_its_american_flag() {
        for (west, american) in [(300, true), (480, true), (180, true), (600, true), (0, false), (-60, false), (-540, false), (720, false)] {
            assert_eq!(american_clock(west), american, "{west}");
        }
    }
