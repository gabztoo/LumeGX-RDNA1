// The parts every page and pop-up is built of, so that they look and answer alike.
//
// A page:      kit_columns( kit_section( kit_setting / kit_row .. ) .. )
// A setting:   kit_setting(ui, id) is the whole row of an entry of `finder`: icon, name, pin, one
//              short line (`short_note`), its value or switch, and what opens. Nothing else is to be
//              done for it: a new row on a page is one line.
// Any other:   kit_row(ui, KitRow { .. }) draws one and says whether it was pressed.
// A pop-up:    a `Pop` of its own. Give it a width in `pop_shape`, its contents in `pop_body` (begin
//              with `pop_title`), and open it with `open_pop(pop, row's rect)`. The frame, the x, Esc,
//              the press beside it, the dimmed page and the sharp row are `show_pop`'s.
// A question:  `self.ask(..)` with `self.answers("Reset", Some("Not now"), danger)`, as before. Asked by
//              a row's press it stands beside that row, which stays sharp; else in the middle.
//
// Orange is only for what is chosen or can be pressed. Green, yellow and red are only the ratings',
// the marks' and the light's, and never without a word beside them.

// ---- colours that mean something ----

/// How well a part of this PC, or the whole of it, is up to the game.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Rating {
    Good,
    Okay,
    Borderline,
    Degraded,
    Underpowered,
    /// Not known: no rating, and nothing wrong.
    Unidentified,
}

impl Rating {
    #[cfg(test)]
    const ALL: [Rating; 6] = [Rating::Good, Rating::Okay, Rating::Borderline, Rating::Degraded, Rating::Underpowered, Rating::Unidentified];

    fn color(self) -> Color32 {
        match self {
            Self::Good => Color32::from_rgb(0x52, 0xb0, 0x6d),
            Self::Okay => Color32::from_rgb(0xc0, 0xd8, 0x8f),
            Self::Borderline => Color32::from_rgb(0xe0, 0xcd, 0x72),
            Self::Degraded => Color32::from_rgb(0xe3, 0xa8, 0x73),
            Self::Underpowered => Color32::from_rgb(0xe5, 0x8b, 0x8b),
            Self::Unidentified => Color32::from_rgb(0xa9, 0xb0, 0xbd),
        }
    }
    /// The color of its word, and of any line as thin as one: darker on the pale glass, of the same hue.
    fn ink(self) -> Color32 {
        c::deep(self.color())
    }
    /// How many of its five bars are lit.
    fn bars(self) -> usize {
        match self {
            Self::Good => 5,
            Self::Okay => 4,
            Self::Borderline => 3,
            Self::Degraded => 2,
            Self::Underpowered => 1,
            Self::Unidentified => 0,
        }
    }
}

/// What stands before a line of the PC's setup, each in a shape of its own.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mark {
    /// The game can close, or not start, because of it: an eight-sided sign.
    Fix,
    /// It works, and a change would help: a square with an arrow.
    Better,
    /// In order so far, and the rest not known yet: a clock.
    Waiting,
    /// In order: a tick in a ring.
    Fine,
    /// Something to know; never counted.
    Know,
    /// The launcher could not tell: a dashed ring.
    Unknown,
}

impl Mark {
    fn color(self) -> Color32 {
        match self {
            Self::Fix => Color32::from_rgb(0xdd, 0x6c, 0x75),
            Self::Better | Self::Waiting => Rating::Borderline.color(),
            Self::Fine => Color32::from_rgb(0x5b, 0xa9, 0x73),
            Self::Know => c::SUB(),
            Self::Unknown => Rating::Unidentified.color(),
        }
    }
    /// As [`Rating::ink`].
    fn ink(self) -> Color32 {
        c::deep(self.color())
    }
}

/// The light beside PLAY.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Light {
    /// It will start.
    Green,
    /// It starts, and one thing is worth a look.
    Yellow,
    /// It cannot start.
    Red,
    /// Not known yet.
    Gray,
}

impl Light {
    fn color(self) -> Color32 {
        match self {
            Self::Green => Mark::Fine.color(),
            Self::Yellow => Rating::Borderline.color(),
            Self::Red => Mark::Fix.color(),
            Self::Gray => Rating::Unidentified.color(),
        }
    }
}

// ---- shapes ----

/// A rounded box's outline in dashes.
fn dashed_box(p: &egui::Painter, r: Rect, radius: f32, stroke: Stroke, dash: f32, gap: f32) {
    let mut path = round_path(r, radius);
    path.extend(path.first().copied());
    p.extend(egui::Shape::dashed_line(&path, stroke, dash, gap));
}
/// The corners of a rounded box, going round it from its upper left one.
fn round_path(r: Rect, radius: f32) -> Vec<Pos2> {
    let q = radius.min(r.width() / 2.).min(r.height() / 2.);
    let turn = std::f32::consts::FRAC_PI_2;
    [(r.left_top() + vec2(q, q), 2.), (r.right_top() + vec2(-q, q), 3.), (r.right_bottom() - vec2(q, q), 0.), (r.left_bottom() + vec2(q, -q), 1.)]
        .into_iter()
        .flat_map(|(at, quarter)| (0..=8).map(move |i| at + egui::Vec2::angled(turn * (quarter + i as f32 / 8.)) * q))
        .collect()
}
/// A rounded box whose colour goes from `top` to `foot`.
fn shaded_box(p: &egui::Painter, r: Rect, radius: f32, top: Color32, foot: Color32) {
    let tone = |y: f32| top.lerp_to_gamma(foot, ((y - r.top()) / r.height()).clamp(0., 1.));
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(r.center(), tone(r.center().y));
    let path = round_path(r.shrink(0.5), radius - 0.5);
    let n = path.len() as u32;
    for (i, at) in path.into_iter().enumerate() {
        mesh.colored_vertex(at, tone(at.y));
        mesh.add_triangle(0, 1 + i as u32, 1 + (i as u32 + 1) % n);
    }
    p.add(mesh);
    // Its edge, smoothed.
    p.rect_stroke(r, radius, Stroke::new(1., tone(r.center().y).gamma_multiply(0.55)), StrokeKind::Inside);
}
/// Words on one line in `r`: a little smaller where they are too long (the point that every size has on top goes
/// first), then cut with "…".
fn cut(p: &egui::Painter, r: Rect, anchor: Align2, words: &str, font: FontId, color: Color32) -> Rect {
    let wide = crate::rtl::as_seen(p.ctx(), p.layout_no_wrap(words.to_owned(), font.clone(), color)).size().x;
    let size = if wide > r.width() { (font.size * r.width() / wide).max((font.size - 1.) * 0.85) } else { font.size };
    let mut job = egui::text::LayoutJob::simple_singleline(words.to_owned(), FontId::new(size, font.family), color);
    job.wrap = egui::text::TextWrapping { max_width: r.width().max(1.) + 0.5, max_rows: 1, break_anywhere: true, ..Default::default() };
    let galley = crate::rtl::as_seen(p.ctx(), p.layout_job(job));
    let at = anchor.align_size_within_rect(galley.size(), r);
    p.galley(at.min, galley, color);
    at
}

/// A switch, 38 wide, its middle at `at`.
/// (`id`: whose it is. By its place alone it took over the one that stood there before, as a page was scrolled.)
fn draw_switch(p: &egui::Painter, id: egui::Id, at: Pos2, on: bool, held: bool, over: f32) -> Rect {
    let r = Rect::from_center_size(at, vec2(38., 20.));
    let t = p.ctx().animate_bool_with_time(id.with("kit_switch"), on, 0.12);
    let off = match (held, c::light()) {
        (true, true) => c::FIELD_OFF(),
        (true, false) => c::FIELD(),
        (false, true) => c::OFF().lerp_to_gamma(c::SUB(), 0.35 * over),
        (false, false) => c::FIELD_LINE().lerp_to_gamma(c::DIM(), 0.35 * over),
    };
    p.rect_filled(r, 10., off.lerp_to_gamma(c::CORAL().lerp_to_gamma(c::INK(), 0.12 * over), t));
    let knob = if held { c::DIM() } else { c::WHITE.lerp_to_gamma(if c::light() { c::WHITE } else { c::BASE() }, t) };
    p.circle_filled(pos2(r.left() + 10. + 18. * t, r.center().y), 7., knob);
    r
}

/// A rating as a pill, `word` in it, its right edge's middle at `right`. Unidentified is dashed.
fn rating_pill(p: &egui::Painter, right: Pos2, rating: Rating, word: &str) -> Rect {
    let (tone, ink) = (rating.color(), rating.ink());
    let words = p.layout_no_wrap(word.to_owned(), face("semibold", 12.5), ink);
    let size = vec2(words.size().x + 19., 23.);
    let r = Rect::from_min_size(pos2(right.x - size.x, right.y - size.y / 2.), size);
    if rating == Rating::Unidentified {
        p.rect_filled(r, 11.5, c::well(60));
        dashed_box(p, r.shrink(0.5), 11., Stroke::new(1., ink.gamma_multiply(0.75)), 3.5, 2.5);
    } else {
        p.rect_filled(r, 11.5, tone.gamma_multiply(if c::light() { 0.3 } else { 0.15 }));
        p.rect_stroke(r, 11.5, Stroke::new(1., ink.gamma_multiply(0.55)), StrokeKind::Inside);
    }
    p.galley(r.center() - words.size() / 2., words, ink);
    r
}
/// A rating's five bars, 102 wide, from `left` at their middle. The word goes beside them.
fn rating_bars(p: &egui::Painter, left: Pos2, rating: Rating) -> Rect {
    for i in 0..5 {
        let bar = area(left.x + 21. * i as f32, left.y - 3., 18., 6.);
        let lit = i < rating.bars();
        p.rect_filled(bar, 3., if lit { rating.color() } else { c::haze(30) });
        if lit && c::light() {
            // The palest of them have an edge to be seen by.
            p.rect_stroke(bar, 3., Stroke::new(1., rating.ink().gamma_multiply(0.7)), StrokeKind::Inside);
        }
    }
    area(left.x, left.y - 3., 102., 6.)
}
/// A setup line's mark, 20 across.
fn draw_mark(p: &egui::Painter, at: Pos2, mark: Mark) {
    let tone = mark.ink();
    let line = Stroke::new(1.5, tone);
    let ground = mark.color().gamma_multiply(if c::light() { 0.4 } else { 0.12 });
    let glyph = |s: &str| center(p, at, s, icon(9.), tone);
    match mark {
        Mark::Fix => {
            let corners = (0..8).map(|i| at + egui::Vec2::angled(std::f32::consts::FRAC_PI_8 * (2 * i + 1) as f32) * 10.).collect();
            p.add(egui::Shape::convex_polygon(corners, ground, line));
            p.line_segment([at - vec2(0., 4.6), at + vec2(0., 1.2)], Stroke::new(1.8, tone));
            p.circle_filled(at + vec2(0., 4.4), 1.2, tone);
        }
        Mark::Better => {
            let r = Rect::from_center_size(at, vec2(18., 18.));
            p.rect(r, 4.5, ground, line, StrokeKind::Inside);
            p.line_segment([at + vec2(0., 4.6), at - vec2(0., 4.4)], Stroke::new(1.7, tone));
            p.add(egui::Shape::line(vec![at + vec2(-3.8, -0.8), at - vec2(0., 4.6), at + vec2(3.8, -0.8)], Stroke::new(1.7, tone)));
        }
        Mark::Waiting => {
            p.circle(at, 9.3, ground, line);
            p.add(egui::Shape::line(vec![at - vec2(0., 5.2), at, at + vec2(3.8, 2.2)], Stroke::new(1.6, tone)));
        }
        Mark::Fine => {
            p.circle(at, 9., ground, line);
            glyph("\u{e73e}");
        }
        Mark::Know => {
            p.circle_stroke(at, 9., line);
            p.circle_filled(at - vec2(0., 4.2), 1.1, tone);
            p.line_segment([at - vec2(0., 1.2), at + vec2(0., 4.6)], line);
        }
        Mark::Unknown => {
            dashed_box(p, Rect::from_center_size(at, vec2(18., 18.)), 9., Stroke::new(1.3, tone), 3., 2.4);
            p.text(at, Align2::CENTER_CENTER, "?", face("semibold", 12.), tone);
        }
    }
}
/// The light beside PLAY. Its words go beside it.
fn light_dot(p: &egui::Painter, at: Pos2, light: Light) {
    let tone = light.color();
    p.circle_filled(at, 8., tone.gamma_multiply(0.10));
    p.circle_filled(at, 4.5, tone);
}

// (These draw with what is given them, and ask nothing of `App`: the Controls page's editors, a
// module of their own, are built of the same.)

/// Words that stand right on the scene and not on a glass: a soft shadow holds them off the bright parts of a day's sky.
/// (Words on glass need none; on all of a page it would double what there is to draw.)
fn on_scene(p: &egui::Painter, at: Pos2, anchor: Align2, words: &str, font: FontId, color: Color32) -> Rect {
    const SHADOW: [(f32, f32, u8); 7] = [(0., 1., 120), (-1., 1., 60), (1., 1., 60), (0., 2., 70), (-1.5, 2.2, 26), (1.5, 2.2, 26), (0., 3., 26)];
    let words = p.layout_no_wrap(words.to_owned(), font, color);
    let r = anchor.anchor_size(at, words.size());
    if !c::light() {
        for (x, y, dark) in SHADOW {
            p.galley_with_override_text_color(r.min + vec2(x, y), words.clone(), Color32::from_black_alpha(dark));
        }
    }
    p.galley(r.min, words, color);
    r
}
/// A section's name in orange capitals and a thin line; `says`: a few words at the line's end.
fn heading(ui: &mut egui::Ui, name: &str, says: &str) {
    let r = slot(ui, 26.);
    let p = ui.painter();
    let t = on_scene(p, r.left_center(), Align2::LEFT_CENTER, &capitals(name), face("head", 12.5), c::HEAD());
    let mut end = r.right();
    if !says.is_empty() {
        end = on_scene(p, r.right_center(), Align2::RIGHT_CENTER, says, face("semibold", 12.5), c::SUB()).left() - 12.;
    }
    p.hline(t.right() + 14.0..=end.max(t.right() + 14.), r.center().y, Stroke::new(1., c::haze(26)));
}
/// The glass a list lies on, for `p` to draw.
fn glass(p: &egui::Painter, r: Rect) -> egui::Shape {
    let mut ground = Vec::new();
    let look = LOOK.get();
    if let Some((frost, whole)) = GLASS.get() {
        let tint = look.map_or_else(|| c::CARD().gamma_multiply(0.72), |l| l.glass(r.center().x));
        ground.push(egui::epaint::RectShape::filled(r, 12., frost_tone(p, tint)).with_texture(frost, seen_through(whole, r)).into());
        ground.push(egui::Shape::rect_filled(r, 12., tint));
    } else {
        ground.push(egui::Shape::rect_filled(r, 12., c::CARD()));
    }
    // (Its edge catches more light by day.)
    let edge = look.map_or(28, |l| 28 + (130. * l.day) as u8);
    ground.push(egui::Shape::rect_stroke(r, 12., Stroke::new(1., Color32::from_white_alpha(edge)), StrokeKind::Inside));
    egui::Shape::Vec(ground)
}
/// A quiet button at `r`, by its words; red-edged for what cannot be taken back (`danger`).
/// The words of a button that opens the browser: its sign goes after them ([`button_words`]).
fn web(label: &str) -> String {
    format!("{label}  {WEB}")
}
/// A button's words in the middle of `r`, with the browser's sign after those of [`web`].
fn button_words(p: &egui::Painter, r: Rect, label: &str, font: FontId, ink: Color32) {
    let Some(words) = label.strip_suffix(WEB) else {
        cut(p, r.shrink2(vec2(8., 0.)), Align2::CENTER_CENTER, label, font, ink);
        return;
    };
    let words = words.trim_end();
    let wide = p.layout_no_wrap(words.to_owned(), font.clone(), ink).size().x.min(r.width() - 34.);
    let left = r.center().x - (wide + 18.) / 2.;
    let end = cut(p, Rect::from_min_max(pos2(left, r.top()), pos2(left + wide + 1., r.bottom())), Align2::LEFT_CENTER, words, font, ink).right();
    center(p, pos2(end + 12., r.center().y), WEB, icon(9.5), ink);
}
/// A link that opens the browser, its sign after it.
fn web_link(ui: &mut egui::Ui, words: impl Into<egui::WidgetText>) -> egui::Response {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 3.;
        let res = ui.link(words);
        let (r, _) = ui.allocate_exact_size(vec2(12., 14.), Sense::hover());
        center(ui.painter(), r.center(), WEB, icon(8.5), c::CORAL());
        res
    })
    .inner
}
fn quiet_button(ui: &egui::Ui, r: Rect, id: impl std::hash::Hash + std::fmt::Debug, label: &str, ink: Color32, danger: bool, ready: bool) -> egui::Response {
    let res = ui.interact(r, ui.scope_id().with(id), if ready { Sense::click() } else { Sense::hover() });
    let (p, over) = (ui.painter(), if ready { ease_hover(&res) } else { 0. });
    let red = Mark::Fix.color();
    let down = ready && res.is_pointer_button_down_on();
    let r = if down { r.translate(vec2(0., 1.)) } else { r };
    let (fill, edge, ink) = if danger { (red.gamma_multiply(0.12 + 0.14 * over), red.gamma_multiply(0.55 + 0.35 * over), if c::light() { c::BAD() } else { c::WHITE.lerp_to_gamma(red, 0.35) }) } else { (c::raised((20. + 22. * over) as u8), c::haze(34), ink) };
    p.rect_filled(r, 8., fill);
    if down {
        p.rect_filled(r, 8., Color32::from_black_alpha(70));
    }
    p.rect_stroke(r, 8., Stroke::new(1., edge), StrokeKind::Inside);
    if res.has_focus() {
        p.rect_stroke(r, 8., Stroke::new(2., c::FOCUS()), StrokeKind::Inside);
    }
    button_words(p, r, label, face("semibold", 13.), if ready { ink } else { c::DIM() });
    res
}
/// A button in full orange at `r`: what a pop-up, a question or a row is there to have pressed.
fn main_button(ui: &egui::Ui, r: Rect, id: impl std::hash::Hash + std::fmt::Debug, label: &str, ready: bool) -> egui::Response {
    let res = ui.interact(r, ui.scope_id().with(id), if ready { Sense::click() } else { Sense::hover() });
    let p = ui.painter();
    let down = ready && res.is_pointer_button_down_on();
    let r = if down { r.translate(vec2(0., 1.)) } else { r };
    p.rect_filled(r, 8., if ready { c::CORAL().lerp_to_gamma(c::INK(), 0.22 * ease_hover(&res)) } else { c::OFF() });
    if down {
        p.rect_filled(r, 8., Color32::from_black_alpha(60));
    }
    if res.has_focus() {
        // A gap, then a light ring: the accent on the accent does not show.
        p.rect_stroke(r.expand(4.), 12., Stroke::new(2., c::INK()), StrokeKind::Inside);
    }
    button_words(p, r, label, face("semibold", 13.), if ready { c::ON_CORAL() } else { c::DIM() });
    res
}
/// The ground of a field for words, so large; the words go in what is given back.
fn field_box(ui: &mut egui::Ui, size: egui::Vec2) -> Rect {
    let r = ui.allocate_exact_size(size, Sense::hover()).0;
    ui.painter().rect_filled(r, 9., Color32::from_black_alpha(84));
    ui.painter().rect_stroke(r, 9., Stroke::new(1., Color32::from_white_alpha(44)), StrokeKind::Inside);
    r.shrink2(vec2(11., 2.))
}
/// A box to tick with its words beside it, as wide as they need: whether it was pressed.
fn tick_box(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, label: &str, on: bool) -> bool {
    let words = ui.painter().layout(label.to_owned(), body(), c::TEXT(), ui.available_width() - 34.);
    let r = slot(ui, words.size().y + 10.);
    let r = r.with_max_x(r.left() + 34. + words.size().x);
    let res = ui.interact(r, ui.scope_id().with(id), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let (p, over) = (ui.painter(), ease_hover(&res));
    let b = Rect::from_center_size(pos2(r.left() + 10., r.center().y), vec2(19., 19.));
    p.rect_filled(b, 5., if on { c::CORAL() } else { c::well(96) });
    p.rect_stroke(b, 5., Stroke::new(1.3, if on { c::CORAL() } else { c::SUB().lerp_to_gamma(c::INK(), over) }), StrokeKind::Inside);
    if on {
        center(p, b.center(), "\u{e73e}", icon(9.), c::ON_CORAL());
    }
    if res.has_focus() {
        p.rect_stroke(b.expand(3.), 7., Stroke::new(2., c::FOCUS()), StrokeKind::Inside);
    }
    p.galley(pos2(r.left() + 30., r.center().y - words.size().y / 2.), words, c::TEXT());
    res.clicked()
}
/// How wide a button or a [`tab`] is for its words.
fn button_wide(p: &egui::Painter, label: &str) -> f32 {
    p.layout_no_wrap(label.to_owned(), face("semibold", 13.5), c::INK()).size().x + 28.
}
/// One of several views or filters at `r`, the one shown lit; `ink`: its words' colour while it is not.
fn tab(ui: &egui::Ui, r: Rect, id: impl std::hash::Hash + std::fmt::Debug, label: &str, on: bool, ink: Color32) -> egui::Response {
    let res = ui.interact(r, ui.scope_id().with(id), Sense::click());
    let (p, over) = (ui.painter(), ease_hover(&res));
    if on {
        p.rect_filled(r, 9., c::CORAL().gamma_multiply(0.24));
        p.rect_stroke(r, 9., Stroke::new(1., c::CORAL().gamma_multiply(0.6)), StrokeKind::Inside);
    } else {
        p.rect_filled(r, 9., c::haze((18. * over) as u8));
    }
    if res.has_focus() {
        p.rect_stroke(r, 9., Stroke::new(2., c::FOCUS()), StrokeKind::Inside);
    }
    cut(p, r.shrink2(vec2(6., 0.)), Align2::CENTER_CENTER, label, face("semibold", 13.5), if on { c::INK().lerp_to_gamma(c::CORAL(), 0.3) } else { ink.lerp_to_gamma(c::INK(), 0.6 * over) });
    res
}
/// How wide [`segments`] are with these names.
fn segments_wide(p: &egui::Painter, names: &[&str]) -> f32 {
    names.iter().map(|n| p.layout_no_wrap((*n).to_owned(), face("semibold", 13.), c::INK()).size().x + 21.).sum::<f32>() + 6.
}
/// `text` for the pointer on a row, at what it is on: under the name, or at the row's right end, where its button is.
fn row_tips(ui: &egui::Ui, done: &KitDone, id: impl std::hash::Hash + std::fmt::Debug, text: &str) {
    let r = done.rect;
    // (A track stands under the words, not beside them.)
    let beside = done.track.is_positive() && done.track.left() > r.center().x && r.contains(done.track.center());
    let end = if beside { done.track } else { r.with_min_x(r.right() - 90.) };
    let id = ui.scope_id().with(id);
    for (part, at) in [("name", Rect::from_min_max(pos2(r.left() + 30., r.top()), pos2(end.left() - 10., r.bottom() - 6.))), ("end", end)] {
        tip(ui.interact(at, id.with(part), Sense::hover()), text);
    }
}
/// A small "?" in a ring at `at`, dim, that says `text` under the pointer. A press puts that away, and the next one
/// brings it back (a tooltip of egui's own stays away after any press).
fn why_mark(ui: &egui::Ui, at: Pos2, id: impl std::hash::Hash + std::fmt::Debug, text: &str) {
    let res = ui.interact(Rect::from_center_size(at, vec2(24., 26.)), ui.scope_id().with(("why", id)), Sense::CLICK);
    let p = ui.painter();
    let tone = c::DIM().lerp_to_gamma(c::INK(), ease_hover(&res));
    p.circle_stroke(at, 5.5, Stroke::new(1., tone.gamma_multiply(0.7)));
    p.text(at + vec2(0., 0.3), Align2::CENTER_CENTER, "?", face("semibold", 8.5), tone);
    let res = res.on_hover_cursor(egui::CursorIcon::Help);
    // Whether it was there a picture ago, and what a press has made of that until the pointer leaves.
    let own = res.id.with("told");
    let before: (bool, Option<bool>) = ui.data(|d| d.get_temp(own)).unwrap_or_default();
    let (was, mut pressed) = before;
    if res.clicked() {
        pressed = Some(!was);
        ui.ctx().request_repaint();
    } else if !res.contains_pointer() {
        pressed = None;
    }
    let shown = pressed.unwrap_or_else(|| egui::Tooltip::should_show_tooltip(&res, true));
    if shown {
        egui::Tooltip::for_widget(&res).show(|ui| tip_body(ui, text));
    }
    if (shown, pressed) != before {
        ui.data_mut(|d| d.insert_temp(own, (shown, pressed)));
    }
}
/// A few choices side by side in one box that fills `r`, the one in use lit: the other one pressed.
/// Shrunk to `r` where their names are too long for it.
fn segments(ui: &egui::Ui, r: Rect, id: impl std::hash::Hash + std::fmt::Debug, names: &[&str], now: Option<usize>, ready: bool) -> Option<usize> {
    segments_but(ui, r, id, names, now, ready, &[])
}
/// [`segments`], one of them with something to say under the pointer, and gray where something is wanting for it. It can
/// be pressed all the same.
fn segments_but(ui: &egui::Ui, r: Rect, id: impl std::hash::Hash + std::fmt::Debug, names: &[&str], now: Option<usize>, ready: bool, says: &[(usize, String, bool)]) -> Option<usize> {
    let p = ui.painter();
    #[cfg(test)]
    let tool = egui::Id::unique(("tool_at", &id));
    let own = ui.scope_id().with(("segments", id));
    let font = face("semibold", 13.);
    let need = segments_wide(p, names);
    let (k, spare) = (((r.width() - 6.) / (need - 6.)).min(1.), ((r.width() - need) / names.len().max(1) as f32).max(0.));
    p.rect_filled(r, 10., c::well(96));
    p.rect_stroke(r, 10., Stroke::new(1., c::haze(26)), StrokeKind::Inside);
    let (mut x, mut picked) = (r.left() + 3., None);
    for (n, name) in names.iter().enumerate() {
        let wide = (p.layout_no_wrap((*name).to_owned(), font.clone(), c::INK()).size().x + 21.) * k + spare;
        let seg = area(x, r.top() + 3., wide, r.height() - 6.);
        x += wide;
        let res = ui.interact(seg, own.with(n), if ready { Sense::click() } else { Sense::hover() });
        let (on, over) = (now == Some(n), if ready { ease_hover(&res) } else { 0. });
        if on {
            p.rect_filled(seg, 8., c::CORAL().gamma_multiply(if ready { 0.24 } else { 0.10 }));
            p.rect_stroke(seg, 8., Stroke::new(1., c::CORAL().gamma_multiply(if ready { 1. } else { 0.35 })), StrokeKind::Inside);
        } else {
            p.rect_filled(seg, 8., c::haze((18. * over) as u8));
            #[cfg(test)]
            ui.ctx().data_mut(|d| d.insert_temp(tool, seg.center()));
        }
        if res.has_focus() {
            p.rect_stroke(seg, 8., Stroke::new(2., c::FOCUS()), StrokeKind::Inside);
        }
        cut(p, seg.shrink2(vec2(3., 0.)), Align2::CENTER_CENTER, name, font.clone(), if !ready || says.iter().any(|(at, _, gray)| *gray && *at == n) { c::DIM() } else if on { c::INK() } else { c::SUB().lerp_to_gamma(c::INK(), over) });
        let res = match says.iter().find(|(at, ..)| *at == n) {
            Some((_, words, _)) => tip(res, words),
            None => res,
        };
        if res.clicked() && !on {
            picked = Some(n);
        }
    }
    picked
}

/// What a choice of a setting is marked with: a backend that is still being worked on.
fn choice_tag(id: &str, value: &str) -> &'static str {
    if id == crate::backend::KEY && value == "vulkan" { "BETA" } else { "" }
}

/// `tag` in tiny letters at the upper right corner of `name`.
fn corner_tag(p: &egui::Painter, name: Rect, tag: &str) {
    if !tag.is_empty() {
        p.text(pos2(name.right() + 3., name.top() + 1.), Align2::LEFT_TOP, tag, face("semibold", 7.5), c::CORAL());
    }
}

/// The words that say why something cannot be changed now.
fn held_ink() -> Color32 {
    if c::light() { c::GOLD() } else { c::GOLD().gamma_multiply(0.85) }
}

/// The ground of the frame below: with the page's light or dark look, and between them as that changes.
fn pop_fill() -> Color32 {
    let of = |light: bool| {
        let was = c::light();
        c::set_light(light);
        let fill = c::POP();
        c::set_light(was);
        fill
    };
    LOOK.get().map_or_else(c::POP, |l| of(false).lerp_to_gamma(of(true), l.day))
}

/// The frame everything that opens over the page stands in.
fn pop_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(pop_fill())
        .stroke(Stroke::new(1., c::haze(38)))
        .corner_radius(14)
        .shadow(egui::Shadow { offset: [0, 14], blur: 34, spread: 0, color: Color32::from_black_alpha(if c::light() { 110 } else { 190 }) })
}

/// The point of a pop-up to what it belongs to, from `at` on its edge: to the left, or `down`. The pop-up's own ground and line
/// go round it, the line a little lighter: over a night scene the one is as dark as the other.
fn pop_point(p: &egui::Painter, at: Pos2, down: bool, seen: f32) {
    const DEEP: f32 = 12.;
    const HALF: f32 = 11.;
    let of = |along: f32, out: f32| if down { pos2(at.x + along, at.y + out) } else { pos2(at.x - out, at.y + along) };
    let p = p.with_clip_rect(p.ctx().content_rect());
    let (a, tip, b) = (of(-HALF, -1.), of(0., DEEP), of(HALF, -1.));
    // (Twice: the pop-up's line under it is not to show through.)
    for _ in 0..2 {
        p.add(egui::Shape::convex_polygon(vec![a, tip, b], pop_fill().gamma_multiply(seen), Stroke::NONE));
    }
    p.add(egui::Shape::line(vec![of(-HALF, 0.), tip, of(HALF, 0.)], Stroke::new(1.25, c::haze(105).gamma_multiply(seen))));
}

/// The side panel's buttons for the theme and the music, while the card of one is open.
const OPEN_GOLD: Color32 = Color32::from_rgb(255, 188, 84);

/// How far from the side panel what belongs to one of its rows stands: its point all but reaches the panel.
const FROM_PANEL: f32 = 14.;

/// The frame of the short lists that open under a button.
fn menu_frame() -> egui::Frame {
    pop_frame().corner_radius(10).inner_margin(6)
}

// ---- rows ----

/// What a row has at its right.
#[derive(Clone, Copy)]
enum Ctl<'a> {
    /// Its value alone.
    Plain,
    /// Its value and a down arrow: its choices open in place.
    Down,
    /// Its value and a right arrow: a pop-up, or another tab.
    Right,
    Switch(bool),
    /// A button, by its words; only the button is pressed, not the row.
    Button(&'a str),
    /// One in full orange: what the row is there to have pressed.
    Main(&'a str),
    /// One for what cannot be taken back.
    Danger(&'a str),
    /// A control of its own, so wide, at the row's right: [`KitDone::track`] is where it goes.
    Room(f32),
    /// A track of its own under the words: [`KitDone::track`] is where it goes.
    Track,
    /// Something of the page's own, so wide, beside the name: [`KitDone::track`] is where it goes. The
    /// note stands under both.
    Own(f32),
}

/// One row of a list. `KitRow { id, name, ..KitRow::default() }`, and what else it has.
#[derive(Clone, Copy)]
struct KitRow<'a> {
    /// Of its own on the page.
    id: &'a str,
    /// An icon of `icons.rs`.
    glyph: &'a str,
    /// In the icon's place, a light: on (green) for what is here, not lit for what is not.
    light: Option<bool>,
    name: &'a str,
    /// One short line under the name; it may be empty.
    note: &'a str,
    /// A line of its own under that; true: a warning, in its colour.
    also: (&'a str, bool),
    /// Why it cannot be changed now: said in the note's place, and the row does not answer.
    why: Option<&'a str>,
    value: &'a str,
    /// Tiny, at the upper corner of the value.
    tag: &'a str,
    ctl: Ctl<'a>,
    /// The setting its pin is for; none: no pin.
    pin: Option<&'static str>,
    /// Its icon's own colour, where that says something (a mark's).
    tone: Option<Color32>,
    /// Its button is there, and cannot be pressed at this moment.
    wait: bool,
}

impl Default for KitRow<'_> {
    fn default() -> Self {
        KitRow { id: "", glyph: "", light: None, name: "", note: "", also: ("", false), why: None, value: "", tag: "", ctl: Ctl::Plain, pin: None, tone: None, wait: false }
    }
}

/// What became of a row.
struct KitDone {
    rect: Rect,
    /// Its name's words.
    named: Rect,
    /// The row (or its button) was pressed.
    clicked: bool,
    /// Where a [`Ctl::Track`], a [`Ctl::Room`] or a [`Ctl::Own`] goes, or where the button is.
    track: Rect,
}

/// How tall each of a [`kit_list`]'s so many is.
fn list_tall(items: usize) -> f32 {
    if items > 9 { 34. } else { 38. }
}
/// What stands between a choice's name and what is said beside it.
const BESIDE: &str = "   \u{b7}   ";
/// One choice of a [`kit_list`].
#[derive(Default)]
struct KitChoice<'a> {
    name: &'a str,
    /// It is turned on and off by itself: with a switch at its end, in place of the mark of the one in use.
    switch: bool,
    /// Smaller and dimmer at its right end; what stands before its arrow alone where there is less room.
    aside: &'a str,
    /// It has choices of its own under it: whether they are unfolded.
    fold: Option<bool>,
    /// Gray, but it can be pressed all the same, and what it says under the pointer.
    gray: bool,
    tip: &'a str,
    /// What a "?" after its name says.
    why: &'a str,
    /// Tiny, at the upper corner of its name.
    tag: &'a str,
    /// Room kept free under it.
    below: f32,
    /// It is the one in use.
    on: bool,
    /// It can be taken here.
    there: bool,
    flag: Option<Lang>,
}

/// Choices one under another, the one in use marked: the one pressed. `keys`: the arrow keys go
/// through them and Enter takes one (for a list that has the keyboard to itself).
fn kit_list(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, items: &[KitChoice], keys: bool) -> Option<usize> {
    let own = egui::Id::unique(("kit_list", id));
    let tall = list_tall(items.len());
    let mut at = ui.data(|d| d.get_temp::<usize>(own));
    let mut picked = None;
    let mut moved = false;
    // Drawn for the first time in a while: from the one in use.
    let frame = ui.ctx().cumulative_frame_nr();
    let last: Option<u64> = ui.data(|d| d.get_temp(own));
    ui.data_mut(|d| d.insert_temp(own, frame));
    let first = last.is_none_or(|last| frame > last + 2);
    if first {
        at = None;
    }
    if keys && !items.is_empty() {
        let (down, up, enter) = ui.input_mut(|i| {
            let none = egui::Modifiers::NONE;
            (i.consume_key(none, egui::Key::ArrowDown), i.consume_key(none, egui::Key::ArrowUp), take_enter(i))
        });
        if down || up {
            let from = at.or(items.iter().position(|i| i.on));
            let step = |n: usize| if down { (n + 1) % items.len() } else { (n + items.len() - 1) % items.len() };
            let mut to = from.map_or(if down { 0 } else { items.len() - 1 }, step);
            for _ in 0..items.len() {
                if items[to].there {
                    break;
                }
                to = step(to);
            }
            (at, moved) = (Some(to), true);
        }
        if enter {
            picked = at.filter(|n| items.get(*n).is_some_and(|i| i.there));
        }
    }
    ui.spacing_mut().item_spacing.y = 0.;
    for (n, item) in items.iter().enumerate() {
        let r = slot(ui, tall);
        let res = ui.interact(r, own.with(n), if item.there { Sense::click() } else { Sense::hover() });
        let p = ui.painter();
        if item.on {
            p.rect_filled(r, 0., c::CORAL().gamma_multiply(0.2));
            p.rect_filled(r.with_max_x(r.left() + 3.), 0., c::CORAL());
            if item.fold.is_none() && !item.switch {
                center(p, pos2(r.right() - 26., r.center().y), "\u{e73e}", icon(10.), c::CORAL());
            }
        }
        if item.switch {
            draw_switch(p, res.id, pos2(r.right() - 44. - 19., r.center().y), item.on, false, ease_hover(&res));
        }
        if let Some(open) = item.fold {
            center(p, pos2(r.right() - 26., r.center().y + 1.), if open { "\u{e70d}" } else { "\u{e76c}" }, icon(7.5), c::SUB());
        }
        let lit = if at == Some(n) { 1. } else if item.there { ease_hover(&res) } else { 0. };
        p.rect_filled(r.shrink2(vec2(8., 1.)), 8., c::haze((20. * lit) as u8));
        let mut x = r.left() + 24.;
        if let Some(lang) = item.flag {
            flag(p, area(x, r.center().y - 7.5, 22., 15.), lang);
            x += 35.;
        }
        let ink = if !item.there || item.gray { c::DIM() } else if item.on || item.fold == Some(true) { c::INK() } else { c::TEXT() };
        // (What more there is to read is of the name, so its "?" stands right after that, before what is said beside it.)
        let (name, said) = item.name.split_once(BESIDE).filter(|_| !item.why.is_empty()).unwrap_or((item.name, ""));
        let font = if item.on || item.fold.is_some() { face("semibold", 14.) } else { body() };
        let mut named = cut(p, Rect::from_min_max(pos2(x, r.top()), pos2(r.right() - 44., r.bottom())), Align2::LEFT_CENTER, name, font.clone(), ink);
        corner_tag(p, named, item.tag);
        let why = pos2(named.right() + 13., r.center().y);
        if !said.is_empty() {
            named = cut(p, Rect::from_min_max(pos2(why.x + 9., r.top()), pos2(r.right() - 44., r.bottom())), Align2::LEFT_CENTER, &format!("{BESIDE}{said}"), font, ink);
        }
        for aside in [item.aside, item.aside.split('\u{2192}').next().unwrap_or_default().trim()] {
            let words = p.layout_no_wrap(aside.to_owned(), FontId::new(larger(11.5), FontFamily::Proportional), if item.on { c::TEXT() } else { c::SUB() });
            if !aside.is_empty() && named.right() + 14. + words.size().x <= r.right() - 44. {
                p.galley(pos2(r.right() - 44. - words.size().x, r.center().y - words.size().y / 2.), words, c::SUB());
                break;
            }
        }
        if !item.why.is_empty() {
            why_mark(ui, why, (own, n), &titled(name, item.why));
        }
        if (moved && at == Some(n)) || (first && item.on) {
            ui.scroll_to_rect(r, None);
        }
        if res.clicked() {
            picked = Some(n);
        }
        if !item.tip.is_empty() {
            tip(res, item.tip);
        }
        if item.below > 0. {
            slot(ui, item.below);
        }
    }
    match at {
        Some(n) => {
            ui.data_mut(|d| d.insert_temp(own, n));
        }
        None => ui.data_mut(|d| d.remove::<usize>(own)),
    }
    picked
}

/// The upscalers' render size on `track`, with the modes' marks under it; the percentage it was put to.
fn size_track(ui: &egui::Ui, id: &str, track: Rect, percent: u32) -> Option<u32> {
    let (first, last) = (*profiles::PERCENTS.start(), *profiles::PERCENTS.end());
    let to = kit_track(ui, id, track, last - first, percent - first, None);
    let now = first + to.unwrap_or(percent - first);
    for n in profiles::MODE_PERCENTS {
        let x = track.left() + track.width() * (n - first) as f32 / (last - first) as f32;
        center(ui.painter(), pos2(x, track.bottom() + 15.), &format!("{n}%"), face("semibold", 11.), if now == n { c::INK() } else { c::SUB() });
    }
    // (Its first place is a size too, not off.)
    if now == first {
        ui.painter().circle_filled(track.left_center(), 4.6, c::CORAL());
    }
    to.map(|_| now)
}

/// A track with a knob on one of its places, 0 to `last`: pressed, dragged, or moved a step at a
/// time by the arrow keys once pressed. The place it was put to, where that is another. `middle`: it is
/// lit from there instead of from its start, and a double press goes back there. `r`: the track itself,
/// a few points high.
fn kit_track(ui: &egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, r: Rect, last: u32, now: u32, middle: Option<u32>) -> Option<u32> {
    let place = |n: u32| r.left() + r.width() * n as f32 / last as f32;
    let grab = ui.interact(r.expand2(vec2(12., 12.)), ui.scope_id().with(("kit_track", id)), Sense::click_and_drag()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let mut to = now;
    if let Some(home) = middle.filter(|_| grab.double_clicked()) {
        to = home;
    } else if grab.dragged() || grab.clicked() {
        grab.request_focus();
        if let Some(at) = grab.interact_pointer_pos() {
            to = (((at.x - r.left()) / r.width()).clamp(0., 1.) * last as f32).round() as u32;
            // The middle holds the knob a little: it is easy to come back to.
            if let Some(home) = middle.filter(|home| home.abs_diff(to) == 1 && grab.dragged()) {
                to = home;
            }
        }
    }
    if grab.has_focus() {
        // Else the arrows would go on to the next control.
        ui.memory_mut(|m| m.set_focus_lock_filter(grab.id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
        let (up, down) = ui.input(|i| (i.num_presses(egui::Key::ArrowRight) as u32, i.num_presses(egui::Key::ArrowLeft) as u32));
        to = (to + up).saturating_sub(down).min(last);
    }
    let p = ui.painter();
    p.rect_filled(r, r.height() / 2., c::OFF());
    let (from, at) = (place(middle.unwrap_or(0)), place(to));
    let changed = to != middle.unwrap_or(0);
    if changed {
        p.rect_filled(Rect::from_min_max(pos2(from.min(at), r.top()), pos2(from.max(at), r.bottom())), r.height() / 2., c::CORAL());
    }
    if middle.is_some() {
        p.vline(from, r.top() - 5.0..=r.bottom() + 5., Stroke::new(1.5, c::SUB()));
    }
    let f = ease_hover(&grab).max(if grab.has_focus() { 1. } else { 0. });
    let knob = pos2(at, r.center().y);
    p.circle_filled(knob, 8. + 1.2 * f, c::WHITE);
    p.circle_filled(knob, 4.6 + 0.6 * f, if changed || middle.is_some() { c::CORAL() } else { c::DIM() });
    (to != now).then_some(to)
}

impl App {
    /// A rating's word in the window's language.
    fn rating_word(&self, rating: Rating) -> &'static str {
        use crate::pccheck::texts as words;
        match rating {
            Rating::Good => &words::GOOD,
            Rating::Okay => &words::OKAY,
            Rating::Borderline => &words::BORDERLINE,
            Rating::Degraded => &words::DEGRADED,
            Rating::Underpowered => &words::UNDERPOWERED,
            Rating::Unidentified => &words::UNIDENTIFIED,
        }
        .get(self.lang)
    }
    /// A mark's word; [`Mark::Fine`] needs none on a line.
    fn mark_word(&self, mark: Mark) -> &'static str {
        use crate::pccheck::texts as words;
        match mark {
            Mark::Fix => words::NEEDS_FIXING.get(self.lang),
            Mark::Better => words::COULD_BE_BETTER.get(self.lang),
            Mark::Waiting => words::NO_FOLDER_YET.get(self.lang),
            Mark::Fine => "OK",
            Mark::Know => words::OPTIONAL.get(self.lang),
            Mark::Unknown => self.rating_word(Rating::Unidentified),
        }
    }

    // ---- a page's parts ----

    /// A page in two columns; one under the other where it is too narrow for them.
    fn kit_columns(&mut self, ui: &mut egui::Ui, left: impl FnOnce(&mut Self, &mut egui::Ui), right: impl FnOnce(&mut Self, &mut egui::Ui)) {
        const GAP: f32 = 24.;
        let whole = ui.available_width();
        if whole < 820. {
            left(self, ui);
            right(self, ui);
            return;
        }
        let wide = (whole - GAP) / 2.;
        let top = ui.cursor().min;
        let mut foot = top.y;
        for (x, side) in [(top.x, Box::new(left) as Box<dyn FnOnce(&mut Self, &mut egui::Ui)>), (top.x + wide + GAP, Box::new(right))] {
            let column = Rect::from_min_size(pos2(x, top.y), vec2(wide, ui.available_height()));
            let shown = ui.scope_builder(egui::UiBuilder::new().max_rect(column).layout(Layout::top_down(Align::Min)), |ui| {
                ui.set_width(wide);
                side(self, ui);
            });
            foot = foot.max(shown.response.rect.bottom());
        }
        ui.advance_cursor_after_rect(Rect::from_min_max(top, pos2(top.x + whole, foot)));
    }
    /// A section's name in orange capitals and a thin line; `says`: a few words at the line's end.
    fn kit_heading(&self, ui: &mut egui::Ui, name: &str, says: &str) {
        heading(ui, name, says);
    }
    /// A glass list. Its rows part themselves with a hairline.
    fn kit_card<R>(&mut self, ui: &mut egui::Ui, add: impl FnOnce(&mut Self, &mut egui::Ui) -> R) -> R {
        let under = ui.painter().add(egui::Shape::Noop);
        self.quick.first_row = true;
        let shown = ui.scope(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.;
            add(self, ui)
        });
        // The words fade as the look changes, not what they stand on.
        let mut p = ui.painter().clone();
        if LOOK.get().is_some_and(|l| l.ink < 1.) {
            p.set_opacity(1.);
        }
        let ground = glass(&p, shown.response.rect);
        p.set(under, ground);
        shown.inner
    }
    /// A heading, its glass list, and room under it.
    fn kit_section(&mut self, ui: &mut egui::Ui, name: &str, add: impl FnOnce(&mut Self, &mut egui::Ui)) {
        self.kit_heading(ui, name, "");
        self.kit_card(ui, add);
        ui.add_space(13.);
    }

    // ---- rows ----

    /// One row of a list; see [`KitRow`]. The whole row is pressed, but for one with a button.
    fn kit_row(&mut self, ui: &mut egui::Ui, mut row: KitRow) -> KitDone {
        // Half as wide as the others: its value stands under its name, and its line is for the pointer.
        let tile = self.quick.tile;
        if tile {
            (row.note, row.value) = (row.value, "");
        }
        const LEFT: f32 = 54.;
        const EDGE: f32 = 18.;
        let p = ui.painter().clone();
        let wide = ui.available_width();
        let held = row.why.is_some();
        let button = match row.ctl {
            Ctl::Button(words) | Ctl::Main(words) | Ctl::Danger(words) => p.layout_no_wrap(words.to_owned(), face("semibold", 13.), c::INK()).size().x + 28.,
            _ => 0.,
        };
        // A switch and a button stand in the row's middle: the note keeps clear of them. A value stands
        // by the name, and the note runs on under it.
        let beside = match row.ctl {
            Ctl::Switch(_) => 38. + 24. + ["on", "off"].map(|k| p.layout_no_wrap(self.t(k).to_owned(), face("semibold", 12.7), c::INK()).size().x).into_iter().fold(34., f32::max),
            Ctl::Button(_) | Ctl::Main(_) | Ctl::Danger(_) => button + 16.,
            Ctl::Room(wide) => wide + 16.,
            _ => 0.,
        };
        let own_wide = if let Ctl::Own(wide) = row.ctl { wide } else { 0. };
        let says = row.why.unwrap_or(row.note);
        let words = wide - LEFT - EDGE;
        let mut job = egui::text::LayoutJob::simple(says.to_owned(), desc(), if held { held_ink() } else if tile { c::TEXT() } else { c::SUB() }, words - beside);
        if !row.also.0.is_empty() {
            job.append(&format!("\n{}", row.also.0), 0., egui::TextFormat::simple(desc(), if row.also.1 { c::WARN() } else { c::SUB() }));
        }
        let note = p.layout_job(job);
        // (Over a note of two lines and more the name is above that word, and may be as long as ever.)
        let beside = if matches!(row.ctl, Ctl::Switch(_)) && note.rows.len() > 1 { beside.min(96.) } else { beside };
        let under = if says.is_empty() { 0. } else { note.size().y + 1. };
        let track = if matches!(row.ctl, Ctl::Track) { 34. } else { 0. };
        // (What stands beside the name is higher than it.)
        let lower = if own_wide > 0. && !says.is_empty() { 7. } else { 0. };
        let r = slot(ui, (11. + 21. + under + 11. + track + 1.5 * lower).max(50.));
        if !std::mem::take(&mut self.quick.first_row) {
            p.hline(r.left() + EDGE..=r.right() - EDGE, r.top(), Stroke::new(1., c::haze(22)));
        }
        // The name's line; the only one of a row without a note stands in the row's middle.
        let line = if says.is_empty() && track == 0. { r.center().y } else { r.top() + 21. + 0.5 * lower };
        let whole = matches!(row.ctl, Ctl::Down | Ctl::Right | Ctl::Switch(_)) && !held;
        let own = ui.scope_id().with(("kit_row", row.id));
        let res = ui.interact(r, own, if whole { Sense::click() } else { Sense::hover() });
        let over = if whole { ease_hover(&res) } else { 0. };
        if over > 0. {
            p.rect_filled(r.shrink2(vec2(1.5, 1.)), 9., c::haze((12. * over) as u8));
        }
        if whole && res.has_focus() {
            p.rect_stroke(r.shrink(2.), 9., Stroke::new(2., c::FOCUS()), StrokeKind::Inside);
        }
        if res.gained_focus() {
            res.scroll_to_me(None);
        }
        if held {
            res.clone().on_hover_cursor(egui::CursorIcon::NotAllowed);
        }
        // The one a search led to, inside a pop-up.
        if self.quick.in_pop && self.quick.hot == Some(row.id) {
            p.rect_filled(r.shrink2(vec2(6., 1.)), 9., c::CORAL().gamma_multiply(0.16));
            p.rect_stroke(r.shrink2(vec2(6., 1.)), 9., Stroke::new(1., c::CORAL()), StrokeKind::Inside);
        }
        let mut clicked = res.clicked();
        // Orange: the switch is on, or the row has something to press.
        let lit = !held && !matches!(row.ctl, Ctl::Switch(false) | Ctl::Plain);
        let sign = pos2(r.left() + 28., if says.is_empty() { line + 1. } else { line + 4. });
        match row.light {
            Some(true) => {
                p.circle_filled(sign, 8.5, c::GOOD().gamma_multiply(0.16));
                p.circle_filled(sign, 6., c::GOOD().gamma_multiply(0.28));
                p.circle_filled(sign, 4., c::GOOD());
            }
            Some(false) => {
                p.circle_filled(sign, 4., c::DIM().gamma_multiply(0.25));
                p.circle_stroke(sign, 4., Stroke::new(1., c::DIM().gamma_multiply(0.8)));
            }
            None => center(&p, sign, row.glyph, icon(12.5), row.tone.unwrap_or(if lit { c::CORAL() } else { c::DIM() })),
        }
        // The value, then what the name has left.
        let arrow = match row.ctl {
            Ctl::Down => "\u{e70d}",
            Ctl::Right => "\u{e76c}",
            _ => "",
        };
        let mut right = r.right() - EDGE - if arrow.is_empty() { beside } else { 24. };
        if !arrow.is_empty() {
            // (One that leads on leans that way under the pointer.)
            let lean = if matches!(row.ctl, Ctl::Right) { 2.5 * settle(over) } else { 0. };
            center(&p, pos2(r.right() - EDGE - 6. + lean, line + 1.5), arrow, icon(7.), c::SUB().lerp_to_gamma(c::INK(), over));
        }
        let name_wide = p.layout_no_wrap(row.name.to_owned(), face("semibold", 14.), c::INK()).size().x;
        if !row.value.is_empty() {
            right -= if row.tag.is_empty() { 0. } else { 24. };
            let most = (right - r.left() - LEFT - name_wide.min(words * 0.55) - 44.).max(60.);
            // Too long for its place: without what stands in brackets after it, before it is cut.
            let whole = p.layout_no_wrap(row.value.to_owned(), face("semibold", 14.), c::INK()).size().x <= most;
            let value = if whole { row.value } else { Self::pill_name(row.value) };
            // (Not a slider's, whose number runs along with the pointer.)
            let lit = if matches!(row.ctl, Ctl::Track) { 0. } else { just_changed(ui.ctx(), own, value) };
            let ink = if held { c::DIM() } else { c::INK().lerp_to_gamma(c::CORAL(), lit) };
            let value = cut(&p, Rect::from_min_max(pos2(right - most, line - 11.), pos2(right, line + 11.)), Align2::RIGHT_CENTER, value, face("semibold", 14.), ink);
            corner_tag(&p, value, row.tag);
            right = value.left();
        }
        let name_end = (right - if row.pin.is_some() { 34. } else { 14. }).min(r.right() - EDGE - beside - if own_wide > 0. { own_wide + 14. } else { 0. });
        let name = cut(&p, Rect::from_min_max(pos2(r.left() + LEFT, line - 11.), pos2(name_end, line + 11.)), Align2::LEFT_CENTER, row.name, face("semibold", 14.), if held { c::SUB() } else { c::INK() });
        p.galley(pos2(r.left() + LEFT, line + 11. + lower), note, c::SUB());
        // The pin after the name: lit where the setting is on the side panel, else there with the pointer.
        if let Some(id) = row.pin {
            let on = self.pins().contains(&id);
            let at = Rect::from_center_size(pos2(name.right() + 15., line + 1.), vec2(22., 22.));
            let pin = ui.interact(at, own.with("pin"), Sense::click());
            if on || res.contains_pointer() || pin.contains_pointer() || pin.has_focus() {
                let pin = pin.clone().on_hover_text(self.pin_words(on));
                center(&p, at.center(), "\u{e718}", icon(9.), if on { c::CORAL() } else { c::DIM().lerp_to_gamma(c::INK(), ease_hover(&pin)) });
            }
            if pin.clicked() {
                self.pin(id);
            }
        }
        let mut control = area(r.left() + LEFT, r.bottom() - 11. - 19., words, 5.);
        match row.ctl {
            Ctl::Switch(on) => {
                let on = on && !held;
                let sw = draw_switch(&p, res.id, pos2(r.right() - EDGE - 19., r.center().y), on, held, over);
                p.text(pos2(sw.left() - 10., sw.center().y), Align2::RIGHT_CENTER, self.t(if on { "on" } else { "off" }), face("semibold", 12.7), if on { c::CORAL() } else { c::SUB() });
            }
            Ctl::Button(label) | Ctl::Main(label) | Ctl::Danger(label) => {
                control = Rect::from_center_size(pos2(r.right() - EDGE - button / 2., r.center().y), vec2(button, 32.));
                let (own, ready) = ((row.id, "button"), !held && !row.wait);
                clicked = if matches!(row.ctl, Ctl::Main(_)) { main_button(ui, control, own, label, ready).clicked() } else { self.kit_button(ui, control, own, label, matches!(row.ctl, Ctl::Danger(_)), ready) };
            }
            Ctl::Room(wide) => control = Rect::from_center_size(pos2(r.right() - EDGE - wide / 2., r.center().y), vec2(wide, 34.)),
            Ctl::Own(wide) => control = area(r.right() - EDGE - wide, line - 17., wide, 34.),
            _ => {}
        }
        if clicked {
            // A question it leads to stands beside it; from a pop-up, beside the row that opened that.
            self.quick.pressed = Some(self.quick.anchor.filter(|_| self.quick.in_pop).unwrap_or(r));
            self.quick.pressed_in = self.quick.in_pop.then_some(r);
        }
        if let Some(feature) = self.highlights.find(self.page, row.id) {
            // New, or changed: a dot until it is used.
            feature.kind.dot(&p, pos2(r.left() + 40., line - 7.));
            if clicked {
                let _ = self.highlights.dismiss(&self.root.dir, feature);
            }
        }
        #[cfg(test)]
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique(("row_at", row.id)), r));
        self.flash(ui, row.id, r.shrink(1.));
        KitDone { rect: r, named: name, clicked, track: control }
    }
    /// A row with its few choices side by side at its right: the other one pressed.
    fn kit_pick(&mut self, ui: &mut egui::Ui, row: KitRow, names: &[&str], now: usize) -> Option<usize> {
        let wide = segments_wide(ui.painter(), names).min(ui.available_width() * 0.56);
        let done = self.kit_row(ui, KitRow { ctl: Ctl::Room(wide), ..row });
        segments(ui, done.track, row.id, names, Some(now), !row.wait)
    }
    /// A quiet button at `r`, by its words; red-edged for what cannot be taken back (`danger`).
    fn kit_button(&self, ui: &egui::Ui, r: Rect, id: impl std::hash::Hash + std::fmt::Debug, label: &str, danger: bool, ready: bool) -> bool {
        let res = quiet_button(ui, r, id, label, c::INK(), danger, ready);
        let res = if label.ends_with(WEB) { res.on_hover_text(self.tr("Abrir en el navegador", "Abrir no navegador", "Open in browser")) } else { res };
        res.clicked()
    }

    /// A setting's one short line for its page; the whole of what there is to say is in its opened
    /// list. One without a line of its own here gets its note's first sentence.
    fn short_note(&self, id: &str) -> &'static str {
        match id {
            "window_mode" => self.tr("Alt+Intro cambia durante la partida.", "Alt+Enter alterna durante o jogo.", "Alt+Enter switches while playing."),
            "resolution" => self.t("resolution_note"),
            "exposure" => self.tr("Imagen más clara u oscura; doble clic: vuelve a 0.", "Imagem mais clara ou escura; duplo clique: volta a 0.", "Brighter or darker picture; double-click: back to 0."),
            "frame_rate" => self.tr("Los fotogramas que hace el propio juego; los generados se suman.", "Os quadros que o próprio jogo faz; os gerados se somam.", "The frames the game itself makes; generated ones come on top."),
            "real_frame_cap" => self.tr("Sobre todo para la generación de fotogramas. Sin ella, déjalo apagado.", "Principalmente para a geração de quadros. Sem ela, deixe desligado.", "Mainly for frame generation. Without it, leave this off."),
            "upscaler" => self.tr("Dibuja por debajo de la resolución de salida: más rápido, algo menos nítido.", "Desenha abaixo da resolução de saída: mais rápido, um pouco menos nítido.", "Renders below the output size: faster, a little softer."),
            "frame_generation" => self.tr("Se ve más fluido, pero los controles responden más tarde.", "Fica mais fluido, mas os controles respondem mais tarde.", "Looks smoother, but the controls answer later."),
            "draw_scale" => self.tr("Hasta dónde se dibujan objetos y hierba.", "Até onde objetos e grama são desenhados.", "How far objects and grass are drawn."),
            "crowd_density" => self.tr("Menos gente que simular en zonas concurridas.", "Menos gente para simular em áreas movimentadas.", "Fewer to simulate and draw in busy areas."),
            "traffic_density" => self.tr("Coches en la calle y aparcados.", "Carros na rua e estacionados.", "Cars on the road and parked."),
            // (It is on with nothing chosen.)
            "simple_light" if self.s.get(id) == "auto" && self.small_card() => self.tr("Activada por sí sola: esta tarjeta tiene poca memoria.", "Ligada por conta própria: esta placa tem pouca memória.", "On by itself: this card has little memory."),
            "world_lod" => self.tr("50% reduce el detalle lejano.", "50% reduz o detalhe distante.", "50% reduces distant detail."),
            "texture_detail" => self.tr("Un nivel menos en tarjetas de 8 GB o menos.", "Um nível a menos em placas de 8 GB ou menos.", "One level down on cards of 8 GB or less."),
            "keyboard" => self.tr("Cambia una tecla y pasa a Personalizado.", "Troque uma tecla e ele vira Personalizado.", "Change one key and it becomes Custom."),
            "stream_budget" => self.tr("Automático: según tu tarjeta. Con menos, la carga puede no terminar.", "Automático: conforme sua placa. Com menos, o carregamento pode não terminar.", "Automatic: sized to your card. Lower can make loading never end."),
            "console" => match self.s.get("console") {
                "series-s" => self.tr("Menor consumo de memoria", "Menor uso de memória", "Lower memory use"),
                "series-x" => self.tr("Mayor detalle gráfico", "Mais detalhes gráficos", "Higher visual detail"),
                _ if self.short_of_ps5() => self.tr("Requiere trazado de rayos y 16 GB", "Requer ray tracing e 16 GB", "Needs ray tracing and 16 GB"),
                _ => self.tr("Sombras trazadas", "Sombras com ray tracing", "Ray-traced shadows"),
            },
            "skip_intro" => self.tr("Directo al menú del juego.", "Direto ao menu do jogo.", "Straight to the game's menu."),
            "perf_panel" => self.tr("F9 durante la partida.", "F9 durante o jogo.", "F9 while playing."),
            "audio_lock" => self.tr("Para el sonido que cruje en sesiones largas. Usa hasta 1 GB de RAM.", "Para o som que estala em sessões longas. Usa até 1 GB de RAM.", "For sound that crackles in long sessions. Uses up to 1 GB of RAM."),
            "discord" => self.tr("Tus amigos ven el juego y el tiempo jugado. Discord tiene que estar abierto.", "Seus amigos veem o jogo e o tempo jogado. O Discord precisa estar aberto.", "Your friends see the game and the time played. Discord has to be open."),
            "cache" if self.cache.is_some_and(|c| !c.filled) => self.tr("Vacía: el primer inicio la llena.", "Vazio: a primeira abertura o preenche.", "Empty: the first start fills it."),
            "cache" => self.tr("Los inicios siguientes son rápidos. Vacíala solo si una actualización la estropea.", "As próximas aberturas são rápidas. Limpe só se uma atualização o estragar.", "Later starts are quick. Clear it only after an update that breaks it."),
            "update_check" => self.tr("Solo con el juego cerrado.", "Só com o jogo fechado.", "Only while the game is closed."),
            "auto_install" => self.tr("Sin preguntar, al abrirse el lanzador.", "Sem perguntar, ao abrir o launcher.", "Without asking, as the launcher opens."),
            "check" => self.tr("Busca líneas que esta versión no admite. Pregunta antes de cambiar nada.", "Procura linhas que esta versão não aceita. Pergunta antes de mudar algo.", "Finds lines this build does not take. Asks before it changes anything."),
            "reset" => self.t("t_reset_note"),
            "export" => self.tr("Un .ini para compartir: las opciones de F10 y las teclas.", "Um .ini para compartilhar: as opções do F10 e as teclas.", "One .ini to share: the F10 options and the keys."),
            "import" => self.tr("Aplica un .ini compartido. Cierra antes el juego.", "Aplica um .ini compartilhado. Feche o jogo antes.", "Applies a shared .ini. Close the game first."),
            "share_logs" => self.tr(
                "Tras cada sesión, los registros, ajustes, notas de fallos y nombres de las DLL sustituidas van al equipo de LumeGX, sin tu usuario de Windows ni el nombre del equipo. Se guardan 7 días.",
                "Depois de cada sessão, os logs, ajustes, notas de falhas e nomes das DLLs substituídas vão para a equipe do LumeGX, sem seu usuário do Windows nem o nome do computador. Ficam 7 dias.",
                "After each session, logs, settings, crash notes and the names of replaced DLLs go to the LumeGX team, without your Windows user and computer names. Kept 7 days.",
            ),
            "pipelines_at_menu" => self.tr("El primer inicio tarda más; luego no queda nada por crear.", "A primeira abertura demora mais; depois não falta criar nada.", "A longer first start, then nothing left to make."),
            "pipeline_wait" => self.tr("Cuánto espera un fotograma a una canalización nueva.", "Quanto um quadro espera por um pipeline novo.", "How long a frame waits for a new pipeline."),
            "shader_notice" => self.tr("Se muestra mientras la imagen espera.", "Aparece enquanto a imagem espera.", "Shown while the picture waits."),
            "recording_threads" => self.tr("5 son los del propio juego.", "5 é o número do próprio jogo.", "5 is the game's own number."),
            "async_compute" => self.tr("Actívalo solo para comparar.", "Ligue só para comparar.", "Turn it on only to compare."),
            "cpu_reuse" => self.tr("Omite ajustes de dibujo que se repiten.", "Pula ajustes de desenho que se repetem.", "Skips draw settings that repeat."),
            "mesh_defer" => self.tr("Desactívalo si desaparecen edificios.", "Desligue se prédios sumirem.", "Turn it off if buildings disappear."),
            _ => {
                let note = finder::entry(id).map_or("", |e| if e.note.is_empty() { "" } else { self.t(e.note) });
                // (Not the point in "play.log".)
                let ends = |(i, ch): &(usize, char)| matches!(ch, ';' | '\u{3002}') || (*ch == '.' && note[i + 1..].chars().next().is_none_or(char::is_whitespace));
                let end = note.char_indices().find(ends).map_or(note.len(), |(i, ch)| i + ch.len_utf8());
                note[..end].trim_end_matches(';').trim()
            }
        }
    }

    /// What stands under a setting's name: what it is doing now, or its short line, with the full stop
    /// some of the older ones end without.
    fn line_under(&self, id: &str) -> String {
        self.doing(id).or_else(|| self.cache_large().filter(|_| id == "cache")).unwrap_or_else(|| {
            // (Which of the two networks is in use, not what both are.)
            let network = if id == "dlss_model" { self.network_says() } else { String::new() };
            let note = if network.is_empty() { self.short_note(id) } else { &network };
            let open = note.ends_with(|c: char| c.is_alphanumeric() || matches!(c, ')' | '%' | '\u{ff09}'));
            format!("{note}{}", if !open { "" } else { self.lang.full_stop() })
        })
    }

    /// What the DLSS network in use is, in one line: the first sentence after its name.
    fn network_says(&self) -> String {
        let both = crate::pccheck::texts::TWO_NETWORKS.get(self.lang);
        let (e, k) = both.split_once("\n\n").unwrap_or((both, both));
        let says = if self.s.get("dlss_model") == "k" { k } else { e };
        let says = says.split_once([':', '\u{ff1a}']).map_or("", |(_, says)| says.trim());
        let end = says.char_indices().find(|(i, ch)| matches!(ch, '\u{3002}' | '\u{964}' | '\u{6d4}') || (*ch == '.' && says[i + 1..].starts_with(char::is_whitespace)));
        let mut line = end.map_or(says, |(i, ch)| &says[..i + ch.len_utf8()]).chars();
        line.next().map_or_else(String::new, |first| first.to_uppercase().chain(line).collect())
    }

    /// The whole row of a setting of `finder`: its page needs nothing more for it. A setting that
    /// does nothing on this PC with what is chosen is left out.
    fn kit_setting(&mut self, ui: &mut egui::Ui, id: &'static str) {
        let Some(e) = finder::entry(id).filter(|_| self.applies(id)) else { return };
        let why = self.held(id);
        let under = self.line_under(id);
        // (A large cache has its size in the line under its name.)
        let large = id == "cache" && self.cache_large().is_some();
        let value = if e.kind == Way::Flip || large { String::new() } else { self.value_of(e) };
        let row = KitRow {
            id,
            // (What belongs to the setting over it has no sign of its own: four of the same in a row tell nothing.)
            glyph: if matches!(id, "sharpening" | "fsr_version" | "dlss_model" | "fg_queue") { "" } else { pin_glyph(id).0 },
            name: self.named(e.name),
            note: &under,
            why,
            value: &value,
            tag: choice_tag(id, self.s.get(id)),
            pin: e.pins().then_some(id),
            tone: large.then(|| Mark::Better.ink()),
            ..KitRow::default()
        };
        match (e.kind, id) {
            (Way::Pick, _) => {
                let done = self.kit_row(ui, KitRow { ctl: Ctl::Down, ..row });
                if why.is_none() && self.quick.pop != Some(Pop::Choices(id)) && self.quick.unfolded != Some(id) {
                    self.whole_note(ui, e, &done);
                }
                if self.quick.in_pop {
                    // In a pop-up there is no second one: they unfold in it.
                    if done.clicked {
                        self.quick.unfolded = if self.quick.unfolded == Some(id) { None } else { Some(id) };
                    }
                    if self.quick.unfolded == Some(id) && why.is_none() {
                        self.unfold(ui, id);
                    }
                } else {
                    self.opens(done, Pop::Choices(id));
                }
            }
            (Way::Flip, _) => {
                let done = self.kit_row(ui, KitRow { ctl: Ctl::Switch(self.is_on(id)), ..row });
                self.whole_note(ui, e, &done);
                if done.clicked {
                    self.turn(id);
                }
            }
            (Way::Exposure, _) => {
                let at = self.kit_row(ui, KitRow { ctl: Ctl::Track, ..row }).track;
                let now = ((self.s.get(id).parse::<f32>().unwrap_or(0.) * 10.).round() as i32 + 20).clamp(0, 40) as u32;
                if let Some(to) = kit_track(ui, id, at, 40, now, Some(20)) {
                    self.s.set(id, if to == 20 { "0".to_owned() } else { format!("{:.1}", (to as f32 - 20.) / 10.) });
                }
            }
            (Way::Rate, _) => self.rate_slider(ui),
            (_, "real_frame_cap") => self.cap_slider(ui),
            (_, "render_size") => self.size_slider(ui),
            // The game's own, which this only says the way to.
            (_, "pad_invert") => {
                self.kit_row(ui, KitRow { ctl: Ctl::Plain, pin: None, ..row });
            }
            (Way::Do(label), _) => {
                let label = if id == "cache" && self.stops_clearing() { self.tr("Detener", "Parar", "Stop") } else { self.named(label) }.trim_end_matches(['.', '…']);
                let out = web(label);
                let ctl = if id == "reset" { Ctl::Danger(label) } else { Ctl::Button(if id == "page" { &out } else { label }) };
                let done = self.kit_row(ui, KitRow { ctl, pin: None, wait: !self.can_do(id), ..row });
                self.whole_note(ui, e, &done);
                if done.clicked {
                    self.act(id);
                }
            }
            _ => {
                if self.kit_row(ui, KitRow { ctl: Ctl::Right, ..row }).clicked {
                    self.go_to(id);
                }
            }
        }
    }
    /// All there is to say of a setting that has no list to say it in: under the pointer, where its
    /// row keeps one short line of it.
    fn whole_note(&self, ui: &egui::Ui, e: &finder::Entry, done: &KitDone) {
        let whole = self.long_note(e);
        if !whole.is_empty() && whole.trim_end_matches('.') != self.short_note(e.id).trim_end_matches('.') {
            row_tips(ui, done, ("whole_note", e.id), &titled(self.named(e.name), &whole));
        }
    }
    /// A setting of a few short choices with all of them in its row; where they do not fit beside its
    /// name, as any other ([`Self::kit_setting`]).
    fn kit_setting_side(&mut self, ui: &mut egui::Ui, id: &'static str) {
        let Some(e) = finder::entry(id).filter(|_| self.applies(id)) else { return };
        let choices = self.choices(id);
        let names: Vec<&str> = choices.1.iter().map(|n| Self::pill_name(n)).collect();
        let wide = segments_wide(ui.painter(), &names);
        let name = self.named(e.name);
        let need = 54. + ui.painter().layout_no_wrap(name.to_owned(), face("semibold", 14.), c::INK()).size().x + 40. + wide + 18.;
        if self.held(id).is_some() || need > ui.available_width() {
            return self.kit_setting(ui, id);
        }
        let row = KitRow { id, glyph: pin_glyph(id).0, name, note: &self.line_under(id), ctl: Ctl::Own(wide), pin: (e.kind == Way::Pick).then_some(id), ..KitRow::default() };
        let at = self.kit_row(ui, row).track;
        let now = choices.0.iter().position(|v| v == self.s.get(id));
        if let Some(n) = segments(ui, at, id, &names, now, true) {
            self.take_choice(id, &choices.0[n]);
        }
    }
    /// A row that opens `pop` when pressed: it stays sharp, and `pop` follows it, while that is open.
    fn opens(&mut self, done: KitDone, pop: Pop) {
        if done.clicked {
            self.open_pop(pop, done.rect);
        } else if self.quick.pop == Some(pop) && !self.quick.from_side {
            self.quick.anchor = Some(done.rect);
        }
    }

    /// The page behind what stands open: a little softer and darker, but for the row it opened from:
    /// what opened is a layer over the page, not another page.
    /// `t`: how far it has come, 0 to 1.
    fn dim_page(&self, p: &egui::Painter, page: Rect, keep: Option<Rect>, t: f32) {
        let home = self.quick.home_art.filter(|_| self.page == 6);
        let sharp = keep.map_or(Rect::from_min_size(page.left_bottom(), egui::Vec2::ZERO), |r| r.intersect(page));
        for r in [
            page.with_max_y(sharp.top()),
            page.with_min_y(sharp.bottom()),
            Rect::from_min_max(pos2(page.left(), sharp.top()), sharp.left_bottom()),
            Rect::from_min_max(sharp.right_top(), pos2(page.right(), sharp.bottom())),
        ] {
            if r.width() <= 0. || r.height() <= 0. {
                continue;
            }
            if let Some(skin) = self.worn() {
                // The same picture, softened: over Home's own, else over the page's.
                let whole = home.map_or_else(|| GLASS.get().map_or(sunset_at(page), |(_, whole)| whole), |(_, whole)| whole);
                p.image(skin.frost.id(), r, seen_through(whole, r), Color32::WHITE.gamma_multiply(0.35 * t));
            }
            p.rect_filled(r, 0., c::PAGE().gamma_multiply(if home.is_some() { 0.22 } else { 0.3 } * t));
            if c::light() {
                // A pale page steps back into shade.
                p.rect_filled(r, 0., Color32::from_black_alpha((26. * t) as u8));
            }
        }
        if keep.is_some() && sharp.is_positive() {
            p.rect_filled(sharp, 10., c::CORAL().gamma_multiply(0.14 * t));
            p.rect_stroke(sharp, 10., Stroke::new(1.5, c::CORAL().gamma_multiply(0.8 * t)), StrokeKind::Inside);
        }
    }
}

#[cfg(test)]
mod kit_tests {
    use super::*;

    /// Every rating, mark and light has a colour and a word of its own, in every language: none is
    /// told from another by its colour alone.
    #[test]
    fn a_colour_never_stands_alone() {
        let dir = std::env::temp_dir().join(format!("lumegx-kit-words-{}", std::process::id()));
        let mut app = App::new(Root::at(&dir), Some("en".into()), None);
        for lang in Lang::ALL {
            app.lang = lang;
            let words: std::collections::BTreeSet<_> = Rating::ALL.map(|r| app.rating_word(r)).into();
            assert_eq!(words.len(), Rating::ALL.len(), "{lang:?}: {words:?}");
            let marks: std::collections::BTreeSet<_> = [Mark::Fix, Mark::Better, Mark::Fine, Mark::Unknown].map(|m| app.mark_word(m)).into();
            assert_eq!(marks.len(), 4, "{lang:?}: {marks:?}");
        }
        for (i, r) in Rating::ALL.into_iter().enumerate() {
            assert_eq!(r.bars(), 5 - i);
        }
    }

    /// The arrow keys go through a list past what cannot be taken, and Enter takes one.
    #[test]
    fn a_list_is_gone_through_with_the_keyboard() {
        let ctx = egui::Context::default();
        fonts(&ctx);
        let names = ["one", "two", "three"];
        let run = |keys: &[egui::Key]| {
            let events = keys.iter().flat_map(|key| [true, false].map(|pressed| egui::Event::Key { key: *key, physical_key: None, pressed, repeat: false, modifiers: Default::default() })).collect();
            let mut picked = None;
            let input = egui::RawInput { screen_rect: Some(area(0., 0., 300., 300.)), events, ..Default::default() };
            ctx.run_ui(input, |ui| {
                let items: Vec<_> = names.iter().enumerate().map(|(i, name)| KitChoice { name, on: i == 0, there: i != 1, ..KitChoice::default() }).collect();
                picked = picked.or(kit_list(ui, "test", &items, true));
            })
            .textures_delta
            .clear();
            picked
        };
        assert_eq!(run(&[]), None);
        assert_eq!(run(&[egui::Key::ArrowDown]), None);
        assert_eq!(run(&[egui::Key::Enter]), Some(2), "the second cannot be taken");
        assert_eq!(run(&[egui::Key::ArrowDown]), None);
        assert_eq!(run(&[egui::Key::Enter]), Some(0), "round again");
    }
}
