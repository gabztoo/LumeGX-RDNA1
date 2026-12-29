// LumeGX Vista — UI only. Keep the beta's play, tools and settings implementations.
use egui::{Pos2, ViewportCommand as VC};
fn area(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}
fn face(name: &str, size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(name.into()))
}
fn linear(p: &egui::Painter, r: Rect, a: Color32, b: Color32, down: bool) {
    let mut m = egui::Mesh::default();
    for (pt, col) in [
        (r.left_top(), a),
        (r.right_top(), if down { a } else { b }),
        (r.right_bottom(), b),
        (r.left_bottom(), if down { b } else { a }),
    ] {
        m.colored_vertex(pt, col);
    }
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(m);
}
/// A clickable area: a button, tab, card or control. It keeps the arrow, as Windows apps do;
/// their hover look says they can be clicked. Only links to web pages show the hand.
fn hit(ui: &egui::Ui, r: Rect, id: impl std::hash::Hash + std::fmt::Debug) -> egui::Response {
    let res = ui.interact(r, ui.scope_id().with(id), Sense::click());
    // Reached with Tab below the page's edge: the page scrolls to it.
    if res.gained_focus() {
        res.scroll_to_me(None);
    }
    note_glow(ui, &res);
    res
}

/// 0 -> 1 while the pointer rests on `res`, over a fifth of a second: hover colours fade in
/// and out instead of switching.
fn ease_hover(res: &egui::Response) -> f32 {
    res.ctx.animate_bool_with_time(res.id.with("fade"), res.hovered(), 0.2)
}

/// A clickable area's hover light, painted at the end of the frame over what the area drew.
#[derive(Clone)]
struct Glow {
    layer: egui::LayerId,
    clip: Rect,
    rect: Rect,
    from: Pos2,
    t: f32,
    /// Reached with Tab: a ring shows where the keyboard is.
    focus: bool,
}

const GLOWS: &str = "vista_glows";

/// Notes `res`'s hover light while it fades in or out. It starts where the pointer came in.
fn note_glow(ui: &egui::Ui, res: &egui::Response) {
    let ctx = &res.ctx;
    let key = res.id.with("glow");
    let t = ctx.animate_bool_with_time(key, res.hovered(), 0.35);
    let focus = res.has_focus();
    if t <= 0. {
        ctx.data_mut(|d| d.remove::<Pos2>(key));
        if !focus {
            return;
        }
    }
    let pointer = ctx.pointer_hover_pos().unwrap_or(res.rect.center());
    let from = ctx.data_mut(|d| *d.get_temp_mut_or_insert_with(key, || pointer));
    let glow = Glow { layer: res.layer_id, clip: ui.clip_rect(), rect: res.rect, from, t, focus };
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Vec<Glow>>(egui::Id::unique(GLOWS)).push(glow));
}

/// Paints the frame's hover lights: a soft warm light that spreads from where the pointer came
/// in across a card or button, and a soft halo behind a word or an icon with no box.
fn paint_glows(ctx: &egui::Context) {
    let glows = ctx.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<Vec<Glow>>(egui::Id::unique(GLOWS))));
    for g in glows {
        if g.focus {
            let ring = ctx.layer_painter(g.layer).with_clip_rect(g.clip);
            ring.rect_stroke(g.rect, 9., Stroke::new(2., c::FOCUS()), StrokeKind::Inside);
        }
        if g.t <= 0. {
            continue;
        }
        let small = g.rect.height() < 40.;
        let ease = 1. - (1. - g.t).powi(3);
        let (clip, center, radius, alpha) = if small {
            let reach = (g.rect.width().max(g.rect.height()) * 0.62).max(22.);
            (g.rect.expand(12.), g.rect.center(), reach * (0.55 + 0.45 * ease), 30.)
        } else {
            let far = [g.rect.left_top(), g.rect.right_top(), g.rect.left_bottom(), g.rect.right_bottom()]
                .into_iter()
                .map(|q| q.distance(g.from))
                .fold(0., f32::max);
            (g.rect.shrink(2.), g.from, far * (0.2 + 0.95 * ease), 26.)
        };
        let painter = ctx.layer_painter(g.layer).with_clip_rect(clip.intersect(g.clip));
        let tone = c::GLOW();
        let warm = |a: f32| Color32::from_rgba_unmultiplied(tone.r(), tone.g(), tone.b(), (a * g.t).round() as u8);
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(center, warm(alpha));
        let n = 40;
        for (ring, share, a) in [(0, 0.45, alpha * 0.55), (1, 1.0, 0.)] {
            let _ = ring;
            for i in 0..n {
                let angle = i as f32 / n as f32 * std::f32::consts::TAU;
                mesh.colored_vertex(center + vec2(angle.cos(), angle.sin()) * radius * share, warm(a));
            }
        }
        for i in 0..n as u32 {
            let j = (i + 1) % n as u32;
            mesh.add_triangle(0, 1 + i, 1 + j);
            mesh.add_triangle(1 + i, 1 + n as u32 + i, 1 + n as u32 + j);
            mesh.add_triangle(1 + i, 1 + n as u32 + j, 1 + j);
        }
        painter.add(mesh);
    }
}
fn txt(p: &egui::Painter, pt: Pos2, s: &str, f: FontId, col: Color32) -> Rect {
    if is_icon_font(&f) && draw_icon(p, pt + vec2(f.size / 2., 0.), s, f.size, col) {
        return Rect::from_min_size(pt - vec2(0., f.size / 2.), vec2(f.size, f.size));
    }
    p.text(pt, Align2::LEFT_CENTER, s, f, col)
}
fn center(p: &egui::Painter, pt: Pos2, s: &str, f: FontId, col: Color32) {
    if is_icon_font(&f) && draw_icon(p, pt, s, f.size, col) {
        return;
    }
    p.text(pt, Align2::CENTER_CENTER, s, f, col);
}
fn gradient_btn(p: &egui::Painter, r: Rect, a: Color32, b: Color32) {
    let center = r.shrink2(vec2(9., 0.));
    p.rect_filled(area(r.left(), r.top(), 18., r.height()), 9., a);
    p.rect_filled(area(r.right() - 18., r.top(), 18., r.height()), 9., b);
    linear(p, center, a, b, false);
}
/// A language's flag, small, drawn (no picture files).
fn flag(p: &egui::Painter, r: Rect, lang: Lang) {
    let p = p.with_clip_rect(r.intersect(p.clip_rect()));
    let rgb = Color32::from_rgb;
    match lang {
        Lang::En => {
            let (red, blue) = (rgb(191, 38, 56), rgb(44, 49, 110));
            p.rect_filled(r, 0., c::WHITE);
            let h = r.height() / 7.;
            for i in [0, 2, 4, 6] {
                p.rect_filled(area(r.left(), r.top() + h * i as f32, r.width(), h), 0., red);
            }
            let canton = area(r.left(), r.top(), r.width() * 0.44, h * 4.);
            p.rect_filled(canton, 0., blue);
            for (x, y) in [(0.25, 0.28), (0.75, 0.28), (0.5, 0.52), (0.25, 0.76), (0.75, 0.76)] {
                let at = pos2(canton.left() + canton.width() * x, canton.top() + canton.height() * y);
                p.circle_filled(at, 0.7, c::WHITE);
            }
        }
        Lang::Pt => {
            p.rect_filled(r, 0., rgb(0, 148, 64));
            let (m, x, y) = (r.center(), r.width() * 0.41, r.height() * 0.38);
            p.add(egui::Shape::convex_polygon(
                vec![pos2(m.x - x, m.y), pos2(m.x, m.y - y), pos2(m.x + x, m.y), pos2(m.x, m.y + y)],
                rgb(255, 203, 0),
                Stroke::NONE,
            ));
            p.circle_filled(m, r.height() * 0.24, rgb(48, 38, 129));
        }
        Lang::Es => {
            p.rect_filled(r, 0., rgb(198, 11, 30));
            p.rect_filled(area(r.left(), r.top() + r.height() * 0.25, r.width(), r.height() * 0.5), 0., rgb(255, 196, 0));
        }
        Lang::Fr => bands(&p, r, false, [rgb(0, 38, 153), c::WHITE, rgb(225, 0, 15)]),
        Lang::Ru => bands(&p, r, true, [c::WHITE, rgb(0, 57, 166), rgb(213, 43, 30)]),
        Lang::De => bands(&p, r, true, [rgb(20, 20, 20), rgb(221, 0, 0), rgb(255, 206, 0)]),
        Lang::Pl => {
            p.rect_filled(r, 0., c::WHITE);
            p.rect_filled(area(r.left(), r.center().y, r.width(), r.height() / 2.), 0., rgb(220, 20, 60));
        }
        Lang::Tr => {
            let red = rgb(227, 10, 23);
            p.rect_filled(r, 0., red);
            let m = pos2(r.left() + r.width() * 0.38, r.center().y);
            p.circle_filled(m, r.height() * 0.3, c::WHITE);
            p.circle_filled(m + vec2(r.height() * 0.09, 0.), r.height() * 0.24, red);
            p.circle_filled(m + vec2(r.height() * 0.42, 0.), r.height() * 0.09, c::WHITE);
        }
        Lang::ZhCn => {
            let gold = rgb(255, 222, 0);
            p.rect_filled(r, 0., rgb(222, 41, 16));
            let m = pos2(r.left() + r.width() * 0.22, r.top() + r.height() * 0.32);
            p.circle_filled(m, r.height() * 0.17, gold);
            for (x, y) in [(0.40, 0.12), (0.48, 0.26), (0.48, 0.44), (0.40, 0.58)] {
                p.circle_filled(pos2(r.left() + r.width() * x, r.top() + r.height() * y), 0.8, gold);
            }
        }
        Lang::ZhTw => {
            p.rect_filled(r, 0., rgb(254, 0, 0));
            let canton = area(r.left(), r.top(), r.width() / 2., r.height() / 2.);
            p.rect_filled(canton, 0., rgb(0, 0, 149));
            p.circle_filled(canton.center(), canton.height() * 0.3, c::WHITE);
        }
    }
    p.rect_stroke(r, 1.5, Stroke::new(1., Color32::from_black_alpha(90)), StrokeKind::Inside);
}
/// The music's level from the slider (0..100 %), up to `music_cap` (a hidden setting, in
/// percent of full; 35 by default, so the slider's 60 % default is about a fifth of full and the
/// music never starts loud).
fn music_gain(s: &Settings) -> f32 {
    let level = s.get("music_volume").parse::<f32>().unwrap_or(60.).clamp(0., 100.);
    let cap = s.get("music_cap").parse::<f32>().unwrap_or(35.).clamp(0., 100.);
    cap / 100. * level / 100.
}
/// The intro sound's level: 0.18 of full at the slider's top and never more, less as the slider
/// goes down, none with the music off.
fn intro_gain(s: &Settings) -> f32 {
    let level = s.get("music_volume").parse::<f32>().unwrap_or(60.).clamp(0., 100.);
    if s.on("music") { 0.18 * level / 100. } else { 0. }
}
/// A heart, `size` across, centred on `at`: two round lobes and a point below.
fn heart(p: &egui::Painter, at: Pos2, size: f32, color: Color32) {
    let r = size * 0.27;
    let left = at + vec2(-size * 0.22, -size * 0.12);
    let right = at + vec2(size * 0.22, -size * 0.12);
    p.circle_filled(left, r, color);
    p.circle_filled(right, r, color);
    p.add(egui::Shape::convex_polygon(
        vec![left + vec2(-r * 0.97, r * 0.25), right + vec2(r * 0.97, r * 0.25), at + vec2(0., size * 0.5)],
        color,
        Stroke::NONE,
    ));
}
/// Three equal bands: side by side, or (`stacked`) one over another.
fn bands(p: &egui::Painter, r: Rect, stacked: bool, colors: [Color32; 3]) {
    for (i, color) in colors.into_iter().enumerate() {
        let i = i as f32;
        let band = if stacked {
            area(r.left(), r.top() + r.height() * i / 3., r.width(), r.height() / 3. + 0.5)
        } else {
            area(r.left() + r.width() * i / 3., r.top(), r.width() / 3. + 0.5, r.height())
        };
        p.rect_filled(band, 0., color);
    }
}
/// The tabs along the top, each with the pages behind it: the first is the one it opens.
/// What is changed often has a tab of its own; what is opened now and then is under More.
const TABS: [&[usize]; 5] = [&[6], &[2, 1], &[3], &[0], &[TROPHIES, 7, 5, 4]];

/// The tab `page` is behind.
fn tab_of(page: usize) -> usize {
    TABS.iter().position(|pages| pages.contains(&page)).unwrap_or(0)
}

/// The page `by` steps from `page`, through every page in the tabs' order and round again.
fn page_beside(page: usize, by: isize) -> usize {
    let all = TABS.concat();
    let at = all.iter().position(|&p| p == page).unwrap_or(0) as isize;
    all[(at + by).rem_euclid(all.len() as isize) as usize]
}

/// The widest a page of settings gets: wider, a label and its value drift apart.
const SETTINGS_WIDTH: f32 = 980.;

impl App {
    /// Opens tab `i`; the one already open keeps its page.
    fn open_tab(&mut self, i: usize) {
        if tab_of(self.page) != i {
            self.page = TABS[i][0];
        }
    }
    fn tab_name(&self, i: usize) -> &'static str {
        match i {
            0 => self.tr("Inicio", "Início", "Home"),
            1 => self.tr("Gráficos", "Gráficos", "Graphics"),
            2 => self.t("tab_controls"),
            3 => self.t("tab_game"),
            _ => self.tr("Más", "Mais", "More"),
        }
    }
    /// A page's name and icon in the row under the tabs.
    fn page_name(&self, page: usize) -> (&'static str, &'static str) {
        match page {
            1 => (self.t("tab_display"), "\u{e7f4}"),
            2 => (self.t("tab_quality"), "\u{e735}"),
            4 => (self.t("tab_advanced"), "\u{e9e9}"),
            5 => (self.t("tab_tools"), "\u{e713}"),
            7 => (self.tr("Comunidad", "Comunidade", "Community"), "\u{e8bd}"),
            TROPHIES => (self.tr("Logros", "Conquistas", "Achievements"), CUP),
            _ => (self.tab_name(tab_of(page)), ""),
        }
    }
    /// The row under the tabs: the pages of a tab that has more than one, all in sight.
    fn subtabs(&mut self, ui: &mut egui::Ui) {
        let r = ui.max_rect();
        let p = ui.painter().clone();
        let font = face("semibold", 14.);
        let names: Vec<_> = TABS[tab_of(self.page)].iter().map(|&page| (page, self.page_name(page))).collect();
        let wide = |name: &str| p.layout_no_wrap(name.into(), font.clone(), c::WHITE).size().x + 52.;
        let all: f32 = names.iter().map(|(_, (name, _))| wide(name) + 6.).sum::<f32>() - 6.;
        let mut x = r.center().x - all / 2.;
        for (page, (name, glyph)) in names {
            let b = area(x, r.center().y - 17., wide(name), 34.);
            x = b.right() + 6.;
            let mut res = hit(ui, b, ("page", page));
            let on = page == self.page;
            p.rect_filled(b, 9., if on { c::FIELD() } else { c::CARD().gamma_multiply(ease_hover(&res)) });
            center(&p, b.left_center() + vec2(22., 0.), glyph, icon(12.5), if on { c::CORAL() } else { c::SUB() });
            txt(&p, b.left_center() + vec2(38., 0.), name, font.clone(), if on { c::WHITE } else { c::SUB() });
            if let Some(kind) = self.highlights.tab(page) {
                kind.dot(&p, b.right_top() + vec2(-7., 7.));
                res = res.on_hover_text(self.tr("Hay novedades", "Há novidades", "What's new"));
            }
            if res.clicked() {
                self.page = page;
            }
        }
    }
    fn tr(&self, es: &'static str, pt: &'static str, en: &'static str) -> &'static str {
        match self.lang {
            Lang::Es => es,
            Lang::Pt => pt,
            Lang::En => en,
            later => crate::texts::inline(later, en),
        }
    }
    /// Scales everything in the window to `z` (1 or 1.25), and the window with it, as far as
    /// the screen allows. A maximized window keeps its size.
    /// Starts a change of everything in the window to scale `z` (1 or 1.25), and of the window
    /// with it, as far as the screen allows; `step_zoom` plays it over a quarter second. A
    /// maximized window keeps its size.
    fn set_zoom(&mut self, ctx: &egui::Context, z: f32) {
        // A change still playing ends where it was going before the next one starts.
        let old = self.zoom_anim.take().map_or(ctx.zoom_factor(), |(_, to, sizes, _)| {
            if let Some((_, end)) = sizes {
                ctx.send_viewport_cmd(VC::InnerSize(end / ctx.zoom_factor()));
            }
            ctx.set_zoom_factor(to);
            to
        });
        if (z - old).abs() < 0.01 {
            return;
        }
        let (inner, monitor, maxed) = ctx.input(|i| {
            let v = i.viewport();
            (v.inner_rect, v.monitor_size, v.maximized.unwrap_or(false))
        });
        // Sizes are kept in the window's own pixels (egui's points at this scale, times it).
        let sizes = inner.filter(|_| !maxed).map(|inner| {
            let now = inner.size() * old;
            if old < 1.01 {
                self.zoom_base = Some(now);
            }
            let mut to = match (z < 1.01, self.zoom_base) {
                (true, Some(base)) => base,
                _ => now * (z / old),
            };
            if let Some(screen) = monitor {
                to = to.min(screen * old * 0.94);
            }
            (now, to)
        });
        self.zoom_anim = Some((old, z, sizes, ctx.input(|i| i.time)));
        ctx.request_repaint();
    }
    /// One frame of a change of scale: the scale inside and the window's size move together,
    /// so what is on screen grows (or shrinks) evenly rather than jumping.
    fn step_zoom(&mut self, ctx: &egui::Context) {
        // A quick fade through the page's own dark colour: it covers the window, the scale and
        // the size change at once underneath (Windows shows a resized window's new edge before
        // the page is drawn at its new size), and the page fades back in at the new scale.
        const OUT: f64 = 0.09; // fading to cover
        const MOST: f64 = 0.35; // longest wait for the window to reach its new size
        const BACK: f64 = 0.18; // fading back in
        let Some((_, to, sizes, start)) = self.zoom_anim else { return };
        let now = ctx.input(|i| i.time);
        let elapsed = now - start;
        let shown = ctx.zoom_factor();
        let key = egui::Id::unique("vista_zoom_back_at");
        let cover = if elapsed < OUT {
            ctx.data_mut(|d| d.remove::<f64>(key));
            (elapsed / OUT) as f32
        } else {
            if (shown - to).abs() > 0.001 {
                if let Some((_, end)) = sizes {
                    ctx.send_viewport_cmd(VC::InnerSize(vec2(end.x.round(), end.y.round()) / shown));
                }
                ctx.set_zoom_factor(to);
            }
            // The way back in starts once the window has its new size, or after MOST at most.
            let back_at = ctx.data(|d| d.get_temp::<f64>(key)).or_else(|| {
                let settled = sizes.is_none_or(|(_, end)| {
                    ctx.input(|i| i.viewport().inner_rect.is_some_and(|r| (r.width() * shown - end.x).abs() < 3.))
                });
                (settled || elapsed > OUT + MOST).then(|| {
                    ctx.data_mut(|d| d.insert_temp(key, now + 0.03));
                    now + 0.03
                })
            });
            match back_at {
                None => 1.,
                Some(at) => {
                    let b = ((now - at) / BACK).clamp(0., 1.) as f32;
                    if b >= 1. {
                        self.zoom_anim = None;
                        ctx.data_mut(|d| d.remove::<f64>(key));
                    }
                    1. - b * b * (3. - 2. * b)
                }
            }
        };
        if cover > 0. {
            let screen = ctx.content_rect();
            egui::Area::new(egui::Id::unique("vista_zoom_cover"))
                .order(egui::Order::Tooltip)
                .fixed_pos(screen.min)
                .interactable(false)
                .show(ctx, |ui| {
                    ui.painter().rect_filled(screen.expand(4.), 0., c::PAGE().gamma_multiply(cover));
                });
        }
        ctx.request_repaint();
    }
    /// Chinese needs a font of its own: added the first time Chinese text is to be shown.
    fn want_chinese(&mut self, ctx: &egui::Context) {
        if !self.cjk {
            self.cjk = true;
            chinese_font(ctx, self.lang == Lang::ZhTw);
        }
    }
    fn topbar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let r = ui.max_rect();
        // A painter of its own: the logo below takes the `ui` for itself.
        let p = &ui.painter().clone();
        let cy = r.center().y;
        let l = r.left();
        let w = r.width();
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let drag = ui.interact(r, ui.scope_id().with("drag"), Sense::click_and_drag());
        if drag.drag_started() && !ctx.input(|i| i.pointer.press_origin().is_some_and(|o| o.y < 5.))
        {
            ctx.send_viewport_cmd(VC::StartDrag);
        }
        if drag.double_clicked() {
            ctx.send_viewport_cmd(VC::Maximized(!maximized));
        }
        // The logo rests as LGX and opens to LumeGX while the pointer is on it.
        let brand = hit(ui, area(l + 13., cy - 21., 170., 42.), "brand");
        if brand.clicked() {
            self.page = 6;
        }
        ui.scope_builder(egui::UiBuilder::new().max_rect(area(l + 20., cy - 16., 168., 32.)), |ui| {
            lumegx_hero::LgxLogo::new("nav")
                .style(lumegx_hero::LogoStyle::EclipseToSun)
                .font_size(if w < 990. { 19. } else { 21. })
                .icon_size(32.)
                .gap(7.)
                .trigger(lumegx_hero::Trigger::Manual(true))
                .glow(if c::ember() { 0. } else { 0.35 + 0.6 * ease_hover(&brand) })
                .show(ui);
        });
        if self.lang.chinese() {
            self.want_chinese(ctx);
        }
        let right = r.right() - 117.;
        // The language's name where the bar has room for it, its two letters where not.
        let named = p.layout_no_wrap(self.lang.name().into(), strong(), c::TEXT()).size().x + 56.;
        let lang_width = if w >= 1040. && (named <= 125. || w >= 1110.) { named } else { 82. };
        let lang = area(right - lang_width, cy - 16., lang_width - 7., 32.);
        let res = hit(ui, lang, "language").on_hover_text(self.t("lang_tip"));
        if res.hovered() {
            p.rect_filled(lang, 6., c::FIELD());
        }
        flag(p, area(lang.left() + 4., cy - 6.5, 19., 13.), self.lang);
        let label = if lang_width > 82. {
            self.lang.name()
        } else {
            match self.lang {
                Lang::En => "EN",
                Lang::Pt => "BR",
                Lang::Es => "ES",
                Lang::Fr => "FR",
                Lang::Pl => "PL",
                Lang::Ru => "RU",
                Lang::De => "DE",
                Lang::Tr => "TR",
                Lang::ZhCn => "简",
                Lang::ZhTw => "繁",
            }
        };
        txt(p, pos2(lang.left() + 29., cy), label, strong(), c::TEXT());
        center(
            p,
            pos2(lang.right() - 11., cy),
            "\u{e70d}",
            icon(7.),
            c::SUB(),
        );
        egui::Popup::menu(&res).width(180.).show(|ui| {
            ui.set_min_width(170.);
            // The list names the Chinese languages in Chinese.
            self.want_chinese(ctx);
            for lang in Lang::ALL {
                // Room on the left for the language's flag, painted over the row.
                let row = ui.selectable_label(lang == self.lang, RichText::new(format!("          {}", lang.name())).font(body()));
                flag(ui.painter(), area(row.rect.left() + 7., row.rect.center().y - 6.5, 19., 13.), lang);
                if row.clicked() {
                    self.lang = lang;
                    if let Err(e) = std::fs::write(self.root.dir.join("LumeVista.lang"), lang.code()) {
                        self.say(e.to_string(), Kind::Warning);
                    }
                    ui.close();
                    ctx.request_repaint();
                }
            }
        });
        // The window's scale, 100 % or 125 %: everything in it with it, text, icons and
        // pictures, and the window as much bigger. Its corners open outwards at 125 %.
        // The saved scale is put back as the window is made (main.rs); its 100 % size is known.
        if !self.zoom_ready {
            self.zoom_ready = true;
            if ctx.zoom_factor() > 1.05 {
                self.zoom_base = Some(vec2(1160., 736.));
            }
        }
        self.step_zoom(ctx);
        let big_now = self.zoom_anim.map_or(ctx.zoom_factor(), |(_, to, _, _)| to) > 1.05;
        let zoom_btn = area(lang.left() - 40., cy - 16., 34., 32.);
        let zr = hit(ui, zoom_btn, "zoom").on_hover_text(if big_now { "125 %" } else { "100 %" });
        let zf = ease_hover(&zr);
        if zf > 0. {
            p.rect_filled(zoom_btn, 6., c::FIELD().gamma_multiply(zf));
        }
        let grow = ctx.animate_bool_with_time(egui::Id::unique("vista_zoom_icon"), big_now, 0.25);
        let m = zoom_btn.center();
        let line = c::SUB().lerp_to_gamma(c::WHITE, grow.max(zf * 0.7));
        p.rect_stroke(Rect::from_center_size(m, vec2(8., 8.)), 1.5, Stroke::new(1.3, line), StrokeKind::Middle);
        let off = 6.5 + 2.5 * grow;
        for (sx, sy) in [(-1., -1.), (1., -1.), (-1., 1.), (1., 1.)] {
            let corner = m + vec2(sx * off, sy * off);
            p.line_segment([corner, corner - vec2(sx * 3.2, 0.)], Stroke::new(1.5, line));
            p.line_segment([corner, corner - vec2(0., sy * 3.2)], Stroke::new(1.5, line));
        }
        if zr.clicked() {
            let z = if big_now { 1.0 } else { 1.25 };
            self.set_zoom(ctx, z);
            let _ = std::fs::write(self.root.dir.join("LumeVista.zoom"), if big_now { "100" } else { "125" });
        }
        // The window's look, LumeGX or Ember: a dot in the two looks' colours, the one in use filled.
        let look_btn = area(zoom_btn.left() - 38., cy - 16., 34., 32.);
        let look = hit(ui, look_btn, "look").on_hover_text(if c::ember() { "Ember  →  LumeGX" } else { "LumeGX  →  Ember" });
        let lf = ease_hover(&look);
        if lf > 0. {
            p.rect_filled(look_btn, 6., c::FIELD().gamma_multiply(lf));
        }
        let m = look_btn.center();
        #[cfg(test)]
        ctx.data_mut(|d| d.insert_temp(egui::Id::unique("look_at"), m));
        p.circle_filled(m, 6.5, c::CORAL());
        p.with_clip_rect(area(m.x, m.y - 9., 9., 18.)).circle_filled(m, 6.5, c::PAGE());
        p.circle_stroke(m, 7., Stroke::new(1.4, c::SUB().lerp_to_gamma(c::WHITE, lf * 0.7)));
        if look.clicked() {
            self.s.set("theme", if c::ember() { "lumegx" } else { "ember" });
            ctx.request_repaint();
        }
        // PLAY, on every page but Home, which has its own.
        let mut end = look_btn.left();
        if self.page != 6 {
            let title = self.t("play").to_uppercase();
            let wide = p.layout_no_wrap(title, face("cond", 14.), c::WHITE).size().x + 50.;
            let play = area(end - 10. - wide, cy - 17., wide, 34.);
            self.play_cta(ui, play);
            end = play.left();
        }
        let labels: [&str; TABS.len()] = std::array::from_fn(|i| self.tab_name(i));
        let font = face("semibold", if w < 990. { 14. } else { 15. });
        let widths = labels.map(|name| p.layout_no_wrap(name.into(), font.clone(), c::WHITE).size().x);
        let mut x = l + if w < 990. { 180. } else { 205. };
        let interval = ((end - x - 14. - widths.iter().sum::<f32>()) / labels.len() as f32).clamp(8., 34.);
        for (i, name) in labels.iter().enumerate() {
            let active = i == tab_of(self.page);
            let rect = area(x - interval * 0.45, r.top() + 3., widths[i] + interval * 0.9, r.height() - 6.);
            let mut hint = format!("Ctrl+{}", i + 1);
            if let Some(kind) = TABS[i].iter().find_map(|&page| self.highlights.tab(page)) {
                kind.dot(p, pos2(x + widths[i] + 3., cy - 11.));
                hint.push_str(self.tr("  ·  Hay novedades", "  ·  Há novidades", "  ·  What's new"));
            }
            let nav = hit(ui, rect, ("nav", i)).on_hover_text(hint);
            if nav.clicked() {
                self.open_tab(i);
            }
            let tone = if active { c::WHITE } else { c::SUB().lerp_to_gamma(c::WHITE, ease_hover(&nav)) };
            txt(p, pos2(x, cy), name, font.clone(), tone);
            if active {
                p.rect_filled(area(x - 1., r.bottom() - 3., widths[i] + 2., 3.), 1.5, c::CORAL());
            }
            x += widths[i] + interval;
        }
        p.vline(right + 1., cy - 10.0..=cy + 10., Stroke::new(1., c::LINE()));
        for (i, (glyph, action)) in [
            ("\u{e921}", VC::Minimized(true)),
            (
                if maximized { "\u{e923}" } else { "\u{e922}" },
                VC::Maximized(!maximized),
            ),
            ("\u{e8bb}", VC::Close),
        ]
        .into_iter()
        .enumerate()
        {
            let cell = area(right + 5. + 35. * i as f32, cy - 16., 33., 32.);
            let h = hit(ui, cell, ("window", i));
            let f = ease_hover(&h);
            if f > 0. {
                p.rect_filled(cell, 6., (if i == 2 { c::ACCENT() } else { c::FIELD() }).gamma_multiply(f));
            }
            center(p, cell.center(), glyph, icon(8.), c::TEXT());
            if h.clicked() {
                ctx.send_viewport_cmd(action);
            }
        }
    }
    /// PLAY; where something is missing, the button that puts it right: on Home by its name, along
    /// the top still as PLAY, but dark and with a mark.
    fn play_cta(&mut self, ui: &egui::Ui, r: Rect) {
        let p = ui.painter();
        let lack = self.lacking();
        let big = r.height() > 40.;
        let enabled = self.task.is_none() && self.share_rx.is_none() && self.folder_rx.is_none();
        let response = hit(ui, r, "play").on_hover_text(lack.map_or_else(|| self.t("play_tip").to_owned(), |lack| self.lack_says(lack)));
        let f = if enabled { ease_hover(&response) } else { 0. };
        let marked = lack.is_some() && !big;
        if marked {
            p.rect_filled(r, 9., c::FIELD().lerp_to_gamma(c::FIELD_HOVER(), f));
            p.rect_stroke(r, 9., Stroke::new(1., c::GOLD().gamma_multiply(0.6)), StrokeKind::Inside);
        } else {
            let (a, b) = if !enabled {
                (c::OFF(), c::OFF())
            } else if response.is_pointer_button_down_on() {
                (c::ACCENT_DOWN(), c::ACCENT())
            } else {
                (
                    c::PINK().lerp_to_gamma(c::ACCENT_HOVER(), f),
                    c::PLAY_END().lerp_to_gamma(Color32::from_rgb(255, 148, 74), f),
                )
            };
            gradient_btn(p, r, a, b);
        }
        if let Some(lack) = lack.filter(|_| big) {
            fit(p, r.shrink2(vec2(14., 0.)), Align2::CENTER_CENTER, &self.lack_button(lack).to_uppercase(), face("cond", 20.), c::WHITE);
        } else {
            let title = self.t("play").to_uppercase();
            // As big as the button: Home's, or the small one along the top.
            let k = (r.height() / 48.).clamp(0.7, 1.2);
            let font = face("cond", 20. * k);
            let x = r.center().x - (p.layout_no_wrap(title.clone(), font.clone(), c::WHITE).size().x + 25. * k) / 2.;
            let y = r.center().y;
            if marked {
                center(p, pos2(x + 6. * k, y), "\u{e7ba}", icon(13.), c::GOLD());
            } else {
                p.add(egui::Shape::convex_polygon(vec![pos2(x, y - 8. * k), pos2(x + 13. * k, y), pos2(x, y + 8. * k)], c::WHITE, Stroke::NONE));
            }
            txt(p, pos2(x + 25. * k, y - 1.), &title, font, if marked { c::SUB() } else { c::WHITE });
        }
        if enabled && response.clicked() {
            match lack {
                Some(lack) => self.put_right(lack),
                None => self.play(ui.ctx(), 0),
            }
        }
    }
    fn bottom(&mut self, ui: &mut egui::Ui) {
        let r = ui.max_rect();
        let p = ui.painter();
        let cy = r.center().y;
        p.hline(r.x_range(), r.top(), Stroke::new(1., c::LINE()));
        let gpu = self
            .hw
            .as_ref()
            .map(|h| format!("{}   ·   {:.0} GB", h.gpu, h.vram_gb))
            .unwrap_or_else(|| self.t("reco_wait").into());
        center(p, pos2(r.left() + 34., cy), "\u{e950}", icon(12.), c::SUB());
        let g = txt(p, pos2(r.left() + 52., cy), &gpu, strong(), c::SUB());
        // At the right the music, on or off (its level is under Tools), and the game's folder.
        let note = area(r.right() - 48., cy - 15., 30., 30.);
        let music = hit(ui, note, "music_switch").on_hover_text(self.t("music_toggle"));
        if music.clicked() {
            self.s.set("music", if self.s.on("music") { "off" } else { "on" });
            self.music_switched();
        }
        let on = self.s.on("music");
        center(p, note.center(), "\u{e767}", icon(15.), if on { c::SUB().lerp_to_gamma(c::WHITE, ease_hover(&music)) } else { c::DIM() });
        if !on {
            p.line_segment([note.center() + vec2(-8., 8.), note.center() + vec2(8., -8.)], Stroke::new(1.6, c::DIM()));
        }
        let (says, tone) = if self.game_was_running {
            (self.tr("El juego está abierto", "O jogo está aberto", "The game is running").to_owned(), c::GOOD())
        } else if let Some(lack) = self.lacking() {
            (self.lack_says(lack), c::GOLD())
        } else {
            // The end of the path tells one copy of the game from another.
            let dir = std::path::Path::new(self.s.get("game_dir").trim());
            let tail: Vec<_> = dir.iter().rev().take(2).map(|part| part.to_string_lossy()).collect();
            (tail.into_iter().rev().collect::<Vec<_>>().join("\\"), c::GOOD())
        };
        let room = area(r.center().x + 30., cy - 14., note.left() - 12. - r.center().x - 30., 28.);
        let wide = p.layout_no_wrap(says.clone(), strong(), c::SUB()).size().x.min(room.width() - 18.);
        let state = Rect::from_min_max(pos2(room.right() - wide - 18., room.top()), room.max);
        let whole = hit(ui, state.expand2(vec2(5., 0.)), "game_state").on_hover_text(self.s.get("game_dir"));
        p.circle_filled(pos2(state.left() + 5., cy), 4., tone);
        fit(p, Rect::from_min_max(pos2(state.left() + 18., state.top()), state.max), Align2::LEFT_CENTER, &says, strong(), c::SUB().lerp_to_gamma(c::WHITE, ease_hover(&whole)));
        if whole.clicked() {
            self.page = 0;
        }
        let vista_update = self.hub.vista.candidate(false).filter(|r| r.newer(update::VISTA));
        let (info, col) = match (&self.check, vista_update) {
            (Check::New(rel), _) => (fmt(self.t("upd_banner"), &[&rel.version_text()]), c::CORAL()),
            (_, Some(rel)) => (format!("Vista  ·  {}",fmt(self.t("upd_banner"), &[&rel.version_text()])), c::CORAL()),
            _ => (format!("LumeGX  v{}", self.root.version), c::SUB()),
        };
        let tw = p.layout_no_wrap(info.clone(), strong(), col).size().x;
        if state.left() - g.right() > tw + 52. {
            p.vline(
                g.right() + 17.,
                cy - 8.0..=cy + 8.,
                Stroke::new(1., c::FIELD_LINE()),
            );
            let t = txt(p, pos2(g.right() + 34., cy), &info, strong(), col);
            if hit(ui, t.expand(6.), "ver")
                .on_hover_text(self.t("t_update"))
                .clicked()
            {
                self.page = 5; self.hub.jump=true;
            }
        }
    }
    /// One row of Home's quick settings: its name and value; what a press opens is the caller's.
    fn quick_row(ui: &egui::Ui, r: Rect, key: &str, (label, glyph): (&str, &str), shown: &str, enabled: bool) -> egui::Response {
        let p = ui.painter();
        let h = if enabled { hit(ui, r, ("quick", key)) } else { ui.interact(r, ui.scope_id().with(("quick", key)), Sense::hover()) };
        let open = enabled && egui::Popup::menu(&h).is_open();
        let lit = if open { 1. } else if enabled { ease_hover(&h) } else { 0. };
        p.rect_filled(r, 9., c::FIELD().gamma_multiply(lit));
        let cy = r.center().y;
        center(p, pos2(r.left() + 24., cy), glyph, icon(14.), if enabled { c::CORAL() } else { c::DIM() });
        let left = r.left() + 46.;
        let half = (r.width() - 46. - 36.) * 0.46;
        fit(p, area(left, cy - 14., half, 28.), Align2::LEFT_CENTER, label, face("semibold", 14.), c::SUB());
        let value = Rect::from_min_max(pos2(left + half + 12., cy - 14.), pos2(r.right() - 36., cy + 14.));
        fit(p, value, Align2::RIGHT_CENTER, shown, face("head", 15.5), if enabled { c::WHITE } else { c::DIM() });
        center(p, pos2(r.right() - 18., cy), "\u{e70d}", icon(8.), c::SUB());
        h
    }
    fn quick(&mut self, ui: &egui::Ui, r: Rect, key: &str, look: (&str, &str), enabled: bool) {
        let value = self.label_of(key, self.s.get(key));
        let h = Self::quick_row(ui, r, key, look, value.split(" (").next().unwrap_or(&value), enabled);
        if !enabled {
            return;
        }
        // The choices (with their filesystem checks for which upscalers are
        // there) are made only while the popup is open, not every frame
        // Home is shown.
        // With both of HelixSR's networks there, each DLSS mode is offered on either.
        let networks = key == "upscaler" && !self.has_rtx && play::helixsr_k_dll(self.root.layer.as_ref()).is_some();
        let wide = if networks { 390. } else { 300. };
        egui::Popup::menu(&h).align(egui::RectAlign::BOTTOM_END).width(wide).show(|ui| {
            if !networks {
                return self.choice_list(ui, key, wide - 16.);
            }
            let cached = self.choices(key);
            let (choices, labels) = &*cached;
            ui.set_min_width(wide - 16.);
            egui::ScrollArea::vertical().max_height(275.).show(ui, |ui| {
                for (v, name) in choices.iter().zip(labels.iter()) {
                    if v.starts_with("dlss ") {
                        self.network_row(ui, v, name.trim_end_matches(" (HelixSR)"));
                    } else if ui.selectable_label(self.s.get(key) == v, RichText::new(name).font(body())).clicked() {
                        self.set_choice(key, v);
                        ui.close();
                        ui.ctx().request_repaint();
                    }
                }
            });
        });
    }
    /// A DLSS mode of the upscaling list with HelixSR's two networks to run it on: a press picks both.
    fn network_row(&mut self, ui: &mut egui::Ui, mode: &str, name: &str) {
        // Without the "(default)" some languages have after it.
        let model_e = self.t("v_model_e").split(['(', '（']).next().unwrap_or_default().trim();
        ui.horizontal(|ui| {
            ui.add_space(ui.spacing().button_padding.x);
            ui.label(RichText::new(name).font(body()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for (model, text) in [("k", "Preset K"), ("e", model_e)] {
                    let on = self.s.get("upscaler") == mode && self.s.get("dlss_model") == model;
                    let choice = ui.selectable_label(on, RichText::new(text).font(body()));
                    if choice.on_hover_text(self.t("dlss_model_note")).clicked() {
                        self.set_choice("upscaler", mode);
                        self.set_choice("dlss_model", model);
                        ui.close();
                        ui.ctx().request_repaint();
                    }
                }
            });
        });
    }
    /// The profile's row: the one in use, all of them to pick, and the suggestion for this PC.
    fn quick_profile(&mut self, ui: &egui::Ui, r: Rect) {
        let now = profiles::detect(&self.s, &self.profile_host());
        let shown = now.map_or("prof_custom", |id| profiles::profile(id).name);
        let h = Self::quick_row(ui, r, "profile", (self.t("profiles"), "\u{e945}"), self.t(shown), true);
        egui::Popup::menu(&h).align(egui::RectAlign::BOTTOM_END).width(300.).show(|ui| {
            ui.set_min_width(284.);
            ui.spacing_mut().button_padding = vec2(10., 6.);
            for p in profiles::PROFILES {
                let row = ui.selectable_label(now == Some(p.id), RichText::new(self.t(p.name)).font(body()));
                if row.on_hover_text(self.t(p.tip)).clicked() {
                    self.set_profile(p.id);
                    ui.close();
                    ui.ctx().request_repaint();
                }
            }
            ui.separator();
            let reco = egui::Button::selectable(false, RichText::new(self.t("reco")).font(body()));
            if ui.add_enabled(self.hw.is_some(), reco).clicked() {
                self.recommend(false);
                ui.close();
            }
        });
    }
    /// Home: whether the game can start and PLAY on the left, the settings changed most on the
    /// right. What the launcher has to ask or offer stands above them.
    fn home(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let view = ui.max_rect();
        egui::ScrollArea::vertical().id_salt("home").auto_shrink([false, false]).show(ui, |ui| {
            let top = ui.cursor().top();
            let wide = (view.width() - 68.).min(1040.);
            let inner = |r: Rect| Rect::from_center_size(r.center(), vec2(wide, r.height()));
            if self.reco_offer.is_some() {
                ui.add_space(12.);
                let r = inner(slot(ui, 54.));
                ui.painter().rect_filled(r, 10., c::CARD());
                ui.painter().rect_stroke(r, 10., Stroke::new(1., c::CARD_LINE()), StrokeKind::Inside);
                self.reco_strip(&mut ui.new_child(egui::UiBuilder::new().max_rect(r)), ctx);
            }
            // In a build that sends logs, until it is answered. One notice at a time: with both, a small
            // window had no room left for PLAY.
            if self.notice && self.reco_offer.is_none() {
                ui.add_space(12.);
                self.logs_card(ui, wide);
            }
            let left = view.height() - (ui.cursor().top() - top) - ui.spacing().item_spacing.y;
            let r = inner(slot(ui, left.max(368.)));
            self.home_main(ui, r);
        });
    }
    fn home_main(&mut self, ui: &egui::Ui, r: Rect) {
        let p = ui.painter();
        let card = Rect::from_min_max(pos2(r.left() + r.width() * 0.45, r.top()), r.max);
        let step = ((r.height() - 32. - 64.) / 6.).clamp(44., 60.);
        let card = Rect::from_center_size(card.center(), vec2(card.width(), 64. + 6. * step));

        // Left: what there is to know, and PLAY.
        let wide = card.left() - r.left() - 48.;
        let lack = self.lacking();
        // The game can start, but not with the upscaler chosen: said here, not only in Graphics.
        let without = if lack.is_none() { play::missing_upscaler(&self.s, self.root.layer.as_ref()) } else { None };
        let says = match (lack, without) {
            (Some(lack), _) => self.lack_says(lack),
            (None, Some(name)) => fmt(self.t("ready_without"), &[name]),
            (None, None) => self.t("ready").to_owned(),
        };
        let col = if lack.is_none() && without.is_none() { c::GOOD() } else { c::GOLD() };
        let words = p.layout(says, face("head", 32.), c::WHITE, wide);
        let (l, mut y) = (r.left(), r.center().y - (28. + words.size().y + 26. + 58. + 20. + 18.) / 2.);
        p.circle_filled(pos2(l + 5., y + 8.), 4.5, col);
        // What is being fetched, in place of the version, while it is.
        let fetching = self.task.as_ref().filter(|t| matches!(t.work, Work::Deps(_))).and_then(|t| Some(format!("… {}", t.progress.lock().ok()?)));
        let version = fetching.unwrap_or_else(|| format!("LumeGX  {}   \u{b7}   {}", self.root.version.replace("-beta.", " beta "), self.tr("EDICIÓN RDNA 1", "EDIÇÃO RDNA 1", "RDNA 1 EDITION")));
        fit(p, area(l + 19., y - 2., wide - 19., 20.), Align2::LEFT_CENTER, &version, face("semibold", 13.), c::SUB());
        y += 28.;
        let line = Rect::from_min_size(pos2(l, y), words.size());
        p.galley(line.min, words, c::WHITE);
        if hit(ui, line.expand(4.), "status").on_hover_text(self.t("grp_status")).clicked() {
            self.page = 0;
        }
        y = line.bottom() + 26.;
        let b = area(l, y, (wide - 72.).min(300.), 58.);
        self.play_cta(ui, b);
        let p = ui.painter();
        let folder = area(b.right() + 12., b.top(), b.height(), b.height());
        let access = hit(ui, folder, "folder").on_hover_text(self.tr("Abrir carpeta del port", "Abrir pasta do port", "Open port folder"));
        p.rect_filled(folder, 9., c::CARD().lerp_to_gamma(c::FIELD(), ease_hover(&access)));
        p.rect_stroke(folder, 9., Stroke::new(1., c::CARD_LINE()), StrokeKind::Inside);
        center(p, folder.center(), "\u{e8b7}", icon(16.), c::SUB());
        if access.clicked() {
            paths::open(&self.root.dir.display().to_string());
        }
        // Under PLAY: the game's own startup video, skipped or not. The footer's kind of switch.
        let sw = area(l + 1., b.bottom() + 20., 36., 18.);
        let mut on = self.s.on("skip_intro");
        let name = txt(p, pos2(sw.right() + 11., sw.center().y), self.t("skip_intro"), body(), if on { c::TEXT() } else { c::SUB() });
        let skip = hit(ui, sw.union(name).expand(5.), "skip_intro").on_hover_text(self.t("skip_intro_note"));
        if skip.clicked() {
            on = !on;
            self.s.set("skip_intro", if on { "on" } else { "off" });
        }
        p.rect_filled(sw, 9., if on { c::CORAL() } else { c::OFF() });
        p.circle_filled(pos2(if on { sw.right() - 9. } else { sw.left() + 9. }, sw.center().y), 6., c::WHITE);

        // Right: how the game looks and how fast it runs.
        p.rect_filled(card, 14., c::CARD());
        p.rect_stroke(card, 14., Stroke::new(1., c::CARD_LINE()), StrokeKind::Inside);
        let cy = card.top() + 30.;
        let all = self.tr("Todos los ajustes", "Todos os ajustes", "All settings");
        center(p, pos2(card.right() - 26., cy + 1.), "\u{e72a}", icon(11.), c::CORAL());
        let lab = p.text(pos2(card.right() - 40., cy), Align2::RIGHT_CENTER, all, face("semibold", 13.), c::SUB());
        if hit(ui, Rect::from_min_max(lab.min, pos2(card.right() - 16., lab.bottom())).expand(5.), "all").clicked() {
            self.page = 2;
        }
        let heading = area(card.left() + 22., cy - 12., lab.left() - card.left() - 40., 24.);
        fit(p, heading, Align2::LEFT_CENTER, self.tr("AJUSTES RÁPIDOS", "AJUSTES RÁPIDOS", "QUICK SETTINGS"), face("head", 13.), c::WHITE);
        let row = |i: usize| area(card.left() + 8., card.top() + 56. + i as f32 * step, card.width() - 16., step);
        for i in 0..6 {
            p.hline(card.left() + 22.0..=card.right() - 22., row(i).top(), Stroke::new(1., c::CARD_LINE()));
        }
        let row = |i: usize| row(i).shrink2(vec2(0., 2.));
        self.quick_profile(ui, row(0));
        // Frame generation is made from the upscaler's pictures, as Graphics has it.
        let made = play::has_fsr(self.root.layer.as_ref()) && self.s.get("upscaler") != "game taa";
        let items = [
            ("console", self.t("console"), "\u{e7fc}", true),
            ("resolution", self.t("resolution"), "\u{e7f4}", true),
            ("upscaler", self.tr("Reescalado", "Upscaling", "Upscaling"), "\u{e740}", true),
            ("frame_generation", self.t("framegen"), "\u{e9d9}", made),
            ("frame_rate", self.tr("Límite de FPS", "Limite de FPS", "FPS limit"), "\u{e916}", true),
        ];
        for (i, (key, name, glyph, enabled)) in items.into_iter().enumerate() {
            self.quick(ui, row(i + 1), key, (name, glyph), enabled);
        }
    }
    /// The opening, over the whole window: dark, the LGX eclipse rises in, opens to LumeGX as
    /// its sun comes out, then the dark lifts off the window. Any click or key ends it at once.
    /// True while it is still on screen.
    fn intro(&mut self, ctx: &egui::Context) -> bool {
        // Timed to the intro's sound: the sun opens at 0.85 s, and song 1's first beat lands as
        // the launcher fades in, 2.34 to 2.87 s.
        const IN: f32 = 0.55; // the logo's entrance
        const OPEN: f32 = 0.85; // LGX -> LumeGX, eclipse -> sun (0.8 s of its own)
        const LIFT: f32 = 2.34; // the dark starts to lift
        const END: f32 = 2.87;
        if self.intro_done {
            return false;
        }
        let now = ctx.input(|i| i.time);
        if self.intro.is_none() {
            // The sound starts with the intro's first frame; the songs are scheduled behind it.
            // Quiet by default: the slider's 60 % is about a fifth of full for the songs. The intro
            // sound goes by the same switch and slider.
            let mut audio = crate::launcher_audio::LauncherAudio::start(intro_gain(&self.s), music_gain(&self.s), u32::MAX);
            // Nor over a game that runs already (`poll` has looked by now).
            if !self.s.on("music") || self.game_was_running {
                audio.mute_music_now();
            }
            self.audio = Some(audio);
        }
        let t = (now - *self.intro.get_or_insert(now)) as f32;
        // Skipped only by Esc, Enter or Space: not by a click (one to bring the window forward,
        // or to take a screenshot of it) nor by other keys (Win+Shift+S).
        // The key is the opening's alone: a question that waits behind it does not see it.
        let skip = ctx.input_mut(|i| {
            let before = i.events.len();
            i.events.retain(|e| {
                !matches!(e, egui::Event::Key { key: egui::Key::Escape | egui::Key::Enter | egui::Key::Space, pressed: true, .. })
            });
            i.events.len() < before
        });
        if t >= END || skip {
            self.intro_done = true;
            return false;
        }
        let smooth = |x: f32| {
            let x = x.clamp(0., 1.);
            x * x * (3. - 2. * x)
        };
        let enter = smooth(t / IN);
        let stay = 1. - smooth((t - LIFT) / (END - LIFT));
        let screen = ctx.content_rect();
        egui::Area::new(egui::Id::unique("vista_intro"))
            .order(egui::Order::Tooltip)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (r, _) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter().rect_filled(r, 0., c::PAGE().gamma_multiply(stay));
                let size = (screen.width() * 0.07).clamp(40., 84.);
                let band = egui::Rect::from_center_size(
                    screen.center() + egui::vec2(0., (1. - enter) * 16.),
                    egui::vec2(screen.width(), size * 1.6),
                );
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(band)
                        .layout(egui::Layout::top_down(egui::Align::Center)),
                    |ui| {
                        ui.set_opacity(enter * stay);
                        // The light peaks just after the sun comes out, then settles as the
                        // dark lifts.
                        let flare = if t < 1.65 { smooth((t - 1.05) / 0.6) } else { 1. - smooth((t - 1.65) / 0.85) };
                        lumegx_hero::LgxLogo::new("intro")
                            .flare(flare)
                            .style(lumegx_hero::LogoStyle::EclipseToSun)
                            .font_size(size)
                            .fixed_width(false)
                            .trigger(lumegx_hero::Trigger::Manual(t >= OPEN))
                            .show(ui);
                    },
                );
            });
        ctx.request_repaint();
        true
    }
    /// The suggestion's strip: what it is for, the changes on one line, "Apply", and a cross.
    fn reco_strip(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some((pc, brief, _)) = self.reco_offer.clone() else { return };
        let r = ui.max_rect();
        let p = ui.painter().clone();
        let cy = r.center().y;
        center(&p, pos2(r.left() + 28., cy), "\u{ea80}", icon(16.), c::CORAL());
        let close = area(r.right() - 34., cy - 13., 26., 26.);
        let apply = area(close.left() - 84., cy - 14., 78., 28.);
        let words = p.with_clip_rect(area(r.left() + 52., r.top(), apply.left() - r.left() - 62., r.height()));
        words.text(
            pos2(r.left() + 54., cy - 10.),
            Align2::LEFT_CENTER,
            fmt(self.t("reco_strip"), &[&pc]),
            face("semibold", 13.5),
            c::WHITE,
        );
        words.text(pos2(r.left() + 54., cy + 10.), Align2::LEFT_CENTER, brief, body(), c::SUB());
        let yes = hit(ui, apply, "reco_apply");
        let shut = hit(ui, close, "reco_close");
        p.rect_filled(apply, 7., if yes.hovered() { c::FIELD_HOVER() } else { c::FIELD() });
        p.rect_stroke(apply, 7., Stroke::new(1., c::FIELD_LINE()), StrokeKind::Inside);
        center(&p, apply.center(), self.t("b_apply"), face("semibold", 12.5), c::WHITE);
        center(&p, close.center(), "\u{e8bb}", icon(10.), if shut.hovered() { c::WHITE } else { c::SUB() });
        if yes.clicked()
            && let Some((_, _, changes)) = self.reco_offer.take()
        {
            self.run(Then::Reco(changes), ctx);
        }
        if shut.clicked() {
            self.reco_offer = None;
        }
    }
    /// The card that asks the player about automated logs: a heart, a thank you, why the logs
    /// help and what is in them, and "Yes" or "Opt out". It comes back at each open until one
    /// is clicked, and only "Yes" sends anything. It stands above Home's page, and covers nothing.
    fn logs_card(&mut self, ui: &mut egui::Ui, wide: f32) {
        let p = ui.painter().clone();
        let words = p.layout(self.t("logs_notice").to_owned(), body(), c::TEXT(), wide - 58. - 170.);
        let height = (words.size().y + 62.).max(108.);
        let r = Rect::from_center_size(slot(ui, height).center(), vec2(wide, height));
        p.rect_filled(r, 14., c::CARD());
        p.rect_stroke(r, 14., Stroke::new(1., c::CARD_LINE()), StrokeKind::Inside);
        let x = r.left() + 52.;
        heart(&p, pos2(r.left() + 30., r.top() + 27.), 15., c::CORAL());
        p.text(pos2(x, r.top() + 26.), Align2::LEFT_CENTER, self.t("logs_thanks"), face("semibold", 16.), c::WHITE);
        p.galley(pos2(x, r.top() + 46.), words, c::TEXT());
        let yes = area(r.right() - 146., r.center().y - 39., 128., 34.);
        let out = yes.translate(vec2(0., 44.));
        let ok = hit(ui, yes, "logs_yes");
        let opt = hit(ui, out, "logs_opt_out");
        p.rect_filled(yes, 8., c::FIELD_HOVER().lerp_to_gamma(c::FIELD_LINE(), ease_hover(&ok)));
        fit(&p, yes.shrink(6.), Align2::CENTER_CENTER, self.t("b_yes"), face("semibold", 13.), c::WHITE);
        p.rect_filled(out, 8., c::FIELD().lerp_to_gamma(c::FIELD_HOVER(), ease_hover(&opt)));
        p.rect_stroke(out, 8., Stroke::new(1., c::FIELD_LINE()), StrokeKind::Inside);
        fit(&p, out.shrink(6.), Align2::CENTER_CENTER, self.t("b_opt_out"), face("semibold", 13.), c::WHITE);
        if ok.clicked() {
            self.answer_logs(true);
        }
        if opt.clicked() {
            self.answer_logs(false);
        }
    }
    fn shell(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let ember = self.s.get("theme") == "ember";
        if ember != c::ember() {
            c::set_ember(ember);
            style(ctx);
        }
        self.highlights.visit(&self.root.dir, self.page);
        let outer = ui.max_rect();
        if !ctx.input(|i| i.viewport().maximized.unwrap_or(false))
            && let Some(pt) = ctx.pointer_hover_pos()
        {
            use egui::{CursorIcon as Cur, ResizeDirection as Dir};
            let dx = if pt.x < outer.left() + 5. {
                -1
            } else if pt.x > outer.right() - 5. {
                1
            } else {
                0
            };
            let dy = if pt.y < outer.top() + 5. {
                -1
            } else if pt.y > outer.bottom() - 5. {
                1
            } else {
                0
            };
            if let Some((dir, cur)) = match (dx, dy) {
                (-1, -1) => Some((Dir::NorthWest, Cur::ResizeNwSe)),
                (1, 1) => Some((Dir::SouthEast, Cur::ResizeNwSe)),
                (1, -1) => Some((Dir::NorthEast, Cur::ResizeNeSw)),
                (-1, 1) => Some((Dir::SouthWest, Cur::ResizeNeSw)),
                (0, -1) => Some((Dir::North, Cur::ResizeVertical)),
                (0, 1) => Some((Dir::South, Cur::ResizeVertical)),
                (-1, 0) => Some((Dir::West, Cur::ResizeHorizontal)),
                (1, 0) => Some((Dir::East, Cur::ResizeHorizontal)),
                _ => None,
            } {
                ctx.set_cursor_icon(cur);
                if ctx.input(|i| i.pointer.primary_pressed()) {
                    ctx.send_viewport_cmd(VC::BeginResize(dir));
                }
            }
        }
        egui::Panel::top("vista_header")
            .show_separator_line(false)
            .exact_size(64.)
            .frame(egui::Frame::new().fill(c::BASE()))
            .show(ui, |ui| self.topbar(ui, ctx));
        egui::Panel::bottom("vista_status")
            .show_separator_line(false)
            .exact_size(50.)
            .frame(egui::Frame::new().fill(c::BASE()))
            .show(ui, |ui| self.bottom(ui));
        if TABS[tab_of(self.page)].len() > 1 {
            egui::Panel::top("vista_pages")
                .show_separator_line(false)
                .exact_size(52.)
                .frame(egui::Frame::new().fill(c::PAGE()))
                .show(ui, |ui| self.subtabs(ui));
        }
        // The player made one of its changes by hand: the offer is worked out again, and is
        // gone when nothing is left to change.
        if let Some((_, _, changes)) = &self.reco_offer
            && changes.iter().any(|(key, want)| self.s.get(key) == want)
        {
            self.reco_offer = None;
            self.recommend(true);
        }
        if self.page == 7 {
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(c::PAGE()))
                .show(ui, |ui| self.news(ui));
        } else if self.page == TROPHIES {
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(c::PAGE()))
                .show(ui, |ui| self.trophies_page(ui));
        } else if self.page == 6 {
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(c::PAGE()))
                .show(ui, |ui| self.home(ui, ctx));
        } else {
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(c::PAGE()))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt(("settings", self.page))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let full = ui.available_width();
                            let wide = (full - 52.).min(SETTINGS_WIDTH);
                            let at = ui.cursor().min + vec2((full - wide) / 2., 12.);
                            ui.scope_builder(egui::UiBuilder::new().max_rect(Rect::from_min_size(at, vec2(wide, 100.))), |ui| {
                                    ui.set_width(wide);
                                    match self.page {
                                        0 => self.page_game(ui),
                                        1 => self.page_display(ui),
                                        2 => self.page_quality(ui),
                                        3 => self.page_controls(ui),
                                        4 => self.page_advanced(ui),
                                        _ => self.page_tools(ui),
                                    }
                                    ui.add_space(17.);
                                });
                        });
                });
        }
    }
}



#[cfg(test)]
mod sound {
    use super::*;

    #[test]
    fn the_intro_sound_goes_by_the_music_switch_and_slider_and_never_over_its_top() {
        let gain = |ini: &str| intro_gain(&Settings::parse(ini));
        for (ini, want) in [
            ("music_volume = 100\n", 0.18),
            ("music_volume = 900\n", 0.18),
            ("music_volume = 100\nmusic_cap = 100\n", 0.18),
            ("music_volume = 50\n", 0.09),
            ("music_volume = 0\n", 0.),
            ("music = off\nmusic_volume = 100\n", 0.),
        ] {
            assert!((gain(ini) - want).abs() < 1e-6, "{ini}: {}", gain(ini));
        }
    }
}

#[cfg(test)]
mod quick_upscaling {
    use super::*;

    /// Draws Home's upscaling row for a frame; where each text of that frame was painted.
    fn frame(app: &mut App, ctx: &egui::Context, time: f64, click: Option<Pos2>) -> Vec<(String, Rect)> {
        let mut events = vec![];
        if let Some(pos) = click {
            events.push(egui::Event::PointerMoved(pos));
            for pressed in [true, false] {
                events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
            }
        }
        let input = egui::RawInput { screen_rect: Some(area(0., 0., 900., 560.)), time: Some(time), events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| app.quick(ui, area(500., 240., 380., 44.), "upscaler", ("Upscaling", ""), true));
        out.textures_delta.clear();
        out.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) if !t.galley.text().is_empty() => Some((t.galley.text().to_owned(), t.visual_bounding_rect())),
                _ => None,
            })
            .collect()
    }

    fn open(app: &mut App, ctx: &egui::Context, time: f64) -> Vec<(String, Rect)> {
        frame(app, ctx, time, None);
        frame(app, ctx, time + 0.1, Some(pos2(690., 262.)));
        for i in 0..5 {
            frame(app, ctx, time + 0.3 + f64::from(i) * 0.1, None);
        }
        frame(app, ctx, time + 1., None)
    }

    #[test]
    fn both_networks_are_offered_for_each_dlss_mode_once_built() {
        let dir = std::env::temp_dir().join(format!("larp-quick-networks-{}", std::process::id()));
        let k = dir.join("bin").join("helixsr").join("k");
        std::fs::create_dir_all(&k).unwrap();
        std::fs::write(dir.join("bin").join("larp.exe"), b"x").unwrap();
        crate::play::write_test_dll(&dir.join("bin").join("helixsr").join("helixsr.dll"));
        let ctx = egui::Context::default();
        crate::ui::fonts(&ctx);
        crate::ui::style(&ctx);
        let mut app = App::new(Root::at(&dir), Some("en".into()), None);
        app.has_rtx = false;
        app.s.set("upscaler", "dlss balanced");
        let count = |seen: &[(String, Rect)], what: &str| seen.iter().filter(|(t, _)| t == what).count();
        // Model E alone: the plain list.
        let seen = open(&mut app, &ctx, 1.);
        assert_eq!((count(&seen, "Preset K"), count(&seen, "DLSS Quality (67%) (HelixSR)")), (0, 1), "{seen:?}");
        // Preset K built too.
        crate::play::write_test_dll(&k.join("helixsr.dll"));
        for n in ["helixsr_modelk_kernels.pak", "helixsr_modelk_weights.bin"] {
            std::fs::write(k.join(n), b"x").unwrap();
        }
        let ctx = egui::Context::default();
        crate::ui::fonts(&ctx);
        crate::ui::style(&ctx);
        for (model, text) in [("k", "Preset K"), ("e", "Model E")] {
            let at = if model == "k" { 10. } else { 20. };
            let seen = open(&mut app, &ctx, at);
            assert_eq!((count(&seen, "Preset K"), count(&seen, "Model E")), (5, 5), "{seen:?}");
            // All of it is in the window, and no name runs into the networks.
            assert!(seen.iter().all(|(_, r)| r.top() >= 0. && r.right() <= 900.), "{seen:?}");
            for (_, name) in seen.iter().filter(|(t, _)| t.starts_with("DLSS ") && t.contains('(')) {
                let e = seen.iter().find(|(t, r)| t == "Model E" && (r.center().y - name.center().y).abs() < 6.).unwrap().1;
                assert!(name.right() < e.left(), "{name:?} {e:?}");
            }
            let row = seen.iter().find(|(t, _)| t == "DLSS Quality (67%)").unwrap().1;
            let chip = seen.iter().find(|(t, r)| t == text && (r.center().y - row.center().y).abs() < 6.).unwrap().1;
            frame(&mut app, &ctx, at + 2., Some(chip.center()));
            frame(&mut app, &ctx, at + 2.1, None);
            assert_eq!((app.s.get("upscaler"), app.s.get("dlss_model")), ("dlss quality", model));
        }
        // Every language has room for the names.
        for (i, lang) in crate::texts::Lang::ALL.into_iter().enumerate() {
            let ctx = egui::Context::default();
            crate::ui::fonts(&ctx);
            crate::ui::style(&ctx);
            app.lang = lang;
            let seen = open(&mut app, &ctx, 30. + i as f64 * 10.);
            let chips: Vec<Rect> = seen.iter().filter(|(t, _)| t == "Preset K").map(|(_, r)| *r).collect();
            assert_eq!(chips.len(), 5, "{lang:?}");
            for k in chips {
                let mut row: Vec<_> = seen.iter().filter(|(_, r)| (r.center().y - k.center().y).abs() < 6. && r.left() >= k.right() - 390. && r.right() <= k.right()).collect();
                row.sort_by(|a, b| a.1.left().total_cmp(&b.1.left()));
                assert_eq!(row.len(), 3, "{lang:?}: {row:?}");
                assert!(row.windows(2).all(|w| w[0].1.right() < w[1].1.left()), "{lang:?}: {row:?}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tabs {
    use super::*;

    const LANGS: [Lang; 10] = [Lang::Es, Lang::En, Lang::Pt, Lang::Fr, Lang::Pl, Lang::Ru, Lang::De, Lang::Tr, Lang::ZhCn, Lang::ZhTw];

    fn app(name: &str) -> (App, egui::Context, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("lumegx-tabs-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(Root::at(&dir), Some("en".into()), None);
        // Neither GitHub nor Steam is asked.
        app.news.entered = true;
        app.news.last_try = feed::now();
        app.trophies.steam_look = Some(channel().1);
        let ctx = egui::Context::default();
        fonts(&ctx);
        lumegx_hero::fonts::install_wordmark(&ctx);
        style(&ctx);
        (app, ctx, dir)
    }

    /// One frame of the whole window: the texts on it and where they are.
    fn frame(app: &mut App, ctx: &egui::Context, size: [f32; 2], events: Vec<egui::Event>) -> Vec<(String, Rect)> {
        let input = egui::RawInput { screen_rect: Some(area(0., 0., size[0], size[1])), events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            app.keys(ctx);
            app.shell(ui, ctx);
        });
        out.textures_delta.clear();
        let text = |s: egui::epaint::ClippedShape| if let egui::Shape::Text(t) = s.shape { Some((t.galley.text().to_owned(), t.visual_bounding_rect())) } else { None };
        out.shapes.into_iter().filter_map(text).collect()
    }

    /// Clicks `name` where it stands between `top` and `bottom`.
    fn press(app: &mut App, ctx: &egui::Context, size: [f32; 2], name: &str, top: f32, bottom: f32) {
        frame(app, ctx, size, vec![]);
        let there = frame(app, ctx, size, vec![]);
        let at = there.iter().find(|(t, r)| t == name && r.center().y > top && r.center().y < bottom).unwrap_or_else(|| panic!("{name} is not there: {there:?}")).1.center();
        frame(app, ctx, size, vec![egui::Event::PointerMoved(at)]);
        for pressed in [true, false] {
            frame(app, ctx, size, vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }]);
        }
    }

    #[test]
    fn every_page_is_reached_by_clicks_from_the_five_tabs() {
        let (mut app, ctx, dir) = app("reach");
        for size in [[1160., 736.], [900., 560.]] {
            let mut seen = std::collections::BTreeSet::new();
            for (i, pages) in TABS.iter().enumerate() {
                let name = app.tab_name(i);
                press(&mut app, &ctx, size, name, 0., 64.);
                assert_eq!(app.page, pages[0], "{name}");
                seen.insert(app.page);
                if pages.len() > 1 {
                    for &page in *pages {
                        let name = app.page_name(page).0;
                        press(&mut app, &ctx, size, name, 64., 116.);
                        assert_eq!(app.page, page, "{name}");
                        seen.insert(page);
                    }
                }
            }
            // Game, Display, Quality, Controls, Advanced, Tools, Home, Community, Achievements.
            assert_eq!(seen.into_iter().collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5, 6, 7, TROPHIES]);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn every_page_is_reached_with_the_keyboard() {
        let (mut app, ctx, dir) = app("keys");
        let key = |app: &mut App, key| {
            let event = egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::CTRL };
            frame(app, &ctx, [1160., 736.], vec![egui::Event::ModifiersChanged(egui::Modifiers::CTRL), event]);
            app.page
        };
        let start = app.page;
        let mut seen: Vec<usize> = (0..9).map(|_| key(&mut app, egui::Key::PageDown)).collect();
        assert_eq!(app.page, start, "round again");
        assert_eq!(key(&mut app, egui::Key::PageUp), seen[7]);
        seen.sort_unstable();
        assert_eq!(seen, [0, 1, 2, 3, 4, 5, 6, 7, TROPHIES]);
        let tabs = [egui::Key::Num1, egui::Key::Num2, egui::Key::Num3, egui::Key::Num4, egui::Key::Num5].map(|k| key(&mut app, k));
        assert_eq!(tabs, TABS.map(|pages| pages[0]));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// With something missing, Home's button and the bar's PLAY both lead to what puts it right.
    #[test]
    fn play_leads_to_what_is_missing() {
        let (mut app, ctx, dir) = app("lack");
        let size = [900., 560.];
        assert_eq!(app.lacking(), Some(Lack::Layer));
        for (page, button, top, bottom) in [(6, "UPDATE CENTER", 64., 510.), (0, "PLAY", 0., 64.)] {
            app.page = page;
            press(&mut app, &ctx, size, button, top, bottom);
            assert_eq!(app.page, 5, "{button}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// In the smallest window a key or a button is changed without scrolling.
    #[test]
    fn a_binding_is_changed_above_the_fold() {
        let (mut app, ctx, dir) = app("fold");
        app.page = 3;
        for device in 0..3 {
            app.deck.open_on(&dir, &app.s, device);
            frame(&mut app, &ctx, [900., 560.], vec![]);
            let there = frame(&mut app, &ctx, [900., 560.], vec![]);
            let row = there.iter().find(|(t, _)| t == "Assign action").unwrap_or_else(|| panic!("{device}: {there:?}")).1;
            assert!(row.bottom() < 510., "{device}: {row:?}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Graphics shows a setting only where it does something.
    #[test]
    fn quality_shows_what_applies() {
        let (mut app, ctx, dir) = app("applies");
        // FSR counts as there once its DLLs are whole.
        for (file, folder) in [("larp.exe", ""), ("amd_fidelityfx_loader_dx12.dll", "fsr"), ("amd_fidelityfx_upscaler_dx12.dll", "fsr"), ("amd_fidelityfx_framegeneration_dx12.dll", "fsr")] {
            std::fs::create_dir_all(dir.join("bin").join(folder)).unwrap();
            std::fs::copy("C:/Windows/System32/version.dll", dir.join("bin").join(folder).join(file)).unwrap();
        }
        app.root = Root::at(&dir);
        app.page = 2;
        for (upscaler, sharpening, fsr) in [("game taa", false, false), ("dlss quality", true, false), ("fsr quality", true, true)] {
            app.s.set("upscaler", upscaler);
            frame(&mut app, &ctx, [1160., 1600.], vec![]);
            let there = frame(&mut app, &ctx, [1160., 1600.], vec![]);
            let has = |name: &str| there.iter().any(|(t, _)| t == name);
            assert_eq!((has("Sharpening"), has("FSR version")), (sharpening, fsr), "{upscaler}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The suggestion, then the question about logs, stands above Home's page, and PLAY stays in sight.
    #[test]
    fn homes_notices_cover_nothing() {
        let (mut app, ctx, dir) = app("notices");
        app.notice = true;
        for size in [[1160., 736.], [900., 560.]] {
            for offer in [true, false] {
                app.reco_offer = offer.then(|| ("this PC".into(), "changes".into(), vec![]));
                let notice = if offer { "changes" } else { app.t("logs_notice") };
                frame(&mut app, &ctx, size, vec![]);
                let there = frame(&mut app, &ctx, size, vec![]);
                let place = |name: &str| there.iter().find(|(t, r)| t == name && r.center().y > 64.).unwrap_or_else(|| panic!("{name}: {there:?}")).1;
                assert!(place(notice).bottom() < place("QUICK SETTINGS").top(), "{size:?} {notice}");
                assert!(place(notice).bottom() < place(&app.lack_says(Lack::Layer)).top(), "{size:?} {notice}");
                // PLAY's place: what is missing here is larp.exe, and the button says where it is got.
                assert!(place("UPDATE CENTER").bottom() < size[1] - 50., "{size:?} {notice}");
                assert!(!offer || !there.iter().any(|(t, _)| t == app.t("logs_notice")), "one at a time");
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The button beside the window's scale changes the look, there and back, and the settings keep it.
    #[test]
    fn the_look_is_changed_by_its_button() {
        let (mut app, ctx, dir) = app("look");
        app.page = 0;
        app.lang = Lang::En;
        let size = [1160., 736.];
        frame(&mut app, &ctx, size, vec![]);
        assert_eq!((app.s.get("theme"), c::CARD()), ("lumegx", Color32::from_rgb(28, 25, 41)));
        for (name, card) in [("ember", Color32::from_rgb(27, 27, 30)), ("lumegx", Color32::from_rgb(28, 25, 41))] {
            let at = ctx.data(|d| d.get_temp::<Pos2>(egui::Id::unique("look_at"))).expect("the button was drawn");
            for pressed in [true, false] {
                let button = egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
                frame(&mut app, &ctx, size, vec![egui::Event::PointerMoved(at), button]);
            }
            frame(&mut app, &ctx, size, vec![]);
            assert_eq!((app.s.get("theme"), c::CARD(), ctx.global_style().visuals.window_fill), (name, card, card));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// In every language and at the smallest window, the tabs stand clear of each other and of PLAY.
    #[test]
    fn the_tabs_have_room_in_every_language() {
        let (mut app, ctx, dir) = app("room");
        app.page = 0;
        for lang in LANGS {
            app.lang = lang;
            frame(&mut app, &ctx, [900., 560.], vec![]);
            let there = frame(&mut app, &ctx, [900., 560.], vec![]);
            let names: Vec<String> = (0..TABS.len()).map(|i| app.tab_name(i).to_owned()).chain([app.t("play").to_uppercase()]).collect();
            let places: Vec<Rect> = names
                .iter()
                .map(|n| there.iter().find(|(t, r)| t == n && r.center().y < 64.).unwrap_or_else(|| panic!("{lang:?} {n}: {there:?}")).1)
                .collect();
            for (pair, name) in places.windows(2).zip(&names) {
                assert!(pair[0].right() + 7. < pair[1].left(), "{lang:?} {name}: {pair:?}");
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
